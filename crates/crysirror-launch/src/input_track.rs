// SPDX-License-Identifier: MPL-2.0
//! Deterministic frontend input for native VM/service regression runs.
use anyhow::{ensure, Context, Result};
use crysirror_core::service::{buttons, extended_keys, ControllerInputSample, InputSourcesFrame, InputFrame};
use serde::Deserialize;
use std::{io::Read, path::Path};

/// Optional single port-1 device specimen, in the same normalized button
/// and axis order as ControllerInputSample. No OS permissions or live device
/// impersonation: this structure exists only for a caller's input replay.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordedPad {
    #[serde(default)] axes:[f32;8],
    #[serde(default)] buttons:[f32;17],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    #[serde(default)]
    pad:Option<RecordedPad>,
    frame: u32,
    #[serde(default)]
    down: Option<Vec<String>>,
    #[serde(default)]
    pressed: Vec<String>,
    #[serde(default)]
    pointer: Option<[i32; 2]>,
    #[serde(default)]
    text: Option<String>,
}
const EXTRA: &[(&str, u64)] = &[
    ("g", extended_keys::KEY_G),
    ("k", extended_keys::KEY_K),
    ("o", extended_keys::KEY_O),
    ("p", extended_keys::KEY_P),
    ("u", extended_keys::KEY_U),
    ("x", extended_keys::KEY_X),
    ("y", extended_keys::KEY_Y),
    ("minus", extended_keys::MINUS),
    ("plus", extended_keys::PLUS),
];

