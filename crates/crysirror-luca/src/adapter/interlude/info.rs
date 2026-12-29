// SPDX-License-Identifier: MPL-2.0
//! Win32 0x54EC00, 0x54EE20. A blocking illustrated choice over the live stage.
use super::*;

pub(super) struct Choice {
    pub(super) selected: usize,
    pointer: Option<[i32; 2]>,
    confirmed: Option<u64>,
    sounds: [Clip; 2],
}
fn tile(bank: &dyn Archive, id: u32, cx: &DecodeContext) -> Result<Tile> {
    let src = crate::stage::read_cz(bank, id, cx)?;
    let size = src.size();
    let region = src.region([0, 0], size)?;
    Ok(Tile {
        image: Arc::new(RgbaImage::new(cx.client, size, region.rgba.into())?),
        xy: [0, 0],
    })
}

impl Assets {
    pub(in crate::adapter) fn info(
        bank: &dyn Archive,
        sys: &dyn Archive,
        language: Language,
        mode: u8,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let en = u32::from(language == Language::English);
        let buttons: &[u32] = match mode {
            0..=2 => &[25183, 25184],
            3 => &[25189, 25190, 25184],
            4 => &[25185 + en, 25187 + en],
            _ => bail!("unknown InfoSelect mode {mode}"),
        };
        let mut panel = tile(bank, 25171 + 2 * u32::from(mode) + en, cx)?;
        let [w, h] = panel.image.size();
        panel.xy = [640 - w as i32 / 2, 360 - h as i32 / 2];
        let [x, y] = panel.xy;
        let mut tiles = vec![panel];
        for (i, &id) in buttons.iter().enumerate() {
            let mut button = tile(bank, id, cx)?;
            let [w, h] = button.image.size();
            ensure!(w == 128 && h % 2 == 0, "invalid InfoSelect atlas {id}");
            button.xy = if mode == 3 {
                [x + 126 + 132 * i as i32, y + 144]
            } else {
                [x + 166 + 174 * i as i32, y + 136]
            };
            tiles.push(button);
        }
        Ok(Self {
            tiles,
            kind: Kind::Info(Choice {
                selected: usize::from(mode == 3),
                pointer: None,
                confirmed: None,
                sounds: [
                    Clip::load(sys, 3, cx, 1 << 20)?,
                    Clip::load(sys, 4, cx, 1 << 20)?,
                ],
            }),
        })
    }
}

fn choose(index: usize, items: &[Sprite], input: InputFrame, moved: bool) -> (usize, bool) {
    let keys = input.buttons_pressed;
    let click = keys & buttons::MOUSE_LEFT != 0;
    if click || moved {
        for (i, s) in items.iter().enumerate() {
            let [x, y] = s.xy;
            let [w, h] = s.size.map(|v| v as i32);
            // Expand the native half-height button into a logical hit target.
            let dx = if items.len() == 3 { 2 } else { 16 };
            if ((x - dx) * 3..(x + w + dx) * 3).contains(&input.pointer_x.saturating_mul(2))
                && ((y - 20) * 3..(y + h / 2 + 20) * 3).contains(&input.pointer_y.saturating_mul(2))
            {
                return (i, click);
            }
        }
    }
    let n = items.len();
    if keys & (buttons::LEFT | buttons::UP) != 0 {
        return ((index + n - 1) % n, false);
    }
    if keys & (buttons::RIGHT | buttons::DOWN) != 0 {
        return ((index + 1) % n, false);
    }
    (index, keys & (buttons::ENTER | buttons::SPACE) != 0)
}

impl Choice {
    pub(super) fn poll(
        &mut self,
        host: &mut dyn HostServices,
        vm: &mut Scenario,
        mixer: &mut Mixer,
        event: &Event,
        sprites: &[Sprite],
        t: u64,
        input: InputFrame,
    ) -> Result<bool> {
        let pointer = [input.pointer_x, input.pointer_y];
        let moved = self
            .pointer
            .replace(pointer)
            .is_some_and(|prev| prev != pointer);
        if self.confirmed.is_none() {
            let (next, confirm) = choose(self.selected, &sprites[1..], input, moved);
            if next != self.selected || confirm {
                let cue = usize::from(confirm);
                mixer.task_effect(host, 3 + cue as u32, 24, self.sounds[cue].clone(), 1.)?;
            }
            self.selected = next;
            vm.info_selection(event, next)?;
            if confirm {
                self.confirmed = Some(t)
            }
        }
        let elapsed = self.confirmed.map(|at| t.saturating_sub(at));
        if elapsed.is_some_and(|d| d >= 60) {
            return Ok(true);
        }
        let alpha = elapsed.map_or(t.min(12) * 255 / 12, |d| (60 - d).min(30) * 255 / 30);
        let mut layers = vec![];
        for (i, s) in sprites.iter().enumerate() {
            let [x, y] = s.xy.map(|v| v as f32 * 1.5);
            let [w, mut h] = s.size;
            let selected = i == self.selected + 1;
            if i != 0 {
                h /= 2;
            }
            let source_y = if selected { h } else { 0 };
            let opacity = if selected && elapsed.is_some_and(|v| v < 30 && v % 8 < 4) {
                alpha / 2
            } else {
                alpha
            };
            layers.push(json!({"op":"put","layer":{"id":BASE+i as u32,"order":[60,i],"rect":[x,y,w as f32*1.5,h as f32*1.5],
                "source_crop":[0,source_y,w,h],"opacity":opacity,"paint":{"kind":"image","asset":s.path}}}));
        }
        host.submit_engine(
            vm.client,
            1,
            &serde_json::to_vec(&json!({"layers":layers}))?,
        )?;
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn info_select_wraps_and_only_clicks_inside_a_button() {
        let sprites = [100, 274].map(|x| Sprite {
            path: String::new(),
            xy: [x, 200],
            size: [128, 80],
        });
        let input = |key, x| InputFrame {
            buttons_pressed: key,
            pointer_x: x,
            pointer_y: 310,
            ..Default::default()
        };
        assert_eq!(
            choose(0, &sprites, input(buttons::LEFT, 0), false),
            (1, false)
        );
        assert_eq!(
            choose(1, &sprites, input(buttons::RIGHT, 0), false),
            (0, false)
        );
        assert_eq!(
            choose(0, &sprites, input(buttons::MOUSE_LEFT, 0), true),
            (0, false)
        );
        assert_eq!(choose(0, &sprites, input(0, 425), true), (1, false));
        assert_eq!(
            choose(0, &sprites, input(buttons::MOUSE_LEFT, 425), false),
            (1, true)
        );
        assert_eq!(
            choose(1, &sprites, input(buttons::ENTER, 0), false),
            (1, true)
        );
    }
}
