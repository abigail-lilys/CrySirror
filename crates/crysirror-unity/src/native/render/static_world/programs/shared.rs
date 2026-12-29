// SPDX-License-Identifier: MPL-2.0
//! Compute and graphics buffers bound to a program's constant and structured
//! buffers. Each bound range is sent once per frame however many draws read it.
use super::*;
use crate::native::gfx::BufferRange;
use sp::SharedData;
use std::collections::BTreeMap;

/// The words of a range and the block that holds them.
#[derive(Clone)]
struct Block {
    id: u32,
    words: Arc<Vec<u32>>,
}

#[derive(Default)]
pub(super) struct Blocks {
    next: u32,
    /// Blocks the host has.
    sent: BTreeMap<BufferRange, Block>,
    /// Ranges read in this frame.
    frame: BTreeMap<BufferRange, Option<Block>>,
}

/// One block command of a frame: new words, or none to remove it.
pub(in crate::native::render::static_world) type Change = (u32, Option<Arc<Vec<u32>>>);

impl Blocks {
    pub(super) fn begin_frame(&mut self) {
        self.frame.clear();
    }

    fn block(&mut self, e: &Engine, vm: &mut crysirror_dotnet::clr::Runtime, range: BufferRange) -> Result<Option<u32>> {
        if let Some(block) = self.frame.get(&range) {
            return Ok(block.as_ref().map(|b| b.id));
        }
        let words = crate::native::bind::compute::words(e, vm, range)?
            .filter(|w| !w.is_empty());
        if let Some(w) = &words {
            ensure!(w.len() <= sp::MAX_BLOCK_WORDS, "shader buffer of {} bytes", w.len() * 4);
        }
        let block = words.map(|words| match self.sent.get(&range) {
            Some(old) if old.words.len() == words.len() => {
                let words = if *old.words == words { old.words.clone() } else { Arc::new(words) };
                Block { id: old.id, words }
            }
            _ => {
                self.next += 1;
                Block { id: self.next, words: Arc::new(words) }
            }
        });
        let id = block.as_ref().map(|b| b.id);
        self.frame.insert(range, block);
        Ok(id)
    }

    /// Commands that bring the host's blocks to this frame's, and the blocks
    /// to record once they are accepted. `used` names the blocks draws read.
    fn changes(&self, used: &BTreeSet<u32>) -> (Vec<Change>, Vec<Change>, BTreeMap<BufferRange, Block>) {
        let mut set = Vec::new();
        let mut next = BTreeMap::new();
        for (range, block) in self.frame.iter().filter_map(|(r, b)| Some((*r, b.as_ref()?))).filter(|(_, b)| used.contains(&b.id)) {
            if !self.sent.get(&range).is_some_and(|old| old.id == block.id && Arc::ptr_eq(&old.words, &block.words)) {
                set.push((block.id, Some(block.words.clone())));
            }
            next.insert(range, block.clone());
        }
        let kept: BTreeSet<u32> = next.values().map(|b| b.id).collect();
        let removed = self.sent.values().filter(|b| !kept.contains(&b.id)).map(|b| (b.id, None)).collect();
        (set, removed, next)
    }
}

impl Programs {
    /// The shared data `draws` read: commands to send before and after them.
    pub(in crate::native::render::static_world) fn block_changes<'a>(&self, draws: impl Iterator<Item = &'a ProgramSpec>) -> (Vec<Change>, Vec<Change>) {
        let used = draws.flat_map(|d| d.shared.iter().map(|s| s.block)).collect();
        let (set, removed, _) = self.blocks.changes(&used);
        (set, removed)
    }

    /// Record the blocks of an accepted frame.
    pub(in crate::native::render::static_world) fn blocks_sent<'a>(&mut self, draws: impl Iterator<Item = &'a ProgramSpec>) {
        let used = draws.flat_map(|d| d.shared.iter().map(|s| s.block)).collect();
        self.blocks.sent = self.blocks.changes(&used).2;
    }
}

/// The bindings of `t` that read bound buffers: the property block's over
/// the material's over the global ones.
pub(super) fn bindings(blocks: &mut Blocks, e: &Engine, vm: &mut crysirror_dotnet::clr::Runtime, t: &Translated, material: i32, block: Option<&MaterialData>) -> Result<Vec<SharedData>> {
    let mut found = Vec::new();
    {
        let gfx = e.gfx()?;
        for (group, sub, tr) in [(0u32, &t.vs, &t.vertex), (1, &t.ps, &t.fragment)] {
            for b in &tr.bindings {
                let (binding, range) = match b {
                    Binding::Uniform { slot, binding, .. } => {
                        let Some(name) = sub.buffers.iter().find(|c| c.slot == *slot).map(|c| &c.name) else { continue };
                        (*binding, block.and_then(|b| b.constant_buffers.get(name))
                            .or_else(|| gfx.material_constants.get(&(material, name.clone())))
                            .or_else(|| gfx.global_constants.get(name)).copied())
                    }
                    Binding::Storage { slot, binding, .. } => {
                        let Some(name) = sub.resources.iter().find(|r| r.1 == *slot).map(|r| &r.0) else { continue };
                        (*binding, block.and_then(|b| b.compute_buffers.iter().find(|(id, _)| gfx.property_name(**id) == *name).map(|(_, p)| *p))
                            .or_else(|| gfx.material_buffers.get(&(material, name.clone())).copied())
                            .or_else(|| gfx.global_buffers.get(name).copied())
                            .map(BufferRange::whole))
                    }
                    _ => continue,
                };
                if let Some(range) = range.filter(|r| r.buffer != 0) {
                    found.push((group, binding, range));
                }
            }
        }
    }
    let mut out = Vec::with_capacity(found.len());
    for (group, binding, range) in found {
        if let Some(block) = blocks.block(e, vm, range)? {
            out.push(SharedData { group, binding, block });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_sent_once_and_removed_when_no_draw_reads_them() {
        let range = |buffer| BufferRange { buffer, offset: 0, size: 8 };
        let mut b = Blocks::default();
        let words = Arc::new(vec![1, 2]);
        b.frame.insert(range(16), Some(Block { id: 1, words: words.clone() }));
        b.frame.insert(range(32), Some(Block { id: 2, words: Arc::new(vec![3]) }));
        let (set, removed, next) = b.changes(&BTreeSet::from([1]));
        assert_eq!((set, removed), (vec![(1, Some(words.clone()))], vec![]));
        b.sent = next;
        assert!(b.changes(&BTreeSet::from([1])).0.is_empty());
        b.frame.insert(range(16), Some(Block { id: 1, words: Arc::new(vec![1, 9]) }));
        assert_eq!(b.changes(&BTreeSet::from([1])).0, [(1, Some(Arc::new(vec![1, 9])))]);
        assert_eq!(b.changes(&BTreeSet::new()).1, [(1, None)]);
    }
}
