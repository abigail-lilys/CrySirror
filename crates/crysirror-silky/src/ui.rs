use super::{
    play::{Forward, Play, Screen},
    profile::Title,
    put,
    slots::Slot,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
type Rect = [u32; 4];
const FULL: Rect = [0, 0, 1280, 720];
const WHITE: [u8; 4] = [255; 4];
const INK: [u8; 4] = [91, 31, 64, 255];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Save,
    Load,
    QuickSave,
    QuickLoad,
    Voice,
    Jump,
    Log,
    Auto,
    Read,
    All,
    Settings,
    Notebook,
    Fold,
}
const BUTTONS: [Button; 13] = [
    Button::Save,
    Button::Load,
    Button::QuickSave,
    Button::QuickLoad,
    Button::Voice,
    Button::Jump,
    Button::Log,
    Button::Auto,
    Button::Read,
    Button::All,
    Button::Settings,
    Button::Notebook,
    Button::Fold,
];
pub fn button_at(x: i32, y: i32, collapsed: bool) -> Option<Button> {
    let dx = x.checked_sub(591)?;
    if !(682..718).contains(&y) || dx < 0 || dx % 48 >= 44 {
        return None;
    }
    BUTTONS
        .get((dx / 48) as usize)
        .copied()
        .filter(|b| !collapsed || *b == Button::Fold)
}
impl Button {
    pub fn enabled(self, p: &Play, title: &Title) -> bool {
        if p.screen == Screen::Investigation {
            return match self {
                Self::Save | Self::Settings | Self::Auto | Self::All | Self::Fold => true,
                Self::Load => p.has_save(),
                Self::Log => p.log_len() > 0,
                Self::Voice => p.room.as_ref().and_then(|r|r.page.as_ref()).is_some_and(|p|p.voice.is_some()),
                Self::Read => p.room_line_read(),
                Self::Notebook => p.room.as_ref().is_some_and(|r|r.notebook_acquired()),
                _ => false,
            };
        }
        if p.screen == Screen::Recall {
            return match self {
                Self::Auto | Self::All | Self::Fold => true,
                Self::Voice => p.recall_pages.get(p.recall_at).is_some_and(|page| page.voice.is_some()),
                _ => false,
            };
        }
        match self {
            Self::Load => p.has_save(),
            Self::QuickLoad => !p.quick.is_empty(),
            Self::Voice => title.opening.pages[p.page].voice.is_some(),
            Self::Read | Self::Jump => p.is_read(p.page),
            Self::Notebook => false, // Not yet acquired during the reviewed opening.
            _ => true,
        }
    }
    fn active(self, p: &Play) -> bool {
        match self {
            Self::Voice => p.voice_repeat,
            Self::Auto => p.forward == Forward::Auto,
            Self::Read => p.forward == Forward::Read,
            Self::All => p.forward == Forward::All,
            Self::Fold => p.collapsed,
            _ => false,
        }
    }
}
pub const LOG_ROWS: usize = 5;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn surface_effects_include_the_destination_before_add_and_rotation() -> anyhow::Result<()> {
        use crate::room::{floating_lights::{BACKGROUND, FloatingLights}, spin::Spin};
        use crysirror_puppet::{PartBlend, PuppetFrame};
        let lights = FloatingLights::default();
        let spin: Spin = serde_json::from_value(json!({"source":"copy"}))?;
        for (id, scene, effect, texture_count) in [
            (651, BACKGROUND, lights.frame(0)?, 4),
            (651, BACKGROUND, lights.frame(24)?, 3),
            (651, BACKGROUND, lights.frame(47)?, 1),
            (652, "copy", spin.frame()?, 2),
            (652, "scene", spin.frame()?, 3),
        ] {
            let mut view = View(BTreeMap::new());
            view.pic(20, FULL, "prior");
            view.surface_effect(id, scene, effect.clone())?;
            assert!(!view.0.contains_key(&20));
            let layer = &view.0[&id]["layer"];
            let full: PuppetFrame = serde_json::from_value(layer["paint"]["frame"].clone())?;
            assert!(full.stored_rgb);
            assert_eq!(full.parts[1..], effect.parts);
            assert_eq!(full.textures.len(), texture_count);
            let base = &full.parts[0];
            assert_eq!(full.textures[base.texture as usize], scene);
            assert_eq!(base.blend, PartBlend::Normal);
            assert_eq!(base.positions[0], [0., 0.]);
            assert_eq!(base.positions[3], [1280., 720.]);
            assert_eq!(base.colors, [[1.; 4]; 4]);
        }
        Ok(())
    }

    #[test]
    fn screen_shift_keeps_the_second_capture_stationary() {
        let mut view = View(BTreeMap::new());
        view.screen_shift("still", 4, -2);
        assert_eq!(view.0[&655]["layer"]["rect"], json!([4, -2, 1280, 720]));
        assert_eq!(view.0[&656]["layer"]["rect"], json!([0, 0, 1280, 720]));
        for op in view.0.values() {
            assert_eq!(op["layer"]["opacity"], 128);
            assert_eq!(op["layer"]["blend"]["stored_byte"]["mode"], "alpha_over255");
        }
    }

    #[test]
    fn zoom_flash_samples_the_center_and_retires_after_eight_updates() {
        for (step, scale, alpha) in [(0, 1.2, 128), (3, 1.125, 160), (6, 1.05, 64), (8, 1.0, 0)] {
            let ([left, top, right, bottom], opacity) = super::zoom_flash_sample(step);
            assert_eq!(opacity, alpha);
            assert_eq!((left, right), (top, bottom));
            assert!((left + right - 1.0).abs() < 1e-6);
            assert!(((right - left).recip() - scale).abs() < 1e-5);
        }
    }

    #[test]
    fn cut_in_enters_from_the_right_and_exits_to_the_left() {
        assert_eq!(cut_in_sample(true, 0), (1280, 0));
        assert_eq!(cut_in_sample(true, 4), (640, 127));
        assert_eq!(cut_in_sample(true, 8), (0, 255));
        assert_eq!(cut_in_sample(false, 0), (0, 255));
        assert_eq!(cut_in_sample(false, 4), (-640, 128));
        assert_eq!(cut_in_sample(false, 8), (-1280, 0));
    }
    #[test]
    fn hotspot_tint_blends_in_the_stored_background_space() {
        let mut view = View(BTreeMap::new());
        view.room_highlight([3, 5, 9, 11], "mask");
        assert_eq!(view.0[&21]["layer"]["blend"], json!({"stored_byte":{"mode":"alpha_over255"}}));
    }
    #[test]
    fn title_strip_uses_the_same_crop_for_the_color_and_rule() {
        let mut view = View(BTreeMap::new());
        let layer = view.surface_region(200, "strip", [0,180,1280,180]);
        assert_eq!(layer["rect"], json!([0,180,1280,180]));
        assert_eq!(layer["uv"], json!([0.,0.25,1.,0.5]));
        assert_eq!(layer["blend"], json!({"stored_byte":{"mode":"alpha_over255"}}));
    }
    #[test]
    fn staff_roll_clips_top_and_bottom_without_resizing_the_strip() {
        for (y, top, height, start) in [(680, 680, 40, 0), (-840, 0, 720, 840), (-2360, 0, 720, 2360)] {
            let mut view = View(BTreeMap::new());
            view.staff(crate::room::staff::StaffFrame::Roll { asset: "test", y });
            let layer = &view.0[&21]["layer"];
            assert_eq!(layer["rect"], json!([0, top, 1280, height]));
            assert_eq!(layer["uv"], json!([0., start as f32 / 3080., 1., (start + height) as f32 / 3080.]));
            assert_eq!(layer["blend"]["stored_byte"]["force_source_opaque"], true);
        }
    }
    #[test]
    fn toolbar_hits_visible_cells_and_preserves_gaps() {
        for (i, &button) in BUTTONS.iter().enumerate() {
            let x = 591 + 48 * i as i32;
            assert_eq!(button_at(x, 682, false), Some(button));
            assert_eq!(button_at(x + 44, 700, false), None);
            assert_eq!(button_at(x, 718, false), None);
            assert_eq!(
                button_at(x, 682, true),
                (button == Button::Fold).then_some(button)
            );
        }
    }
}
pub fn hide_message_at(x: i32, y: i32) -> bool {
    (1227..1260).contains(&x) && (560..593).contains(&y)
}

