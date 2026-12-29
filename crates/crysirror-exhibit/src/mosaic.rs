// SPDX-License-Identifier: MPL-2.0
//! Late cmdMosic (0x110, late 0x183e20) over TmAsyncMosic.
//!
//! Record: id, flags, layer, source 1, source 2, phase-in time, phase-out
//! time, then the cell widths and the cell heights. Each list is
//! "in.in…:out.out…" (sub_10090BB0); an empty out half mirrors the in half
//! while source 2 exists, and the height list defaults to the widths
//! (sub_10090B10). Flag 0x100 appends a final 1×1 step. Steps before the
//! in count sample source 1 and later ones source 2; each step lasts its
//! phase time divided by the phase's step count, at least 10 ms
//! (sub_10091EB0), and the first one is drawn at once (exec 0x82a80).
//!
//! Flags: the low nibble is source 1's kind (0 CG id, 1 layer, 2 colour),
//! bits 4..7 source 2's, bits 16..19 the sample position inside a cell.
//! Admitted forms: a layer mosaicking itself (both sources that layer)
//! and the scene (layer -1) going from the current background to a CG,
//! which cmdMosic also draws as the background at once (sub_100C0710).
//! The command does not wait.
//!
//! Cells are applied as the shared quantized-UV layer distortion anchored
//! at the layer's top-left and sampled at the cell origin; the native
//! bottom-up surface anchors cells at the bottom row and samples by the
//! position mode.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

