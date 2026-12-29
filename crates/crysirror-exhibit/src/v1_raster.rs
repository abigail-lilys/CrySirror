// SPDX-License-Identifier: MPL-2.0
//! RLD v1 raster waves (opcodes 0x93–0x96, TmAsyncRaster 0xc640).
//!
//! tmInitRaster(channel 0..1, layer, period, band, amplitude, flag) builds a
//! table of n = height / band + 1 offsets, trunc(sin(2πk/n)·amplitude),
//! and every pass shifts band b of the layer by entry (phase + b), where
//! phase = ((t - t0) mod period)·n / period. tmExitRaster optionally
//! destroys the layer; tmChangeRasterParam rebuilds the table with a new
//! amplitude (when positive) and period (unless -1).
//!
//! The shift is applied through the shared layer wave distortion, which
//! offsets continuous rows rather than whole bands.
use anyhow::{Result, ensure};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Init { channel: u8, layer: i32, period: u32, band: u32, amplitude: i32 },
    Exec(u8),
    Exit { channel: u8, destroy: bool },
    Change { channel: u8, period: Option<u32>, amplitude: i32 },
}

impl Command {
    pub fn parse(op: u16, words: &[i32]) -> Result<Self> {
        let channel = |c: i32| -> Result<u8> {
            ensure!((0..=1).contains(&c), "unsupported ExHibit raster channel {c}");
            Ok(c as u8)
        };
        Ok(match (op, words) {
            (0x93, [c, layer, period, band, amplitude, flag]) => {
                ensure!(*period > 0 && *band > 0 && *flag == 0, "unsupported ExHibit raster period, band or column mode");
                Self::Init { channel: channel(*c)?, layer: *layer, period: *period as u32, band: *band as u32, amplitude: *amplitude }
            }
            (0x94, [c]) => Self::Exec(channel(*c)?),
            (0x95, [c, destroy]) => Self::Exit { channel: channel(*c)?, destroy: *destroy != 0 },
            (0x96, [c, period, amplitude]) => {
                ensure!(*period > 0 || *period == -1, "unsupported ExHibit raster period");
                Self::Change { channel: channel(*c)?, period: (*period > 0).then_some(*period as u32), amplitude: *amplitude }
            }
            _ => anyhow::bail!("unsupported ExHibit raster record"),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Raster {
    pub slot: u8,
    period: u32,
    band: u32,
    amplitude: i32,
    start: Option<u64>,
    pub running: bool,
    shown: Option<u32>,
}

impl Raster {
    pub fn new(slot: u8, period: u32, band: u32, amplitude: i32) -> Self {
        Self { slot, period, band, amplitude, start: None, running: false, shown: None }
    }

    pub fn change(&mut self, period: Option<u32>, amplitude: i32) {
        if amplitude > 0 {
            self.amplitude = amplitude;
        }
        if let Some(p) = period {
            self.period = p;
        }
        self.shown = None;
    }

    /// The filter for this pass over a `size` layer, if the phase moved.
    pub fn tick(&mut self, now: u64, size: [u32; 2]) -> Option<Value> {
        let start = *self.start.get_or_insert(now);
        let n = size[1] / self.band + 1;
        let phase = ((now - start) % u64::from(self.period) * u64::from(n) / u64::from(self.period)) as u32;
        if self.shown == Some(phase) {
            return None;
        }
        self.shown = Some(phase);
        Some(json!({
            "distortion": {
                "kind": "wave",
                "vertical": false,
                "amplitude": (self.amplitude as f32 / size[0].max(1) as f32).clamp(-1., 1.),
                "cycles": size[1] as f32 / (self.band * n) as f32,
                "phase": phase as f32 / n as f32,
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_wave_advances_by_band_steps() -> Result<()> {
        assert_eq!(Command::parse(0x93, &[0, 40, 1000, 8, 8, 0])?,
            Command::Init { channel: 0, layer: 40, period: 1000, band: 8, amplitude: 8 });
        assert!(Command::parse(0x93, &[0, 40, 1000, 8, 8, 1]).is_err());
        let mut r = Raster::new(40, 1000, 8, 8);
        // 600 rows: 76 bands, one step every 1000/76 ms.
        let f = r.tick(0, [800, 600]).unwrap();
        assert_eq!(f["distortion"]["phase"], 0.0);
        assert_eq!(r.tick(13, [800, 600]), None);
        let f = r.tick(500, [800, 600]).unwrap();
        assert_eq!(f["distortion"]["phase"], 38.0 / 76.0);
        Ok(())
    }
}