fn cut_in_sample(entering: bool, step: u8) -> (i32, u8) {
    let t = i32::from(step.min(8));
    if entering {
        ((8 - t) * 160, (255 * t / 8) as u8)
    } else {
        (-t * 160, (255 - 255 * t / 8) as u8)
    }
}

fn zoom_flash_sample(step: u8) -> ([f32; 4], u8) {
    let step = step.min(8);
    let scale = 1.0 + 0.2 * f32::from(8 - step) / 8.0;
    let edge = (1.0 - scale.recip()) * 0.5;
    let alpha = if step == 0 { 128 } else { 255 - (255 * u16::from(step) / 8) as u8 };
    ([edge, edge, 1.0 - edge, 1.0 - edge], alpha)
}

#[derive(Default)]
pub(crate) struct View(pub(crate) BTreeMap<u32, Value>);
impl View {
    pub(crate) fn layer(&mut self, id: u32, r: Rect, paint: Value, uv: Option<[f32; 4]>) -> &mut Value {
        self.0.entry(id).or_insert_with(|| put(id, r, paint, uv))
    }
    pub(crate) fn pic(&mut self, id: u32, r: Rect, asset: &str) {
        self.layer(id, r, json!({"kind":"image","asset":asset}), None);
    }
    pub(crate) fn screen_shift(&mut self, asset: &str, x: i32, y: i32) {
        // 0x431572 / 0x43158f assign both captured alpha planes 0x80.
        // Surface 100 moves. Surface 101 halves its own previous offset,
        // which is zero throughout the installed script.
        for (id, dx, dy) in [(655, x, y), (656, 0, 0)] {
            let layer = &mut self.layer(id, FULL, json!({"kind":"image","asset":asset}), None)["layer"];
            layer["rect"] = json!([dx, dy, 1280, 720]);
            layer["opacity"] = json!(128);
            layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
        }
    }
    // Group 1001 draws onto surface 0. Add retains the destination alpha,
    // so an empty mesh target would hide all three lights. Style 7 also
    // exposes part of surface 0 under its rotating translucent overlay.
    // Keep the destination and both effects in one stored-color pass.
    fn surface_effect(
        &mut self,
        id: u32,
        scene: &str,
        mut frame: crysirror_puppet::PuppetFrame,
    ) -> anyhow::Result<()> {
        use crysirror_vfx::{screen::ScreenSpriteOptions, sprite_reveal::{self, RevealSprite}};
        let options = ScreenSpriteOptions { canvas: [1280, 720], anchor: [0.; 2] };
        let sprite = RevealSprite {
            position: [0.; 2],
            scale: [1.; 2],
            radians: 0.,
            start_tick: 0,
            fade_ticks: 0,
        };
        let mut backdrop = sprite_reveal::pack(scene, options.canvas, &options, &[sprite], 0)?;
        let mut base = backdrop.parts.remove(0);
        base.id = "surface-0".into();
        base.texture = match frame.textures.iter().position(|s| s == scene) {
            Some(slot) => slot as u32,
            None => {
                let slot = frame.textures.len() as u32;
                frame.textures.extend(backdrop.textures);
                slot
            }
        };
        frame.parts.insert(0, base);
        frame.validate()?;
        self.0.remove(&20);
        let layer = &mut self.layer(id, FULL, json!({"kind":"mesh","frame":frame}), None)["layer"];
        layer["order"] = json!([21, id]);
        Ok(())
    }

