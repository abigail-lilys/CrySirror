// SPDX-License-Identifier: MPL-2.0
//! Layer grid and its publication as CrySirror scene layers.
//!
//! The engine keeps 24-bit layers in a `NO` (1..256) by `NO2` (1..384) grid,
//! composed bottom-up in (NO, NO2) order over black. A layer is skipped when
//! hidden, at zero opacity, or when it names a transition rule but its
//! progress `T` is 0. Blend math of the original 24-bit blitters:
//!
//! * `A` (0..256): `dst += (src - dst) * A / 256`.
//! * `MODE` 1 multiplies (`dst * src / 255`), `MODE` 2 screens.
//! * A mask layer `MNO/MNO2` (same size) gives `src * (256-m)/256 +
//!   dst * (m+1)/256` per channel, i.e. black is opaque: alpha `255 - m`.
//! * A rule layer `TNO/TNO2` gives coverage `c = (1 + TA/2)·T + TA/2 · r −
//!   128·TA` (over 255 opaque, at most 1 transparent), a linear mask.
//!
//! All of this maps onto shared [`LayerMask`] scale/offset coverage, blend
//! modes and opacity; no screen is composed by the adapter.
//!
//! [`LayerMask`]: crysirror_core::service
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) const BASE_LAYER: u32 = 0x0790_0000;
pub(super) const GRID_LAYER: u32 = 0x0791_0000;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Glyph {
    pub ch: char,
    pub x: i32,
    pub y: i32,
    pub size: u8,
    pub color: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Picture {
    /// A decoded bitmap asset (key in the client's asset mount).
    Image(String),
    /// A bitmap published by a CG effect job (client image resource path).
    Generated(String),
    /// `FILE=""` or a fresh text layer: a black canvas.
    Black,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Layer {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub mask: (i32, i32),
    pub alpha: i32,
    pub t: i32,
    pub rule: (i32, i32),
    pub ta: i32,
    pub mode: u8,
    /// 2 marks a text layer, drawn through the engine text coverage.
    pub kind: u8,
    pub visible: bool,
    pub picture: Picture,
    // Text layer state.
    pub direction: u8,
    pub shadow: u8,
    pub color: u32,
    pub cell: (u8, u8),
    pub pen: (i32, i32),
    pub auto_return: bool,
    pub auto_page: bool,
    pub auto_click: bool,
    pub glyphs: Vec<Glyph>,
    /// A clip rectangle in layer coordinates (the backlog's mask rows).
    pub clip: Option<[i32; 4]>,
}
impl Layer {
    /// `sub_46952C`/COPY defaults of a fresh slot.
    pub fn new(picture: Picture, size: [i32; 2]) -> Self {
        Self {
            x: 0,
            y: 0,
            w: size[0],
            h: size[1],
            mask: (0, 0),
            alpha: 256,
            t: 256,
            rule: (0, 0),
            ta: 0,
            mode: 0,
            kind: 0,
            visible: true,
            picture,
            direction: 0,
            shadow: 0,
            color: 0xFF_FFFF,
            cell: (20, 20),
            pen: (0, 2),
            auto_return: false,
            auto_page: false,
            auto_click: false,
            glyphs: vec![],
            clip: None,
        }
    }
}

#[derive(Default)]
pub(super) struct Grid {
    pub layers: BTreeMap<(u16, u16), Layer>,
    published: BTreeMap<u32, Value>,
}

pub(super) fn slot(no: i64, no2: i64) -> Result<(u16, u16)> {
    ensure!((1..=256).contains(&no) && (1..=384).contains(&no2), "YSTB 119 layer {no},{no2} out of range");
    Ok((no as u16, no2 as u16))
}

impl Grid {
    pub fn get(&self, s: (u16, u16)) -> Result<&Layer> {
        self.layers.get(&s).with_context(|| format!("YSTB 119 layer {},{} does not exist", s.0, s.1))
    }
    pub fn get_mut(&mut self, s: (u16, u16)) -> Result<&mut Layer> {
        self.layers.get_mut(&s).with_context(|| format!("YSTB 119 layer {},{} does not exist", s.0, s.1))
    }
    pub fn insert(&mut self, s: (u16, u16), l: Layer) -> Result<()> {
        ensure!(self.layers.len() < 4096 || self.layers.contains_key(&s), "YSTB 119 layer budget");
        self.layers.insert(s, l);
        Ok(())
    }
    /// The scene layers for the current grid, diffed against the last
    /// submission. Mask and rule sources must match the owner's size.
    pub fn ops(&mut self, canvas: [u32; 2], font: &str, bold: bool) -> Result<Vec<Value>> {
        let mut want = BTreeMap::new();
        want.insert(
            BASE_LAYER,
            json!({"id":BASE_LAYER,"rect":[0,0,canvas[0],canvas[1]],"order":[0,0],
                   "paint":{"kind":"solid","color":[0,0,0,255]}}),
        );
        let asset_of = |l: &Layer| match &l.picture {
            Picture::Image(a) | Picture::Generated(a) => Some(a.clone()),
            Picture::Black => None,
        };
        for (&(no, no2), l) in &self.layers {
            if !l.visible || l.alpha <= 0 || (l.rule.0 > 0 && l.t <= 0) {
                continue;
            }
            let id = GRID_LAYER + u32::from(no) * 512 + u32::from(no2);
            let paint = if l.kind == 2 {
                let glyphs: Vec<Value> = l
                    .glyphs
                    .iter()
                    .map(|g| {
                        let size = f32::from(g.size.saturating_sub(1));
                        json!({"character":g.ch,"baseline":[g.x as f32, g.y as f32 + size * 0.86],
                               "size":size,"color":rgb(g.color)})
                    })
                    .collect();
                if glyphs.is_empty() {
                    continue;
                }
                let mut run = json!({"kind":"glyph_run","font":font,"bold":bold,"size":20.0,"glyphs":glyphs});
                if l.shadow != 0 {
                    // The engine darkens its text coverage one pixel around
                    // each glyph over the layer's black bitmap.
                    run["outline"] = json!({"radius":1,"color":[0,0,0,255],"kernel":"square"});
                }
                run
            } else if let Some(a) = asset_of(l) {
                json!({"kind":"image","asset":a})
            } else {
                json!({"kind":"solid","color":[0,0,0,255]})
            };
            let mut layer = json!({
                "id":id,"rect":[l.x,l.y,l.w,l.h],"order":[i32::from(no),i32::from(no2)],
                "paint":paint,"opacity":(l.alpha.min(256) * 255 / 256),
                "blend":match l.mode { 1 => "multiply", 2 => "screen", _ => "normal" },
            });
            if let Some(c) = l.clip {
                layer["clip"] = json!(c);
            }
            if l.kind != 2 {
                if l.mask.0 > 0 {
                    ensure!(l.rule.0 <= 0, "YSTB 119 layer {no},{no2} combines a mask and a rule");
                    let m = self.get(slot(l.mask.0.into(), l.mask.1.into())?)?;
                    ensure!((m.w, m.h) == (l.w, l.h), "YSTB 119 mask size differs from layer {no},{no2}");
                    let asset = asset_of(m).context("YSTB 119 mask layer has no bitmap")?;
                    // Same-size masks address source texels, which also keeps the
                    // layer opacity in the shared mask path.
                    layer["filter"] = json!({"mask":{"asset":asset,"channel":"red","scale":-1.0,
                        "offset":255.0,"source_space":true}});
                } else if l.rule.0 > 0 && l.t < 256 {
                    let r = self.get(slot(l.rule.0.into(), l.rule.1.into())?)?;
                    ensure!((r.w, r.h) == (l.w, l.h), "YSTB 119 rule size differs from layer {no},{no2}");
                    let asset = asset_of(r).context("YSTB 119 rule layer has no bitmap")?;
                    let half = l.ta >> 1;
                    let offset = l.t * half + l.t - (l.ta << 7);
                    layer["filter"] = json!({"mask":{"asset":asset,"channel":"red",
                        "scale":f64::from(l.ta) / 2.0,"offset":f64::from(offset),"source_space":true}});
                }
            }
            want.insert(id, layer);
        }
        let mut ops = Vec::new();
        for id in self.published.keys() {
            if !want.contains_key(id) {
                ops.push(json!({"op":"remove","id":id}));
            }
        }
        for (id, layer) in &want {
            if self.published.get(id) != Some(layer) {
                ops.push(json!({"op":"put","layer":layer}));
            }
        }
        self.published = want;
        Ok(ops)
    }
}

fn rgb(c: u32) -> [u8; 4] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]
}