/// Engine id of the scene mosaic overlay (above the background, order 0/1).
pub(super) const OVERLAY: u32 = 0x4558_4d00;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Target {
    /// A layer slot.
    Layer(u8),
    /// The scene surface (layer -1): the background.
    Scene,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Source {
    /// The target's own content when the effect starts.
    Target,
    Cg(i32),
    /// 0xRRGGBB.
    Color(u32),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Mosaic {
    pub id: i32,
    pub target: Target,
    pub sources: [Source; 2],
    /// (width, height) in pixels per step.
    pub cells: Vec<[i32; 2]>,
    /// Steps drawn from source 1.
    pub first: usize,
    pub step_ms: [u64; 2],
}

fn list(raw: &[u8]) -> Result<(Vec<i32>, Vec<i32>)> {
    let text = std::str::from_utf8(raw).context("ExHibit mosaic list")?;
    let (a, b) = text.split_once(':').unwrap_or((text, ""));
    let parse = |s: &str| -> Result<Vec<i32>> {
        s.split('.').map(str::trim).filter(|v| !v.is_empty())
            .map(|v| v.parse::<i32>().with_context(|| format!("invalid ExHibit mosaic cell {v:?}")))
            .collect()
    };
    Ok((parse(a)?, parse(b)?))
}

impl Mosaic {
    /// `slot` resolves a late layer id to its native slot.
    pub fn parse(raw: &[u8], slot: impl Fn(i32) -> Result<u8>) -> Result<Self> {
        let f: Vec<&[u8]> = raw.splitn(9, |b| *b == b',').map(<[u8]>::trim_ascii).collect();
        ensure!(f.len() == 9, "unsupported ExHibit mosaic record");
        let n = |i: usize| crate::branch::number(f[i]);
        let id = n(0)?;
        let flags = n(1)? as u32;
        let (layer, words) = (n(2)?, [n(3)?, n(4)?]);
        let times = [n(5)?, n(6)?];
        ensure!(flags & !0xf_01ff == 0 && (flags >> 16) <= 9 && flags & 0xf <= 2 && flags >> 4 & 0xf <= 2,
            "unsupported ExHibit mosaic flags {flags:#x}");
        ensure!(times.iter().all(|t| (-1..=600_000).contains(t)) && (times[0] >= 0 || times[1] >= 0),
            "unsupported ExHibit mosaic times");
        ensure!(layer >= -1 && words[0] != -2, "unsupported ExHibit mosaic layer or first source");
        let target = if layer == -1 { Target::Scene } else { Target::Layer(slot(layer)?) };
        // The source kinds (sub_10075E00): a layer source must be the
        // target itself (-1 is the scene surface).
        let source = |kind: u32, word: i32| -> Result<Option<Source>> {
            Ok(match (kind, word) {
                (_, -2) => None,
                (0, id) if (0..=99_999).contains(&id) => Some(Source::Cg(id)),
                (1, l) if l == layer => Some(Source::Target),
                (2, rgb) if (0..=0xff_ffff).contains(&rgb) => Some(Source::Color(rgb as u32)),
                _ => bail!("unsupported ExHibit mosaic source {kind}/{word}"),
            })
        };
        let first = source(flags & 0xf, words[0])?.context("missing ExHibit mosaic source")?;
        let second = source(flags >> 4 & 0xf, words[1])?;
        // A negative time takes the other phase's (sub_10077BA0).
        let times = [if times[0] < 0 { times[1] } else { times[0] }, if times[1] < 0 { times[0] } else { times[1] }];
        let halves = |raw: &[u8]| -> Result<(Vec<i32>, Vec<i32>)> {
            let (a, mut b) = list(raw)?;
            if second.is_none() {
                b.clear();
            } else if b.is_empty() {
                b = a.iter().rev().copied().collect();
            }
            Ok((a, b))
        };
        let (wa, wb) = halves(f[7])?;
        let heights = if f[8].is_empty() { (wa.clone(), wb.clone()) } else { halves(f[8])? };
        ensure!(heights.0.len() == wa.len() && heights.1.len() == wb.len() && wa.len() + wb.len() < 64,
            "unsupported ExHibit mosaic list shape");
        let mut cells: Vec<[i32; 2]> = wa.iter().chain(&wb).zip(heights.0.iter().chain(&heights.1)).map(|(w, h)| [*w, *h]).collect();
        let mut counts = [wa.len(), wb.len()];
        if flags & 0x100 != 0 {
            cells.push([1, 1]);
            counts[usize::from(second.is_some())] += 1;
        }
        ensure!(counts[0] > 0 && cells.iter().all(|[w, h]| (1..=4096).contains(w) && (1..=4096).contains(h)),
            "unsupported ExHibit mosaic cells");
        let per = |t: i32, n: usize| if n == 0 { 10 } else { (t as u64 / n as u64).max(10) };
        Ok(Self {
            id,
            target,
            sources: [first, second.unwrap_or(first)],
            first: counts[0],
            step_ms: [per(times[0], counts[0]), per(times[1], counts[1])],
            cells,
        })
    }

    /// The CG cmdMosic draws as the background for a scene target: the
    /// second source, or the first when there is no second.
    pub fn scene_cg(&self) -> Option<i32> {
        if self.target != Target::Scene {
            return None;
        }
        let last = if self.first < self.cells.len() { self.sources[1] } else { self.sources[0] };
        match last {
            Source::Cg(id) => Some(id),
            _ => None,
        }
    }
}

/// A running mosaic.
pub(super) struct Running {
    pub mosaic: Mosaic,
    step: usize,
    last: u64,
    /// The scene's background asset when the effect started.
    pub before: Option<String>,
    /// The overlay layer is on the host (only then is it removed).
    overlay_live: bool,
}

impl Running {
    pub fn new(mosaic: Mosaic, before: Option<String>, now: u64) -> Self {
        Self { mosaic, step: 0, last: now, before, overlay_live: false }
    }

    /// Remove the overlay if one was put.
    fn take_overlay(&mut self) -> Vec<Value> {
        if std::mem::take(&mut self.overlay_live) {
            vec![json!({"op":"remove","id":self.overlay()})]
        } else {
            Vec::new()
        }
    }

    fn overlay(&self) -> u32 {
        match self.mosaic.target {
            Target::Scene => OVERLAY,
            Target::Layer(slot) => OVERLAY + 1 + u32::from(slot),
        }
    }

    /// Layer ops for the steps due now; None once the mosaic has ended.
    /// `size` is the target's pixel size; skipping draws the last step.
    pub fn tick(&mut self, now: u64, size: [u32; 2], skipping: bool, first_frame: bool) -> Option<Vec<Value>> {
        let total = self.mosaic.cells.len();
        if self.step >= total {
            return None;
        }
        if skipping {
            self.step = total - 1;
        } else if !first_frame {
            let ms = self.mosaic.step_ms[usize::from(self.step >= self.mosaic.first)];
            if now.saturating_sub(self.last) < ms {
                return Some(Vec::new());
            }
        }
        self.last = now;
        let step = self.step;
        self.step += 1;
        let ended = self.step >= total;
        let [w, h] = self.mosaic.cells[step];
        let filter = (w > 1 || h > 1).then(|| json!({"distortion":{"kind":"quantized",
            "steps":[(size[0] as f32 / w as f32).max(1.), (size[1] as f32 / h as f32).max(1.)],"phase":[0.0, 0.0]}}));
        let source = self.mosaic.sources[usize::from(step >= self.mosaic.first)];
        let overlay = self.overlay();
        let paint = match (source, self.mosaic.target) {
            (Source::Target, Target::Layer(slot)) => {
                let mut ops = self.take_overlay();
                ops.push(json!({"op":"set_filter","id":256 + u32::from(slot),"filter":filter}));
                return Some(ops);
            }
            (Source::Target, Target::Scene) => self.before.clone().map(|a| json!({"kind":"image","asset":a})),
            (Source::Cg(id), _) => Some(json!({"kind":"image","asset":cg_asset(id)})),
            (Source::Color(rgb), _) => Some(json!({"kind":"solid","color":[rgb >> 16 & 255, rgb >> 8 & 255, rgb & 255, 255]})),
        };
        // The scene's final clean frame equals the drawn background.
        let drawn = ended && filter.is_none() && self.mosaic.target == Target::Scene
            && (source == Source::Target || self.mosaic.scene_cg().is_some());
        let Some(paint) = paint.filter(|_| !drawn) else {
            return Some(self.take_overlay());
        };
        self.overlay_live = true;
        let layer = match self.mosaic.target {
            Target::Scene => json!({"id":overlay,"order":[0,1],"rect":[0,0,size[0],size[1]],"paint":paint,"filter":filter}),
            Target::Layer(slot) => json!({"id":overlay,"parent":256 + u32::from(slot),"order":[2,slot],
                "rect":[0,0,size[0],size[1]],"paint":paint,"filter":filter}),
        };
        Some(vec![json!({"op":"put","layer":layer})])
    }
}

pub(super) fn cg_asset(id: i32) -> String {
    format!("res/g/ev/{:02}/{:04}.gyu", id / 100, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_mirror_append_and_split_phase_times() -> Result<()> {
        let m = Mosaic::parse(b"0,262417,650,650,650,0,0,2.8.16.32:,1.1.1.1:", |_| Ok(5))?;
        assert_eq!((m.target, m.sources), (Target::Layer(5), [Source::Target; 2]));
        assert_eq!(m.cells.iter().map(|c| c[0]).collect::<Vec<_>>(), [2, 8, 16, 32, 32, 16, 8, 2, 1]);
        assert!(m.cells.iter().all(|c| c[1] == 1));
        assert_eq!((m.first, m.step_ms), (4, [10, 10]));
        let m = Mosaic::parse(b"0,257,-1,-1,9570,600,600,2.4.8.16.32.64.128.256:,", |_| bail!("no layer"))?;
        assert_eq!((m.target, m.scene_cg()), (Target::Scene, Some(9570)));
        assert_eq!((m.cells.len(), m.first, m.step_ms), (17, 8, [75, 66]));
        assert_eq!(m.cells[16], [1, 1]);
        let mut run = Running::new(m, Some("old".into()), 0);
        let ops = run.tick(0, [1920, 1080], false, true).unwrap();
        assert_eq!(ops[0]["layer"]["paint"]["asset"], "old");
        assert!(run.tick(10, [1920, 1080], false, false).unwrap().is_empty());
        let ops = run.tick(1000, [1920, 1080], true, false).unwrap();
        assert_eq!(ops[0]["op"], "remove");
        assert!(run.tick(2000, [1920, 1080], false, false).is_none());
        // Without a second source the 1x1 step joins the first phase.
        let m = Mosaic::parse(b"0,256,-1,1700,-2,800,-1,256.128.64.32.16.8.4.2:,", |_| bail!("no layer"))?;
        assert_eq!((m.cells.len(), m.first, m.step_ms[0], m.scene_cg()), (9, 9, 88, Some(1700)));
        let m = Mosaic::parse(b"0,33,650,650,0,600,100,2.4:,", |_| Ok(5))?;
        assert_eq!(m.sources, [Source::Target, Source::Color(0)]);
        assert!(Mosaic::parse(b"0,1,650,651,650,0,0,2:,", |_| Ok(5)).is_err());
        Ok(())
    }
}