struct KeyboardSample {
    frame: u32,
    input: InputFrame,
    held: u64,
    pulse: u64,
}
#[derive(Default)]
pub struct InputTrack(
    Vec<KeyboardSample>,
    std::collections::BTreeMap<u32, String>,
    Vec<(u32,ControllerInputSample)>,
);
impl InputTrack {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 1024 * 1024, "input track exceeds 1 MiB");
        Self::parse(&bytes).with_context(|| format!("input track {}", path.display()))
    }
    fn parse(bytes: &[u8]) -> Result<Self> {
        let entries: Vec<Entry> = serde_json::from_slice(bytes)?;
        ensure!(entries.len() <= 100_000, "input track event limit");
        let mut state = InputFrame::default();
        let mut result = Vec::new();
        let mut pads = Vec::new();
        let mut text = std::collections::BTreeMap::new();
        let mut held = 0;
        let bits = |names: &[String]| -> Result<(u64, u64)> {
            ensure!(
                names.len() <= buttons::NAMES.len() + EXTRA.len(),
                "input track button limit"
            );
            let (mut standard, mut extra) = (0, 0);
            for name in names {
                let (mask, bit) =
                    if let Some(&(_, bit)) = buttons::NAMES.iter().find(|(n, _)| *n == name) {
                        (&mut standard, bit)
                    } else {
                        let bit = EXTRA
                            .iter()
                            .find(|(n, _)| *n == name)
                            .with_context(|| format!("unknown input key '{name}'"))?
                            .1;
                        (&mut extra, bit)
                    };
                ensure!(*mask & bit == 0, "duplicate input key '{name}'");
                *mask |= bit;
            }
            Ok((standard, extra))
        };
        for entry in entries {
            ensure!(
                result
                    .last()
                    .is_none_or(|s: &KeyboardSample| s.frame < entry.frame),
                "input frames must strictly increase"
            );
            if let Some(pad) = entry.pad {
                let sample = ControllerInputSample {
                    id: 0,
                    axes: pad.axes,
                    buttons: pad.buttons,
                };
                InputSourcesFrame {
                    controller_backend: true,
                    controllers: vec![sample.clone()],
                    ..Default::default()
                }
                .validate()?;
                pads.push((entry.frame, sample));
            }
            if let Some(down) = entry.down {
                (state.buttons_down, held) = bits(&down)?;
            }
            let (pressed, pulse) = bits(&entry.pressed)?;
            state.buttons_pressed = pressed;
            if let Some([x, y]) = entry.pointer {
                state.pointer_x = x;
                state.pointer_y = y;
            }
            if let Some(value) = entry.text {
                ensure!(
                    value.len() <= 16384 && !value.chars().any(char::is_control),
                    "invalid committed text in input track"
                );
                text.insert(entry.frame, value);
            }
            result.push(KeyboardSample {
                frame: entry.frame,
                input: state,
                held,
                pulse,
            });
        }
        Ok(Self(result, text, pads))
    }
    fn sample(&self, frame: u32) -> Option<&KeyboardSample> {
        let end = self.0.partition_point(|s| s.frame <= frame);
        self.0[..end].last()
    }

    /// Preserve the actual keyboard independently from the physical controller;
    /// do not manufacture WASD keypresses for an analogue-stick replay.
    pub fn sources_at(&self, frame: u32, keyboard: InputFrame) -> InputSourcesFrame {
        let n = self.2.partition_point(|(f, _)| *f <= frame);
        // Extended keys have a level-only API. Project a pulse for just
        // its event frame, even when seeking or replaying out of order.
        let extended_keys = self
            .sample(frame)
            .map_or(0, |s| s.held | if s.frame == frame { s.pulse } else { 0 });
        InputSourcesFrame {
            keyboard_pointer: keyboard,
            controller_backend: n != 0,
            controllers: if n != 0 {
                vec![self.2[n - 1].1.clone()]
            } else {
                Vec::new()
            },
            extended_keys,
        }
    }
    pub fn has_text(&self) -> bool {
        !self.1.is_empty()
    }
    pub fn text_at(&self, frame: u32) -> Option<&str> {
        self.1.get(&frame).map(String::as_str)
    }
    pub fn at(&self, frame: u32) -> InputFrame {
        let Some(sample) = self.sample(frame) else {
            return InputFrame::default();
        };
        let mut state = sample.input;
        if sample.frame != frame {
            state.buttons_pressed = 0;
        }
        state
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn physical_samples_stay_separate_from_keyboard_and_persist_until_neutral() {
        let track=InputTrack::parse(br#"[{"frame":2,"pad":{"axes":[-0.75,0,0.25,0,0,0,0,0]}},{"frame":5,"pad":{}}]"#).unwrap();
        assert!(!track.sources_at(1,track.at(1)).controller_backend);
        assert_eq!(track.at(3).buttons_down,0);
        assert_eq!(track.sources_at(3,track.at(3)).controllers[0].axes[0],-0.75);
        assert_eq!(track.sources_at(5,track.at(5)).controllers[0].axes,[0.;8]);
        assert!(InputTrack::parse(br#"[{"frame":1,"pad":{"axes":[2,0,0,0,0,0,0,0]}}]"#).is_err());
    }
    #[test]
    fn holds_pointer_and_keys_but_not_pulses() {
        let track = InputTrack::parse(br#"[{"frame":2,"down":["mouse_left"],"pressed":["4"],"pointer":[200,330]},{"frame":5,"down":[]}]"#).unwrap();
        assert_eq!(track.at(1), InputFrame::default());
        assert_eq!(track.at(2).buttons_pressed, buttons::KEY_4);
        assert_eq!(track.at(4).buttons_down, buttons::MOUSE_LEFT);
        assert_eq!(track.at(4).buttons_pressed, 0);
        assert_eq!((track.at(6).pointer_x, track.at(6).pointer_y), (200, 330));
        assert_eq!(track.at(6).buttons_down, 0);
    }
    #[test]
    fn supplemental_keys_keep_levels_and_short_pulses_separate_from_standard_bits() {
        let track = InputTrack::parse(
            br#"[
            {"frame":3,"down":["enter","g","plus"],"pressed":["x","page_up"]},
            {"frame":6,"pressed":["minus"]},
            {"frame":9,"down":["z"]}
        ]"#,
        )
        .unwrap();
        let extra = |i| track.sources_at(i, track.at(i)).extended_keys;
        let held = extended_keys::KEY_G | extended_keys::PLUS;
        assert_eq!(extra(2), 0);
        assert_eq!(extra(3), held | extended_keys::KEY_X);
        assert_eq!(track.at(3).buttons_down, buttons::ENTER);
        assert_eq!(track.at(3).buttons_pressed, buttons::PAGE_UP);
        assert_eq!(extra(4), held);
        assert_eq!(extra(6), held | extended_keys::MINUS);
        assert_eq!(extra(9), 0);
        assert_eq!(extra(7), held);
        assert!(InputTrack::parse(br#"[{"frame":3,"pressed":["x","x"]}]"#).is_err());
    }
    #[test]
    fn rejects_ambiguous_or_unknown_events() {
        for json in [
            r#"[{"frame":1},{"frame":1}]"#,
            r#"[{"frame":2},{"frame":1}]"#,
            r#"[{"frame":0,"pressed":["unknown"]}]"#,
            r#"[{"frame":0,"down":["4","4"]}]"#,
            r#"[{"frame":0,"extra":true}]"#,
        ] {
            assert!(InputTrack::parse(json.as_bytes()).is_err(), "{json}");
        }
    }
}