    fn room_images(&mut self, room: &crate::room::Room, overlay: Option<&str>) -> anyhow::Result<()> {
        if let Some((asset, offset)) = room.shake.as_ref().and_then(|shake| shake.sample()) {
            let layer = &mut self.layer(653, FULL, json!({"kind":"image","asset":asset}), None)["layer"];
            layer["rect"] = json!([0, offset, 1280, 720]);
            layer["order"] = json!([21, 653]);
        }
        if let Some((index, uv)) = room.burst.as_ref().and_then(|burst| burst.sample()) {
            let asset = format!("silky/layer/EFF07_{index:02}.AKB");
            let layer = &mut self.layer(654, FULL, json!({"kind":"image","asset":asset}), Some(uv))["layer"];
            layer["order"] = json!([21, 654]);
            layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
        }
        if let Some(spin) = &room.spin {
            self.surface_effect(652, &room.scene.background, spin.frame()?)?;
        }
        if let Some(lights) = &room.lights {
            let exit = match room.wait {
                crate::room::Wait::LightExit { step } => step,
                _ if lights.departing => 48,
                _ => 0,
            };
            if !lights.departing || matches!(room.wait, crate::room::Wait::LightExit { .. }) {
                self.surface_effect(651, crate::room::floating_lights::BACKGROUND, lights.frame(exit)?)?;
            }
        }
        if let Some((asset, alpha)) = room.voice_track.as_ref().and_then(|track| track.background_layer()) {
            if room.surface_behind_standing && let Some(surface) = self.0.get_mut(&20) {
                surface["layer"]["order"] = json!([19, 0]);
            }
            let layer = &mut self.layer(89, FULL, json!({"kind":"image","asset":asset}), None)["layer"];
            layer["order"] = json!([20, i32::from(!room.surface_behind_standing)]);
            layer["opacity"] = json!(alpha);
            layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
        }
        self.cut_in(room);
        if let crate::room::Wait::EvidenceCards(cards) = room.wait {
            for (slot, (x, source)) in cards.tiles().enumerate() {
                let layer = &mut self.atlas(641 + slot as u32, "PURSUE_P", [1480, 1500],
                    [x, 80, 410, 410], source)["layer"];
                layer["order"] = json!([40, slot]);
                layer["opacity"] = json!(cards.opacity());
                layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
            }
        }
        if let Some(effect) = &room.soot {
            if let Some(path) = overlay.filter(|_| effect.style == crate::room::soot::SootStyle::Draft) {
                let layer = &mut self.layer(640, FULL, json!({"kind":"image","asset":path}), None)["layer"];
                layer["order"] = json!([21, 1]);
                layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
            }
            for (slot, [x, y], alpha) in effect.sprites().filter(|(_, _, alpha)| *alpha != 0) {
                let row = if effect.style == crate::room::soot::SootStyle::Pale { 0.5 } else { 0.0 };
                let layer = &mut self.layer(512 + slot as u32, [0, 0, 8, 8],
                    json!({"kind":"image","asset":"silky/layer/SOOT.AKB"}),
                    Some([0.0, row, 1.0, row + 0.5]))["layer"];
                layer["rect"] = json!([x, y, 8, 8]);
                layer["order"] = json!([21, 2 + slot as i32]);
                layer["opacity"] = json!(alpha);
                layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
            }
        }
        if let crate::room::Wait::ZoomFlash { step } = room.wait {
            let (uv, alpha) = zoom_flash_sample(step);
            let layer = &mut self.layer(650, FULL, json!({"kind":"image","asset":room.scene.background}), Some(uv))["layer"];
            layer["order"] = json!([21, 647]);
            layer["opacity"] = json!(alpha);
            layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
        }
        if let Some(effect) = &room.canvas_effect {
            let alpha = effect.wave_alpha();
            if alpha != 0 {
                // Both copies sample the live room surface. The native second
                // copy is painted first, followed by the first copy and black.
                for (id, second) in [(645, true), (646, false)] {
                    let frame = effect.rows(&room.scene.background, second)?;
                    let layer = &mut self.layer(id, FULL, json!({"kind":"mesh","frame":frame}), None)["layer"];
                    layer["order"] = json!([21, id]);
                    layer["opacity"] = json!(alpha);
                    layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
                }
            }
            if effect.pulse() != 0 {
                let layer = &mut self.layer(647, FULL, json!({"kind":"solid","color":[0,0,0,255]}), None)["layer"];
                layer["order"] = json!([21, 648]);
                layer["opacity"] = json!(effect.pulse());
                layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
            }
        }
        Ok(())
    }
    fn cut_in(&mut self, room: &crate::room::Room) {
        let Some((asset, [left, top, width, height])) = room.cut_in_layer.as_ref().zip(room.cut_in_layer_bounds) else { return };
        let (x, opacity) = match room.wait {
            crate::room::Wait::CutIn { entering, step } => cut_in_sample(entering, step),
            _ => (0, 255),
        };
        // Service 19/1 writes only the coded rectangle into surface 2.
        // The shared decoder correctly supplies opaque padding for a 24-bit AKB;
        // that padding is outside the script blit and must not cover the room.
        self.0.get_mut(&20).unwrap()["layer"]["order"] = json!([19, 0]);
        let uv = [left as f32 / 1280., top as f32 / 720.,
                  (left + width) as f32 / 1280., (top + height) as f32 / 720.];
        let op = self.layer(88, [left, top, width, height],
                            json!({"kind":"image","asset":asset}), Some(uv));
        op["layer"]["order"] = json!([20, 0]);
        op["layer"]["rect"][0] = json!(i64::from(left) + i64::from(x));
        op["layer"]["opacity"] = json!(opacity);
        op["layer"]["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
    }
    fn staff(&mut self, frame: crate::room::staff::StaffFrame) {
        use crate::room::staff::{LOGO, StaffFrame};
        self.panel(20, FULL, [0, 0, 0, 255]);
        match frame {
            StaffFrame::Logo { cover } => {
                let layer = &mut self.layer(21, FULL, json!({"kind":"image","asset":LOGO}), None)["layer"];
                layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
                let layer = &mut self.layer(22, FULL, json!({"kind":"solid","color":cover}), None)["layer"];
                layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
            }
            StaffFrame::Roll { asset, y } => {
                // Clip the authored 1280 x 3080 strip at the viewport edges.
                // 0x490563 explicitly sets the strip's alpha bytes to 255.
                let top = y.max(0) as u32;
                let height = 720 - top;
                let source = (-y).max(0) as u32;
                let uv = [0., source as f32 / 3080., 1., (source + height) as f32 / 3080.];
                let layer = &mut self.layer(21, [0, top, 1280, height], json!({"kind":"image","asset":asset}), Some(uv))["layer"];
                layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255","force_source_opaque":true}});
            }
        }
    }
    fn surface_region(&mut self, id: u32, source: &str, rect: Rect) -> &mut Value {
        let [x, y, w, h] = rect;
        let uv = [x as f32 / 1280., y as f32 / 720., (x+w) as f32 / 1280., (y+h) as f32 / 720.];
        let layer = &mut self.layer(id, rect, json!({"kind":"image","asset":source}), Some(uv))["layer"];
        layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
        layer
    }
    fn room_highlight(&mut self, r: Rect, asset: &str) {
        let op = self.layer(21, r, json!({"kind":"image","asset":asset}), None);
        op["layer"]["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
    }
    pub(crate) fn atlas(
        &mut self,
        id: u32,
        asset: &str,
        size: [u32; 2],
        r: Rect,
        src: [u32; 2],
    ) -> &mut Value {
        let [x, y] = src;
        let [_, _, w, h] = r;
        self.layer(
            id,
            r,
            json!({"kind":"image","asset":format!("silky/layer/{asset}.AKB")}),
            Some([
                x as f32 / size[0] as f32,
                y as f32 / size[1] as f32,
                (x + w) as f32 / size[0] as f32,
                (y + h) as f32 / size[1] as f32,
            ]),
        )
    }
    fn choice_rows(&mut self, options: &[(i32, String)], hover: Option<i32>) {
                for (i, (id, caption)) in options.iter().enumerate() {
                    let rect = choice_rect(options.len(), i);
                    let row = 60 + i as u32 * 2;
                    let bar = self.atlas(row, "MESSAGE_P", [1480, 920], rect,
                        [0, if hover == Some(*id) { 520 } else { 440 }]);
                    bar["layer"]["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
                    let w = (28 * caption.chars().count() as u32).min(rect[2]);
                    self.text(row + 1, [640 - w / 2, rect[1] + 23, w + 8, 40], 28, WHITE, caption);
                }
    }
    pub(crate) fn text(&mut self, id: u32, r: Rect, size: u32, color: [u8; 4], s: &str) {
        self.layer(
            id,
            r,
            json!({"kind":"text","font":"default","size":size,"color":color,"text":s}),
            None,
        );
    }
    pub(crate) fn panel(&mut self, id: u32, r: Rect, c: [u8; 4]) {
        self.layer(id, r, json!({"kind":"solid","color":c}), None);
    }
    fn slots(&mut self, p: &Play, title: &Title) {
        let save = p.screen == Screen::Save;
        self.pic(
            20,
            FULL,
            if save {
                "silky/layer/SAVE_BG.AKB"
            } else {
                "silky/layer/LOAD_BG.AKB"
            },
        );
        for (i, s) in p.slots.iter().enumerate() {
            let x = 6 + (i as u32 % 2) * 568;
            let y = 149 + (i as u32 / 2) * 130;
            let id = 30 + i as u32 * 4;
            self.atlas(
                id,
                "SAVE_LOAD_P",
                [1700, 1300],
                [x, y, 566, 129],
                [if *s == Slot::Empty { 1132 } else { 0 }, 0],
            );
            self.text(
                id + 1,
                [x + 429, y + 4, 122, 38],
                24,
                INK,
                &format!("{:03}", i + 1),
            );
            match *s {
                Slot::At(n) => {
                    self.pic(
                        id + 2,
                        [x + 18, y + 8, 192, 108],
                        &title.opening.pages[n].scene.background,
                    );
                    self.text(
                        id + 3,
                        [x + 221, y + 45, 331, 76],
                        18,
                        INK,
                        &title.opening.pages[n].text,
                    );
                }
                Slot::Room(label) => self.text(id + 3, [x + 221, y + 45, 331, 76], 18, INK, &format!("調査　{:03}", label)),
                Slot::Unsupported => {
                    self.text(id + 3, [x + 221, y + 45, 331, 76], 18, INK, "対応範囲外")
                }
                Slot::Empty => {}
            }
        }
        self.atlas(65, "CONFIG_P", [1480, 920], [1067, 679, 52, 38], [416, 0]);
        self.text(
            66,
            [27, 678, 990, 40],
            18,
            INK,
            if p.note.is_empty() {
                "001–008　右クリック / Esc で戻る"
            } else {
                &p.note
            },
        );
        if p.confirm.is_some() {
            self.panel(70, FULL, [20, 12, 20, 160]);
            self.panel(
                71,
                [397, 206, 485, if save { 255 } else { 180 }],
                [87, 30, 57, 255],
            );
            self.text(
                72,
                [456, 254, 420, 50],
                24,
                WHITE,
                if save {
                    "セーブしますか？"
                } else {
                    "ロードしますか？"
                },
            );
            for (id, x, label) in [(73, 495, "YES"), (75, 680, "NO")] {
                let top = if save { 366 } else { 292 };
                self.panel(id, [x, top, 105, 69], [152, 49, 92, 255]);
                self.text(id + 1, [x + 22, top + 14, 80, 46], 22, WHITE, label);
            }
        }
    }
}
pub fn slot_at(x: i32, y: i32) -> Option<usize> {
    if !(6..1140).contains(&x) || !(149..668).contains(&y) {
        return None;
    }
    let dx = x - 6;
    let dy = y - 149;
    (dx % 568 < 566 && dy % 130 < 129).then_some((dy / 130 * 2 + dx / 568) as usize)
}
const RECALL_CHOICE: Rect = [300, 202, 680, 80];
pub(crate) fn choice_rect(count: usize, index: usize) -> Rect {
    [300, 202 - (count as u32 - 1) * 44 + index as u32 * 88, 680, 80]
}

pub(crate) fn recall_choice_hit(x: i32, y: i32) -> bool {
    let [left, top, width, height] = RECALL_CHOICE.map(|n| n as i32);
    (left..left + width).contains(&x) && (top..top + height).contains(&y)
}

pub fn draw(p: &Play, title: &Title) -> anyhow::Result<BTreeMap<u32, Value>> {
    let mut v = View(BTreeMap::new());
    if p.screen == Screen::Investigation {
        v.notices(p);
    }
    let opening = &title.opening;
    let room_page = p.room.as_ref().filter(|_|p.screen==Screen::Investigation).and_then(|r|r.page.as_ref());
    let message = |v: &mut View, page: &crate::story::Page, visible: usize| {
            let [r, g, b, alpha] = p.settings.window_color;
            let base =
                &mut v.atlas(21, "MESSAGE_P", [1480, 920], [0, 505, 1280, 215], [0, 0])["layer"];
            base["opacity"] = json!(u16::from(alpha) * 255 / 100);
            if r != 0 || g != 0 || b != 0 {
                base["filter"] =
                    json!({"add":[f32::from(r)/100.,f32::from(g)/100.,f32::from(b)/100.]});
            }
            v.atlas(22, "MESSAGE_P", [1480, 920], [0, 505, 1280, 215], [0, 220])["layer"]["opacity"] =
                json!(u16::from(alpha) * 46 / 100);
            if let Some(name) = &page.speaker {
                v.text(23, [279, 531, 700, 38], 24, WHITE, name);
            }
            let choices = p.room.as_ref().filter(|_| p.screen == Screen::Investigation).and_then(|room| {
                if let crate::room::Wait::Choice { topics: false, options } = &room.wait { Some((options, room.hover)) } else { None }
            });
            let shown = page.text.chars().take(if choices.is_some() { usize::MAX } else { visible }).collect::<String>();
            if let Some((options, hover)) = choices { v.choice_rows(options, hover); }
            v.text(24, [280, 576, 940, 110], 28, WHITE, &shown);
            if p.screen == Screen::Recall && let Some(option) = p.recall_choice() {
                v.atlas(60, "MESSAGE_P", [1480, 920], RECALL_CHOICE,
                    [0, if p.choice_hovered { 520 } else { 440 }]);
                let w = (28 * option.chars().count() as u32).min(RECALL_CHOICE[2]);
                v.text(61, [640 - w / 2, 225, w + 8, 40], 28, WHITE, option);
            }
            v.atlas(
                38,
                "MESSAGE_P",
                [1480, 920],
                [1227, 560, 33, 33],
                [682, 584],
            );
            for (index, button) in BUTTONS.into_iter().enumerate() {
                if p.collapsed && button != Button::Fold {
                    continue;
                }
                let index = index as u32;
                v.atlas(
                    25 + index,
                    "MESSAGE_P",
                    [1480, 920],
                    [591 + 48 * index, 682, 44, 36],
                    [
                        682 + 44 * index,
                        if !button.enabled(p, title) {
                            548
                        } else if button.active(p) {
                            512
                        } else if p.hover == Some(button) {
                            476
                        } else {
                            440
                        },
                    ],
                );
            }
            if p.settings.help
                && let Some(b) = p.hover
            {
                v.text(41, [8, 679, 555, 35], 18, WHITE, b.help());
            }
            if !p.note.is_empty() {
                v.text(39, [275, 680, 305, 37], 18, WHITE, &p.note);
            }
    };
    match if room_page.is_some() { Screen::Story } else {p.screen} {
        Screen::Title | Screen::ExitPrompt => {}
        Screen::Card(i) => v.pic(20, FULL, &opening.cards[i]),
        Screen::Story | Screen::Recall => {
            if p.screen == Screen::Recall && let Some((image, color)) = p.recall_stills.display() {
                v.pic(20, FULL, image);
                if let Some(color) = color {
                    let op = v.layer(85, FULL, json!({"kind":"solid","color":color}), None);
                    op["layer"]["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
                }
                return Ok(v.0);
            }
            let page = if let Some(page)=room_page {page} else if p.screen == Screen::Recall { &p.recall_pages[p.recall_at] } else { &opening.pages[p.page] };
            v.pic(20, FULL, &page.scene.background);
            if room_page.is_some() && let Some(room) = &p.room {
                v.room_images(room, p.soot_overlay_path())?;
            }
            if p.message_hidden || p.recall_ramp.as_ref().is_some_and(|r| r.to == 255) {
                return Ok(v.0);
            }
            message(&mut v, page, p.visible);
        }
        Screen::Settings => v.settings(p, title),
        Screen::Bonus => v.bonus(p, title),
        Screen::Music => v.music(p),
        Screen::RecallMenu => {
            v.pic(20, FULL, "silky/layer/SCENEMODE_BG.AKB");
            v.atlas(21, "SCENEMODE_P", [1280,920], [8,300,210,164], [210,328]);
            if let Some(menu) = &p.recall_menu {
                for area in &menu.controls {
                    let i = area.id as usize;
                    if matches!(area.id, 0xa00 | 0xa02) {
                        let column = area.id - 0xa00;
                        v.atlas(22 + column, "SCENEMODE_P", [1280,920], area.rect,
                            [210 * column, 164 * u32::from(menu.hover == Some(area.id))]);
                        continue;
                    }
                    if area.id == 768 {
                        v.atlas(55, "SCENEMODE_P", [1280,920], area.rect,
                            [630, 600 + 57 * u32::from(menu.hover == Some(area.id))]);
                        continue;
                    }
                    let Some(&unlocked) = menu.unlocked.get(i) else { continue };
                    let [x,y,w,h] = area.rect;
                    v.atlas(30+area.id*2, "SCENEMODE_P", [1280,920], [x,y,w,h],
                        [630,if !unlocked {450} else if menu.hover==Some(area.id) {150} else {0}]);
                    if unlocked {
                        v.atlas(31+area.id*2, "SCENE_THUMB", [768,432], [x+3,y+3,256,144],
                            [(area.id%3)*256,(area.id/3)*144]);
                    }
                }
            }
            if !p.note.is_empty() { v.text(60,[280,630,900,45],20,WHITE,&p.note); }
        }
        Screen::Gallery => v.gallery(p, title),
        Screen::Viewer => v.viewer(p, title),
        Screen::Notebook => v.notebook(p, title),
        Screen::Save | Screen::Load => {
            v.slots(p, title);
            if p.screen == Screen::Load && p.confirm.is_none() && !p.quick.is_empty() {
                v.panel(67, [860, 677, 190, 39], INK);
                v.text(68, [872, 680, 175, 36], 20, WHITE, "クイック一覧");
            }
        }
        Screen::QuickList | Screen::Backlog => {
            let log = p.screen == Screen::Backlog;
            let background = p.room.as_ref().map_or(&opening.pages[p.page].scene.background, |room| &room.scene.background);
            v.pic(20, FULL, background);
            v.panel(21, FULL, [42, 19, 43, 232]);
            v.text(
                22,
                [65, 28, 1000, 48],
                30,
                WHITE,
                if log {
                    "メッセージ履歴"
                } else {
                    "クイックロード"
                },
            );
            let start = p.log_end.saturating_sub(LOG_ROWS);
            let rows = if log { p.log_end - start } else { p.quick.len() };
            for row in 0..rows {
                let h = if log { 114 } else { 56 };
                let y = 84 + h * row as u32;
                let id = 30 + row as u32 * 2;
                v.panel(id, [65, y, 1140, h - 4], [84, 47, 75, 255]);
                let text = if log {
                    let Some((speaker, text, voice)) = p.log_line(title, start + row) else {continue};
                    format!("{}　{}{}", speaker, if voice.is_some() { "♪　" } else { "" }, text)
                } else {
                    match &p.quick[row] {
                        crate::slots::quick::Entry::Opening(page) =>
                            format!("Q.{:02}　{}", row + 1, opening.pages[*page].text.lines().next().unwrap_or("")),
                        crate::slots::quick::Entry::Room { module, label, .. } =>
                            format!("Q.{:02}　{module}　{label:03}", row + 1),
                    }
                };
                v.text(
                    id + 1,
                    [78, y + 4, if log { 982 } else { 1110 }, h - 8],
                    22,
                    WHITE,
                    &text,
                );
                if log {
                    v.text(
                        170 + row as u32,
                        [1085, y + 30, 110, 35],
                        18,
                        WHITE,
                        "ジャンプ",
                    );
                }
            }
            if log {
                v.text(
                    62,
                    [70, 667, 860, 44],
                    20,
                    WHITE,
                    "▲ 前へ　　 ▼ 次へ　　 ♪ 行をクリックして音声再生",
                );
            }
            v.panel(63, [1030, 666, 175, 47], INK);
            v.text(64, [1070, 672, 140, 38], 22, WHITE, "戻る");
        }
        Screen::Investigation => {
            let Some(room)=p.room.as_ref() else {return Ok(v.0);};
            if let Some(path) = &p.movie_surface {
                if p.movie_visible { v.pic(20, FULL, path); } else { v.panel(20, FULL, [0, 0, 0, 255]); }
                // A live 20/1 transition can reveal a player which has
                // already started, independently of the 23/3 wait.
                if matches!(room.wait, crate::room::Wait::Cover { .. })
                    && let Some(color) = room.cover_color()
                {
                    let layer = &mut v.layer(85, FULL, json!({"kind":"solid","color":color}), None)["layer"];
                    layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
                }
                return Ok(v.0);
            }
            if let Some(staff) = room.staff {
                v.staff(staff.frame());
            } else {
                v.pic(20, FULL, &room.scene.background);
            }
            if !p.message_hidden && let Some(page) = room.effect_page() {
                message(&mut v, page, usize::MAX);
            }
            if let crate::room::Wait::ScreenShift { x, y } = room.wait {
                let asset = room.shift_surface.as_deref().ok_or_else(|| anyhow::anyhow!("missing screen shift capture"))?;
                v.screen_shift(asset, x, y);
                return Ok(v.0);
            }
            if let Some((asset, opacity)) = room.presentation_fade() {
                let id = if room.effect_page().is_some() { 649 } else { 23 };
                let layer = &mut v.layer(id, FULL, json!({"kind":"image","asset":asset}), None)["layer"];
                if id == 649 { layer["order"] = json!([20, id]); }
                layer["opacity"] = json!(opacity);
                layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
                return Ok(v.0);
            }
            if room.staff.is_some() {
                if let Some(color) = room.cover_color() {
                    let layer = &mut v.layer(85, FULL, json!({"kind":"solid","color":color}), None)["layer"];
                    layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
                }
                return Ok(v.0);
            }
            if room.wait == crate::room::Wait::TextEffect {
                let frame = room.text_effect.frame()?;
                if !frame.parts.is_empty() {
                    let layer = &mut v.layer(648, FULL, json!({"kind":"mesh","frame":frame}), None)["layer"];
                    layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
                }
                let alpha = room.text_effect.black_alpha();
                if alpha > 0 {
                    let layer = &mut v.layer(649, FULL, json!({"kind":"image","asset":"silky/layer/BLACK.AKB"}), None)["layer"];
                    layer["opacity"] = json!(alpha);
                    layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
                }
                return Ok(v.0);
            }
            if let crate::room::Wait::DisplayFlash(flash) = room.wait {
                use crate::room::display_flash::{RISE, Sample};
                let loaded = |slot: usize| {
                    let (rule, texture) = room.requested_rule(slot)?;
                    let (key, mask) = p.room_rules[slot].as_ref()?;
                    (*key == rule).then_some((texture, mask.as_str()))
                };
                let reveal = |layer: &mut Value, mask: &str, (channel, offset): (&str, u32), subtract: bool| {
                    let operation = if subtract { "subtract" } else { "limit" };
                    layer["filter"] = json!({"mask":{"asset":mask,"channel":channel,"scale":-1.0,
                        "offset":offset,"alpha_operation":operation}});
                    layer["blend"] = json!({"stored_byte":{"mode":"add"}});
                };
                if let Some(pair) = flash.full_pair() {
                    v.0.remove(&20);
                    v.pic(20, FULL, room.flash_surface()?);
                    for (slot, asset) in pair.into_iter().enumerate() {
                        let layer = &mut v.layer(648 + slot as u32, FULL, json!({"kind":"image","asset":asset}), None)["layer"];
                        layer["blend"] = json!({"stored_byte":{"mode":"add"}});
                    }
                    return Ok(v.0);
                }
                match flash.sample() {
                    Sample::Pulse { slot, y, threshold, subtract } => {
                        let Some((asset, mask)) = loaded(slot) else { return Ok(v.0); };
                        let layer = &mut v.layer(648, [0, y, 1280, 720], json!({"kind":"image","asset":asset}), None)["layer"];
                        reveal(layer, mask, flash.rule_channel(slot, threshold), subtract);
                    }
                    Sample::PairedRules { thresholds } => {
                        let (Some(first), Some(second)) = (loaded(0), loaded(1)) else { return Ok(v.0); };
                        for (slot, (asset, mask)) in [first, second].into_iter().enumerate() {
                            let layer = &mut v.layer(648 + slot as u32, FULL, json!({"kind":"image","asset":asset}), None)["layer"];
                            reveal(layer, mask, flash.rule_channel(slot, thresholds[slot]), false);
                        }
                    }
                    Sample::Fade { asset, opacity } => {
                        let layer = &mut v.layer(649, FULL, json!({"kind":"image","asset":asset}), None)["layer"];
                        layer["opacity"] = json!(opacity);
                        layer["blend"] = json!({"stored_byte":{"mode":"add"}});
                    }
                    Sample::Rise { first, threshold, surface } => {
                        let Some((asset, mask)) = loaded(0) else { return Ok(v.0); };
                        let layer = &mut v.layer(648, FULL, json!({"kind":"image","asset":RISE[0]}), None)["layer"];
                        layer["opacity"] = json!(first);
                        layer["blend"] = json!({"stored_byte":{"mode":"add"}});
                        let layer = &mut v.layer(649, FULL, json!({"kind":"image","asset":asset}), None)["layer"];
                        reveal(layer, mask, flash.rule_channel(0, threshold), false);
                        if surface > 0 {
                            let asset = room.flash_surface()?;
                            let layer = &mut v.layer(650, FULL, json!({"kind":"image","asset":asset}), None)["layer"];
                            layer["opacity"] = json!(surface);
                            layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
                        }
                    }
                    Sample::Clear => {}
                    Sample::Expanding { scale, opacity } => {
                        let edge = (1.0 - scale.recip()) * 0.5;
                        let uv = [edge, edge, 1.0 - edge, 1.0 - edge];
                        let layer = &mut v.layer(648, FULL, json!({"kind":"image","asset":"silky/layer/EFF03.AKB"}), Some(uv))["layer"];
                        layer["opacity"] = json!(opacity);
                        layer["order"] = json!([20, 648]);
                        layer["filter"] = json!({"encoded_sampling":true});
                        layer["blend"] = json!({"stored_byte":{"mode":"add"}});
                    }
                }
                return Ok(v.0);
            }
            if let crate::room::Wait::RuleFlash { step } = room.wait {
                if let Some((rule, texture)) = room.requested_rule(0)
                    && let Some((_, mask)) = p.room_rules[0].as_ref().filter(|(key, _)| *key == rule) {
                    let layer = &mut v.layer(648, FULL, json!({"kind":"image","asset":texture}), None)["layer"];
                    let phase = 512 * u32::from(step % 6) / 5;
                    let operation = if step < 6 { "limit" } else { "subtract" };
                    layer["filter"] = json!({"mask":{"asset":mask,"channel":"red","scale":-1.0,
                        "offset":phase,"alpha_operation":operation}});
                    layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
                }
                return Ok(v.0);
            }
            v.room_images(room, p.soot_overlay_path())?;
            for (index, (asset, rect)) in room.revealed_strips.iter().enumerate() {
                let layer = v.surface_region(200 + index as u32, asset, *rect);
                layer["order"] = json!([20, 2 + index as u32]);
            }
            if let crate::room::Wait::RevealStrip { mask, frames, step, .. } = room.wait {
                if let Some((_, path)) = p.room_rules[0].as_ref().filter(|(key, _)| *key == mask)
                    && let Some((_, source)) = room.requested_rule(0) {
                    let layer = v.surface_region(264, source, mask.rect);
                    let phase = if frames == 1 { 512 } else { (512 * u64::from(step) / u64::from(frames - 1)).min(512) };
                    layer["filter"] = json!({"mask":{"asset":path,"channel":"red","scale":-1.0,"offset":phase}});
                }
                return Ok(v.0);
            }
            if let Some((background, tween)) = room.surface_tween() {
                let op = v.layer(21, FULL, json!({"kind":"image","asset":background}), None);
                if let Some(rule) = tween.rule {
                    let Some((_, path)) = p.room_rules[0].as_ref().filter(|(id, _)| *id == crate::room::RuleMask::full(rule)) else {
                        v.0.remove(&21);
                        return Ok(v.0);
                    };
                    op["layer"]["filter"] = json!({"mask":{"asset":path,"channel":"red","scale":-1.0,"offset":tween.offset()}});
                } else {
                    op["layer"]["opacity"] = json!(tween.opacity());
                }
                op["layer"]["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
                return Ok(v.0);
            }
            if let Some(offset) = room.cover_rule_offset() {
                if let Some((rule, texture)) = room.requested_rule(0)
                    && let Some((_, mask)) = p.room_rules[0].as_ref().filter(|(key, _)| *key == rule) {
                    let layer = &mut v.layer(85, FULL, json!({"kind":"image","asset":texture}), None)["layer"];
                    layer["filter"] = json!({"mask":{"asset":mask,"channel":"red","scale":-1.0,"offset":offset}});
                    layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
                }
                return Ok(v.0);
            }
            if let Some(color) = room.cover_color() {
                let op = v.layer(85, FULL, json!({"kind":"solid","color":color}), None);
                op["layer"]["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
                return Ok(v.0);
            }
            if let crate::room::Wait::Choice { topics, options } = &room.wait {
                v.choice_rows(options, room.hover);
                if !topics { return Ok(v.0); }
                if let Some(back) = title.room_maps.hotspot_controls.iter().find(|area| area.id == 256) {
                    v.atlas(47, "MOVE_P", [1600, 1200], back.rect, [1143, 854 + 57 * u32::from(room.hover == Some(100))]);
                }
            }
            if !matches!(room.wait, crate::room::Wait::Action(_) | crate::room::Wait::Evidence(_) | crate::room::Wait::Hotspot { .. } | crate::room::Wait::Navigation { .. } | crate::room::Wait::Choice { topics: true, .. }) {
                if room.wait == crate::room::Wait::NotebookHint {
                    v.atlas(36, "MESSAGE_P", [1480,920], [591 + 48*11,682,44,36],
                        [682 + 44*11, if p.notebook_hint_step % 2 == 0 {512} else {440}]);
                }
                return Ok(v.0);
            }
            let atlas = [1600, 1200];
            if let crate::room::Wait::Action(enabled)=&room.wait {
                v.atlas(22, "MOVE_P", atlas, [985, 61, 295, 68], [1268, 786]);
                if p.action_skip_available() {
                    v.atlas(47, "MOVE_P", atlas, [1197, 679, 52, 38],
                        [1093, 38 * u32::from(room.hover == Some(100))]);
                    if let Some(prompt) = p.action_skip { v.action_skip(prompt); }
                }
                for (area, (id, _)) in title.room_maps.actions.iter().filter(|a| a.id < 4)
                    .zip(enabled.iter().enumerate().filter(|(_, active)| **active)) {
                    let hovered = room.hover == Some(id as i32 + 1);
                    v.atlas(41 + area.id, "MOVE_P", atlas, area.rect, [380 * id as u32, 152 + 134 * u32::from(hovered)]);
                }
            } else if matches!(room.wait, crate::room::Wait::Evidence(_)) {
                v.atlas(22, "MOVE_P", atlas, [940, 29, 340, 80], [1221, 854]);
                for (area, (index, name)) in title.room_maps.evidence_controls.iter()
                    .filter(|area| area.id < 5).zip(room.wait.evidence_items()) {
                    let choice = Some(index as i32 + 1);
                    let row = if room.hover != choice { 0 } else if room.pressed_door == choice { 2 } else { 1 };
                    v.atlas(41 + area.id, "PURSUE_P", [1480, 1500], area.rect, [208 * index as u32, 208 * row]);
                    if room.hover == choice {
                        v.text(40, [716, 695, 378, 18], 17, WHITE, name);
                    }
                }
            } else if let crate::room::Wait::Navigation { enabled, marked, cancel } = &room.wait {
                v.atlas(22, "MOVE_P", atlas, [860, 29, 419, 100], [1143, 554]);
                v.atlas(25, "MOVE_P", atlas, [50, 156, 604, 421], [0, 554]);
                v.atlas(26, "MOVE_P", atlas, [672, 156, 539, 421], [604, 554]);
                for area in &title.room_maps.navigation_controls {
                    if let Some(&available) = enabled.get(area.id as usize) {
                        let door = Some(area.id as i32 + 1);
                        let pointer_row = if room.hover != door { 0 } else if room.pressed_door == door { 2 } else { 1 };
                        let row = if !available { 3 } else if pointer_row > 0 && !marked[area.id as usize] {
                            pointer_row + 3
                        } else { pointer_row };
                        v.atlas(41 + area.id, "MOVE01_P", [1000, 1800], area.rect, [166 * area.id, 298 * row]);
                    } else if *cancel && area.id == 256 {
                        v.atlas(47, "MOVE_P", atlas, area.rect, [1143, 854 + 57 * u32::from(room.hover == Some(100))]);
                    }
                }
            } else if matches!(room.wait,crate::room::Wait::Hotspot{..}) {
                if let Some(h)=&p.room_highlight {v.room_highlight(h.rect,&h.path);}
                v.atlas(22, "MOVE_P", atlas, [860, 29, 419, 100], [1143, 654]);
                if let Some(area)=title.room_maps.hotspot_controls.iter().find(|a|a.id==256){
                    v.atlas(41,"MOVE_P",atlas,area.rect,[1143,854+57*u32::from(room.hover==Some(100))]);
                }
            }
            v.atlas(23, "MOVE_P", atlas, [0, 687, 545, 30], [548, 30]);
            v.atlas(24, "MOVE_P", atlas, [602, 687, 513, 30], [548, 0]);
            for i in 0..8 {
                v.atlas(
                    30 + i,
                    "MOVE_P",
                    atlas,
                    [40 + 60 * i, 679, 52, 38],
                    [80 + 52 * i, if p.room_footer_enabled(0xf00 + i) { 0 } else { 114 }],
                );
            }
            if matches!(room.wait, crate::room::Wait::Evidence(_)) {
                let opacity = room.evidence_fade.opacity();
                for (_, item) in v.0.range_mut(22..=45) {
                    item["layer"]["opacity"] = json!(opacity);
                    item["layer"]["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
                }
            } else if let (crate::room::Wait::Navigation { .. }, Some(door @ 1..=6)) = (&room.wait, room.hover) {
                let number = if door <= 3 { 100 + door } else { 197 + door };
                v.text(40, [657, 688, 610, 30], 17, WHITE, &format!("{number}号室へ移動する"));
            } else if !p.note.is_empty() {
                v.text(40, [657, 688, 610, 30], 17, WHITE, &p.note);
            }
        }
    }
    if p.screen == Screen::Story && p.message_offset != 0 {
        for (&id, l) in &mut v.0 {
            if id > 20 {
                let y = l["layer"]["rect"][1].as_i64().unwrap_or(0);
                l["layer"]["rect"][1] = json!(y + i64::from(p.message_offset));
            }
        }
    }
    if let Some(action) = p.system_action {
        use super::play::SystemAction;
        v.panel(2000, [420, 270, 440, 150], INK);
        if action == SystemAction::EndRecall {
            let opt = if p.remember_recall_exit { "☑ 次回は確認しない" } else { "□ 次回は確認しない" };
            v.text(2003, [650,390,195,28], 16, WHITE, opt);
        }
        v.text(
            2001,
            [470, 287, 370, 42],
            24,
            WHITE,
            match action {
                SystemAction::EndRecall => "回想選択に戻りますか？",
                SystemAction::ReleaseGallery => "すべてのCGを解放しますか？",
                SystemAction::Title => "タイトルへ戻りますか？",
                SystemAction::Exit => "ゲームを終了しますか？",
                SystemAction::Jump(_) | SystemAction::JumpRoom(_) => "このメッセージに戻りますか？",
            },
        );
        v.text(
            2002,
            [485, 350, 300, 44],
            23,
            WHITE,
            "　はい　　　　　いいえ",
        );
    }
    Ok(v.0)
}
#[path = "ui_controls.rs"]
mod controls;
#[path = "ui_music.rs"]
mod music;
#[path = "ui_gallery.rs"]
mod gallery;
#[path = "ui_notebook.rs"]
mod notebook;
