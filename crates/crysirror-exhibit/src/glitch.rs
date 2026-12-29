// SPDX-License-Identifier: MPL-2.0
//! Late cmdGlitch (0x111, late 0x17ddf0) and cmdLeaveGlitch (0x112,
//! 0x181fd0) over TmAsyncGlitch (prepare 0x89980, exec 0x82010, drawing
//! sub_102668A0).
//!
//! Record (sub_10077960): channel 0..3, hex flags, destination, source,
//! mask, seed, frame interval, duration, region x/y/w/h, threshold, largest
//! block w/h, smallest block w/h, red/green/blue amplitudes and (format 2)
//! an animation sequence name. Layer operands carry 0x1000000 above the
//! layer id (-1 is the scene surface); other values are CG ids.
//!
//! Flags: the low byte selects the drawing (0 grid, 3 scatter; 1/2 are not
//! admitted), bits 12–13 the offset spread and 14–15 the sign (see the
//! shared `channel_shift_blocks` effect), 0x1000000 restores the source at
//! the end (drawLast) and 0x2000000 runs until cmdLeaveGlitch. Otherwise
//! cmdGlitch waits until the duration has passed. A source equal to the
//! destination is snapshotted first. Each frame (at least `interval` ms
//! apart) redraws the destination from its last output; the grid rewrites
//! the whole region, the scatter adds blocks. While skipping the glitch
//! ends at once. With the scene as destination and a CG source, cmdGlitch
//! then draws that CG as the background (sub_100C0710).
//!
//! The native random generator is not reproduced: frames use the shared
//! effect's seeded stream.
use anyhow::{Context, Result, bail, ensure};
use crysirror_image::channel_shift::{ChannelShiftBlocks, ChannelShiftLayout};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Endpoint {
    Layer(u8),
    Scene,
    Cg(i32),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Glitch {
    pub channel: u8,
    pub destination: Endpoint,
    pub source: Endpoint,
    pub interval: u64,
    pub duration: u64,
    pub continuous: bool,
    pub restore: bool,
    /// Region (empty: the whole destination) and the per-frame effect.
    pub region: Option<[i32; 4]>,
    pub spec: ChannelShiftBlocks,
}

fn endpoint(word: i64, slot: &impl Fn(i32) -> Result<u8>) -> Result<Endpoint> {
    let word = word as i32;
    Ok(match word {
        -1 => Endpoint::Scene,
        w if w as u32 >> 24 == 1 => {
            let lid = w & 0xff_ffff;
            Endpoint::Layer(slot(lid)?)
        }
        w if (0..=99_999).contains(&w) => Endpoint::Cg(w),
        w => bail!("unsupported ExHibit glitch operand {w:#x}"),
    })
}

impl Glitch {
    pub fn parse(raw: &[u8], slot: impl Fn(i32) -> Result<u8>) -> Result<Self> {
        let f: Vec<&[u8]> = raw.split(|b| *b == b',').map(<[u8]>::trim_ascii).collect();
        ensure!(matches!(f.len(), 20 | 21), "unsupported ExHibit glitch record");
        // sub_102067B0 reads unsigned words (hex with 0x); 0 is -16, none.
        let u = |i: usize| -> Result<i64> {
            let s = std::str::from_utf8(f[i])?;
            Ok(if let Some(h) = s.strip_prefix("0x") { i64::from_str_radix(h, 16)? } else { s.parse::<i64>()? })
        };
        let n = |i: usize| crate::native_numbers::integer2011(f[i]);
        let channel = n(0);
        ensure!((0..=3).contains(&channel), "unsupported ExHibit glitch channel");
        let flags = u(1)? as u32;
        let layout = match flags & 0xff {
            0 => ChannelShiftLayout::Grid,
            3 => ChannelShiftLayout::Scatter,
            m => bail!("unsupported ExHibit glitch drawing {m}"),
        };
        ensure!(flags & !0x0300_f0ff == 0, "unsupported ExHibit glitch flags {flags:#x}");
        let word = |i: usize| -> Result<i64> { let v = u(i)?; Ok(if v == 0 { -16 } else if v > 0x7fff_ffff { v - 0x1_0000_0000 } else { v }) };
        let destination = endpoint(word(2)?, &slot)?;
        ensure!(!matches!(destination, Endpoint::Cg(_)), "unsupported ExHibit glitch destination");
        let source = endpoint(word(3)?, &slot)?;
        ensure!(word(4)? == -16, "unsupported ExHibit glitch mask");
        if let Some(name) = f.get(20) {
            ensure!(*name == b"*" || name.is_empty(), "unsupported ExHibit glitch animation sequence");
        }
        let (interval, duration) = (n(6), n(7));
        ensure!((0..=600_000).contains(&interval) && (0..=600_000).contains(&duration), "unsupported ExHibit glitch times");
        let region = (n(10) > 0 && n(11) > 0).then(|| [n(8), n(9), n(10), n(11)]);
        // sub_1020E180/E040/E010: a non-positive largest size is the whole
        // destination (resolved at run time as 0); the smallest is clamped.
        let (wmax, hmax) = (n(13).max(0) as u32, n(14).max(0) as u32);
        let (wmin, hmin) = (n(15), n(16));
        let amp = [n(17), if n(18) < 0 { n(17) } else { n(18) }, if n(19) < 0 { n(17) } else { n(19) }];
        let threshold = n(12).clamp(0, if layout == ChannelShiftLayout::Grid { 1023 } else { 100_000 }) as u32;
        Ok(Self {
            channel: channel as u8,
            destination,
            source,
            interval: interval as u64,
            duration: duration as u64,
            continuous: flags & 0x0200_0000 != 0,
            restore: flags & 0x0100_0000 != 0,
            region,
            spec: ChannelShiftBlocks {
                layout,
                region: [0, 0, 1, 1],
                // Placeholders resolved against the destination size.
                block: [[wmin.max(1) as u32, hmin.max(1) as u32], [wmax, hmax]],
                threshold,
                amplitude: amp,
                spread: (flags >> 12 & 3) as u8,
                sign: (flags >> 14 & 3) as u8,
                seed: n(5) as u32 as u64,
            },
        })
    }

    /// The effect for frame `frame` over a destination of `size`.
    pub fn frame_spec(&self, size: [u32; 2], frame: u64) -> Result<ChannelShiftBlocks> {
        let mut spec = self.spec.clone();
        let region = self.region.unwrap_or([0, 0, size[0] as i32, size[1] as i32]);
        spec.region = region;
        let [[wmin, hmin], [wmax, hmax]] = spec.block;
        let wmax = if wmax == 0 { size[0].max(1) } else { wmax };
        let hmax = if hmax == 0 { size[1].max(1) } else { hmax };
        spec.block = [[wmin.min(wmax), hmin.min(hmax)], [wmin.max(wmax), hmin.max(hmax)]];
        spec.seed = (spec.seed.wrapping_add(1)).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ frame.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        spec.validate().context("ExHibit glitch frame")?;
        Ok(spec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_resolve_operands_flags_and_sizes() -> Result<()> {
        let g = Glitch::parse(b"1,33554435,16777866,16777866,4294967280,0,60,2000,0,0,0,0,40,800,600,400,32,32,0,32,*", |l| {
            ensure!(l == 650, "lid");
            Ok(9)
        })?;
        assert_eq!((g.channel, g.destination, g.source, g.continuous, g.restore), (1, Endpoint::Layer(9), Endpoint::Layer(9), true, false));
        assert_eq!((g.spec.layout, g.spec.threshold, g.spec.amplitude), (ChannelShiftLayout::Scatter, 40, [32, 0, 32]));
        let f = g.frame_spec([1920, 1080], 3)?;
        assert_eq!(f.block, [[400, 32], [800, 600]]);
        let g = Glitch::parse(b"0,0,16777866,16777867,0,0,50,300,0,0,0,0,250,64,2,0,0,8,0,8", |l| Ok(l as u8 - 200))?;
        assert_eq!((g.destination, g.source, g.spec.layout), (Endpoint::Layer(194), Endpoint::Layer(195), ChannelShiftLayout::Grid));
        assert_eq!(g.frame_spec([100, 100], 0)?.block, [[1, 1], [64, 2]]);
        let g = Glitch::parse(b"0,16777219,4294967295,373,4294967280,0,0,1000,0,0,0,0,200,128,800,32,200,32,0,32,*", |_| bail!("no"))?;
        assert_eq!((g.destination, g.source, g.restore), (Endpoint::Scene, Endpoint::Cg(373), true));
        assert!(Glitch::parse(b"0,1,16777866,16777866,0,0,0,1,0,0,0,0,1,1,1,1,1,1,1,1", |_| Ok(1)).is_err());
        Ok(())
    }
}

/// A running glitch channel.
pub(super) struct Run {
    pub glitch: Glitch,
    pub source: crysirror_core::image_processing::ImageInput,
    pub base: crysirror_core::image_processing::ImageInput,
    pub size: [u32; 2],
    pub origin: [i32; 2],
    pub level: u8,
    pub started: u64,
    pub last: Option<u64>,
    pub frame: u64,
    pub job: Option<crysirror_core::image_processing::ImageJob>,
    /// Ending: the job (if any) restores the source.
    pub ending: bool,
}
