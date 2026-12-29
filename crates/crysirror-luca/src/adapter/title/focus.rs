// SPDX-License-Identifier: MPL-2.0
//! Harmonia FHD 0x30D420. On the cleared title only the middle
//! column pulses. The last column keeps the button's own opacity.
use super::*;
use crysirror_scene::animation::{ScalarOscillator, SignalFade, Waveform};

pub(super) struct Focus {
    start: u64,
    id: u32,
    opacity: u8,
}

// 0x232950 uses the page's half-period or the default set at
// 0x8C542 (40 ticks). The oscillator's time unit here is one tick.
fn sample(elapsed: u64, button: u8) -> Result<u8> {
    const WAVE: ScalarOscillator = ScalarOscillator {
        waveform: Waveform::Sine,
        absolute: false,
        period_ms: 80,
        duration_ms: 0,
        delay_ms: 0,
        sustained: true,
        fade: SignalFade::None,
        seed: 0,
    };
    let tick = elapsed.saturating_mul(60) / 1000;
    let alpha = (128. + 127. * WAVE.sample(tick + 20, 0)?) as u16;
    Ok((u16::from(button) * alpha / 255) as u8)
}

impl Menu {
    pub(super) fn put_focus(&mut self, now: u64, layers: &mut Vec<Value>) -> Result<()> {
        if !self.clear || self.in_story() || self.items().is_empty() {
            self.focus = None;
            return Ok(());
        }
        let start = self.focus.as_ref().map_or(now, |f| f.start);
        let opacity = sample(
            now.saturating_sub(start),
            if self.reveal.is_some() { 0 } else { 255 },
        )?;
        // Append the layer to preserve the normal button IDs, but draw
        // it immediately before its label, below both entrance layers.
        let selected = 2 + self.index;
        for (index, layer) in layers.iter_mut().enumerate().skip(selected) {
            layer["layer"]["order"][1] = json!(index + 1);
        }
        let row = self.items()[self.index] as usize as f32;
        let id = BASE + layers.len() as u32;
        put(layers, self.button(self.index), image(&self.paths[2]));
        let sprite = &mut layers.last_mut().unwrap()["layer"];
        sprite["order"] = json!([6, selected]);
        sprite["opacity"] = json!(opacity);
        sprite["uv"] = json!([1.0f32 / 3., row / 10., 2.0f32 / 3., (row + 1.) / 10.]);
        self.focus = Some(Focus { start, id, opacity });
        Ok(())
    }

    pub(super) fn focus_change(&mut self, now: u64, button: u8) -> Result<Option<Value>> {
        let Some(focus) = &mut self.focus else {
            return Ok(None);
        };
        let opacity = sample(now.saturating_sub(focus.start), button)?;
        if opacity == focus.opacity {
            return Ok(None);
        }
        focus.opacity = opacity;
        Ok(Some(
            json!({"op":"set_opacity","id":focus.id,"opacity":opacity}),
        ))
    }
}

#[test]
fn pulse_multiplies_the_button_fade_and_repeats_after_eighty_ticks() -> Result<()> {
    assert_eq!(sample(0, 255)?, 255);
    assert_eq!(sample(334, 255)?, 128);
    assert_eq!(sample(667, 255)?, 1);
    assert_eq!(sample(1000, 255)?, 128);
    assert_eq!(sample(1334, 255)?, 255);
    assert_eq!(sample(5000, 127)?, 63);
    assert_eq!(sample(5500, 255)?, 217);
    Ok(())
}
