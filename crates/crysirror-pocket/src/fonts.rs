// SPDX-License-Identifier: MPL-2.0
//! On-demand coverage atlases for a bundle that leaves a font slot empty.
//! Preserve baked and streaming atlases and yield ownership on guest uploads.
use pocket_runtime::OpArg;
use pocketjs_core::{
    Ui,
    spec::{self, font_atlas as fa, op},
};
use std::collections::BTreeMap;

/// Coverage in logical pixels, relative to the text cell's top left.
pub struct Glyph {
    pub advance: u8,
    pub origin: [i32; 2],
    pub width: u32,
    pub coverage: Vec<u8>,
}
pub type Rasterizer = Box<dyn Fn(char) -> Option<Glyph> + Send + Sync>;
const W: usize = 24;
const H: usize = 24;
const LIMIT: usize = 4096;
struct Slot {
    revision: u64,
    chars: BTreeMap<char, (u16, u8)>,
    cells: Vec<u8>,
}
impl Slot {
    fn add(&mut self, ch: char, raster: &Rasterizer) {
        if self.chars.len() >= LIMIT || self.chars.contains_key(&ch) || ch.is_control() {
            return;
        }
        let gid = self.chars.len() as u16;
        let offset = self.cells.len();
        self.cells.resize(offset + W * H, 0);
        let mut advance = 8;
        if let Some(g) = raster(ch) {
            advance = g.advance;
            if g.width > 0 {
                let w = g.width as usize;
                for (i, v) in g.coverage.iter().enumerate() {
                    let x = i as i64 % w as i64 + i64::from(g.origin[0]);
                    let y = i as i64 / w as i64 + i64::from(g.origin[1]);
                    if (0..W as i64).contains(&x) && (0..H as i64).contains(&y) {
                        self.cells[offset + y as usize * W + x as usize] = *v;
                    }
                }
            }
        } else if gid != 0 {
            self.cells.copy_within(..W * H, offset);
        }
        self.chars.insert(ch, (gid, advance));
    }
    fn encode(&self, id: u8) -> Vec<u8> {
        let mut b = Vec::with_capacity(
            fa::HEADER_SIZE + self.chars.len() * fa::CMAP_ENTRY_SIZE + self.cells.len(),
        );
        b.extend(fa::MAGIC.to_le_bytes());
        b.extend(fa::VERSION.to_le_bytes());
        b.extend((self.chars.len() as u16).to_le_bytes());
        b.extend([W as u8, H as u8, 16, 20, id, 0, 1, 0]);
        for (&ch, &(gid, adv)) in &self.chars {
            b.extend((ch as u32).to_le_bytes());
            b.extend(gid.to_le_bytes());
            b.extend([adv, 0]);
        }
        b.extend(&self.cells);
        b
    }
}
pub(super) struct Fonts {
    raster: Rasterizer,
    slots: BTreeMap<u8, Slot>,
    count: usize,
}
impl Fonts {
    pub fn new(raster: Rasterizer) -> Self {
        Self {
            raster,
            slots: BTreeMap::new(),
            count: 0,
        }
    }
    pub fn prepare(&mut self, ui: &mut Ui, operation: u16, args: &[OpArg<'_>]) {
        let Ok(code) = u8::try_from(operation) else {
            return;
        };
        let (slot, text) = match (code, args) {
            (op::MEASURE_TEXT | op::WRAP_TEXT, [OpArg::Bytes(bytes), OpArg::Integer(slot), ..]) => {
                (*slot as u8, std::str::from_utf8(bytes).unwrap_or_default())
            }
            (op::SET_TEXT | op::REPLACE_TEXT, [OpArg::Integer(id), OpArg::Bytes(bytes)]) => (
                ui.resolved_style(*id as i32)
                    .map_or(0, |s| s.font_slot as u8),
                std::str::from_utf8(bytes).unwrap_or_default(),
            ),
            (op::SET_STYLE | op::SET_PROP, [OpArg::Integer(id), ..]) => (
                ui.resolved_style(*id as i32)
                    .map_or(0, |s| s.font_slot as u8),
                ui.node_text(*id as i32).unwrap_or_default(),
            ),
            _ => return,
        };
        if slot as usize >= spec::MAX_FONT_SLOTS || text.is_empty() || self.count >= 8192 {
            return;
        }
        let rev = ui.font_atlas_revision(slot);
        if ui.font_atlas(slot).is_some() && self.slots.get(&slot).is_none_or(|s| s.revision != rev)
        {
            return;
        }
        let s = self.slots.entry(slot).or_insert_with(|| Slot {
            revision: rev,
            chars: BTreeMap::new(),
            cells: vec![],
        });
        let old = s.chars.len();
        for ch in std::iter::once('\u{fffd}').chain(text.chars()) {
            if self.count + s.chars.len() - old >= 8192 || s.chars.len() == LIMIT {
                break;
            }
            s.add(ch, &self.raster);
        }
        if s.chars.len() != old {
            self.count += s.chars.len() - old;
            if ui.load_font_atlas(&s.encode(slot)) {
                s.revision = ui.font_atlas_revision(slot);
            }
        }
    }
}
