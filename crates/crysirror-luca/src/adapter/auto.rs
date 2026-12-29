// SPDX-License-Identifier: MPL-2.0
//! Harmonia FHD MESSAGE countdown. LOG_END and fast-forward have their
//! own completion rules. Time is the host's logical presentation clock.
use super::Language;

/// Native MESSAGE sliders (0x2EF430). These are slider steps, not milliseconds.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AutoTiming {
    /// Fixed delay in quarter-second steps (0–12).
    pub base: u8,
    /// Per-unit delay in 1/80-second steps (0–15).
    pub per_unit: u8,
}

impl Default for AutoTiming {
    fn default() -> Self {
        // 0x8F2A0 initializes +28 to 4. This title overrides +32 in 0x5BE30.
        Self {
            base: 4,
            per_unit: 4,
        }
    }
}

impl AutoTiming {
    fn duration_ms(self, units: u64) -> u64 {
        // The native layout caps each plain page at the adapter boundary.
        // Divide once after multiplying. Short captions still hold two ticks.
        let ticks = 15 * u64::from(self.base) + 12 * u64::from(self.per_unit) * units / 16;
        (ticks.max(2) * 1000).div_ceil(60)
    }
}

#[derive(Default)]
pub(super) struct AutoRead {
    pub enabled: bool,
    units: u64,
    text_ms: u64,
    deadline: Option<u64>,
    voiced: bool,
}

impl AutoRead {
    /// Win64 0x1CB150 uses only newly laid out glyphs. The supported plain
    /// MESSAGE form has no ruby or formatting. Count after removing the
    /// explicit break and before appending to a retained page.
    pub fn caption(&mut self, text: &str, language: Language, timing: AutoTiming) {
        let mut units = text.encode_utf16().count() as u64;
        if language == Language::English {
            units /= 2;
        }
        self.units = units;
        self.retime(timing);
    }

    pub(super) fn retime(&mut self, timing: AutoTiming) {
        self.text_ms = timing.duration_ms(self.units);
    }

    pub fn armed(&self) -> bool {
        self.deadline.is_some()
    }

    pub fn disarm(&mut self) {
        self.deadline = None;
        self.voiced = false;
    }

    /// Arm only after publication and at the actual input wait. The voice
    /// and text timers overlap. While the voice is live the native timer
    /// cannot fall below 12 ticks (0x8B920, 0x2D4380). VOICE.PAK in this
    /// profile has no attribute 6 per-clip adjustment.
    pub fn due(&mut self, now: u64, playing: bool) -> bool {
        let end = self
            .deadline
            .get_or_insert_with(|| now.saturating_add(self.text_ms));
        if self.voiced && !playing {
            *end = (*end).max(now.saturating_add(200));
        }
        self.voiced = playing;
        !playing && now >= *end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_settings_use_native_ranges_and_round_only_after_the_whole_line() {
        let config = |timing: serde_json::Value| {
            serde_json::from_value::<super::super::Config>(serde_json::json!({
                "language":"en","font":"default","auto_timing":timing
            }))
            .unwrap()
        };
        let low = config(serde_json::json!({"base":0,"per_unit":0}));
        low.validate().unwrap();
        assert_eq!(low.auto_timing.duration_ms(100), 34);
        let varied = config(serde_json::json!({"per_unit":1}));
        assert_eq!(varied.auto_timing.duration_ms(5), 1050);
        let high = config(serde_json::json!({"base":12,"per_unit":15}));
        high.validate().unwrap();
        assert_eq!(high.auto_timing.duration_ms(4), 3750);
        assert!(config(serde_json::json!({"base":13})).validate().is_err());
        assert!(
            config(serde_json::json!({"per_unit":16}))
                .validate()
                .is_err()
        );
    }

    #[test]
    fn changing_options_retimes_the_held_caption_before_resuming_auto() {
        let mut auto = AutoRead::default();
        auto.caption("abcde", Language::English, AutoTiming::default());
        auto.retime(AutoTiming {
            base: 1,
            per_unit: 4,
        });
        assert!(!auto.due(10, false));
        assert!(!auto.due(359, false));
        assert!(auto.due(360, false));
    }

    #[test]
    fn default_sliders_use_localized_units_and_overlap_with_voice() {
        let mut auto = AutoRead::default();
        auto.caption("abcde", Language::English, AutoTiming::default());
        assert!(!auto.due(50, true));
        assert!(!auto.due(300, false));
        assert!(!auto.due(1149, false));
        assert!(auto.due(1150, false));
        auto.disarm();
        auto.caption("甲乙丙", Language::SimplifiedChinese, AutoTiming::default());
        assert!(!auto.due(0, false));
        assert!(!auto.due(1149, false));
        assert!(auto.due(1150, false));
        auto.disarm();
        auto.caption("あ", Language::Japanese, AutoTiming::default());
        assert!(!auto.due(0, true));
        assert!(!auto.due(3500, true));
        assert!(!auto.due(3520, false));
        assert!(!auto.due(3719, false));
        assert!(auto.due(3720, false));
    }
}
