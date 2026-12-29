// SPDX-License-Identifier: MPL-2.0
//! Per-entry levels in the Harmonia FHD audio banks.
use anyhow::{Result, ensure};
use crysirror_core::service::EncodedAudio;
use crysirror_resource::{Archive, DecodeContext, read_all};

#[derive(Clone)]
pub(crate) struct Clip {
    pub source: EncodedAudio,
    pub gain: f32,
}

impl Clip {
    pub(crate) fn load(
        bank: &dyn Archive,
        id: u32,
        cx: &DecodeContext,
        limit: u64,
    ) -> Result<Self> {
        Self::load_with_steps(bank, id, cx, limit, None)
    }

    pub(crate) fn load_with_steps(
        bank: &dyn Archive,
        id: u32,
        cx: &DecodeContext,
        limit: u64,
        override_steps: Option<i8>,
    ) -> Result<Self> {
        let reader = bank.open(id, cx)?;
        let bytes = read_all(&*reader, cx.limits.max_entry_size.min(limit))?;
        let bytes = if bytes.starts_with(b"OGGPAK") {
            std::sync::Arc::from(crysirror_resource::luca_pak::ogg_variant(&bytes, 48_000)?)
        } else {
            bytes.into()
        };
        cx.check_cancelled()?;
        let meta = bank.entry_metadata(id);
        // Attribute 1 has a different meaning in image banks. The audio
        // reader at 0x15399A takes its low word and a signed byte from 2.
        let level = meta["luca_link"].as_u64().unwrap_or(0) as u16;
        let steps =
            override_steps.unwrap_or_else(|| meta["luca_attr2"].as_u64().unwrap_or(0) as u8 as i8);
        let gain = correction(level, steps);
        ensure!(
            gain <= 16.,
            "LUCA clip {id} exceeds shared decode gain range"
        );
        Ok(Self {
            source: EncodedAudio {
                bytes,
                frame_limit: None,
            },
            gain,
        })
    }
}

fn correction(level: u16, steps: i8) -> f32 {
    // 0x1539C7..0x153A0B rounds before division. The playback routine
    // at 0x155598 multiplies only for a strictly positive result.
    let units = (f32::from(level) * 10f32.powf(f32::from(steps) * 0.25 / 20.) + 0.5).trunc();
    if units > 0. { units / 32767. } else { 1. }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn levels_round_before_conversion_and_zero_is_unscaled() {
        assert_eq!(correction(0, 0), 1.);
        assert_eq!(correction(32767, 0), 1.);
        assert_eq!(correction(1, -128), 1.);
        assert_eq!(correction(10000, -24), 5012. / 32767.);
        assert_eq!(correction(10000, 24), 19953. / 32767.);
    }
}
