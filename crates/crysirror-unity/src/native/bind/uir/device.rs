// SPDX-License-Identifier: MPL-2.0
//! The early renderer sends write batches and recycles their storage by
//! CPU fence. No pointer into a NativeSlice may survive UpdateBufferRanges.
use super::{Engine, R, Runtime, Uir, Value, host, read_records, uir};
use std::{collections::VecDeque, sync::Arc};

struct Upload {
    after: u32,
    buffer: isize,
    offset: usize,
    bytes: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Queue {
    pending: VecDeque<Upload>,
    bytes: usize,
    issued: u32,
    retired: u32,
}

// Unity stores fences in uints and initializes the history to zero. Keep
// comparisons valid across wrap, skipping the not-yet-issued sentinel.
fn newer(a: u32, b: u32) -> bool {
    a.wrapping_sub(b) as i32 > 0
}

impl Queue {
    pub(super) fn insert(&mut self) -> u32 {
        self.issued = self.issued.wrapping_add(1).max(1);
        if self.pending.is_empty() {
            self.retired = self.issued;
        }
        self.issued
    }

    pub(super) fn passed(&self, fence: u32) -> bool {
        fence == 0 || (self.retired != 0 && !newer(fence, self.retired))
    }
}

impl Uir {
    fn apply_next(&mut self) -> R<()> {
        let upload = self.queue.pending.pop_front().expect("queued UIR write");
        self.queue.bytes -= upload.bytes.len();
        let buffer = self
            .buffers
            .get_mut(&upload.buffer)
            .ok_or_else(|| host("released UIR upload destination"))?;
        let at = upload.offset;
        Arc::make_mut(buffer)[at..at + upload.bytes.len()].copy_from_slice(&upload.bytes);
        Ok(())
    }

    pub(super) fn wait(&mut self, fence: u32) -> R<()> {
        if self.queue.passed(fence) {
            return Ok(());
        }
        if self.queue.issued == 0 || newer(fence, self.queue.issued) {
            return Err(host("UIR wait for an unissued fence"));
        }
        while self
            .queue
            .pending
            .front()
            .is_some_and(|w| newer(fence, w.after))
        {
            self.apply_next()?;
        }
        // Consecutive fences with no intervening work retire together.
        self.queue.retired = self
            .queue
            .pending
            .front()
            .map_or(self.queue.issued, |w| w.after);
        Ok(())
    }

    pub(super) fn sync(&mut self) -> R<()> {
        while !self.queue.pending.is_empty() {
            self.apply_next()?;
        }
        self.queue.retired = self.queue.issued;
        Ok(())
    }
}

pub(super) fn update(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<()> {
    let id = a[0].as_native_int()?;
    let n = super::count(&a[2])?;
    let start = super::count(&a[3])?;
    let limit = super::count(&a[4])?;
    let capacity = uir(e)?
        .buffers
        .get(&id)
        .ok_or_else(|| host("released UIR buffer"))?
        .len();
    if start > limit || limit > capacity {
        return Err(host("invalid UIR write interval"));
    }
    let raw = read_records(e, vm, a[1].as_native_int()? as usize, n, 16)?;
    // Validate all destinations and capture all sources before accepting a
    // batch. A bad second range must not leave a partial first write.
    let mut batch = Vec::new();
    let mut total = 0usize;
    for r in raw.chunks_exact(16) {
        let offset = u32::from_le_bytes(r[..4].try_into().unwrap()) as usize;
        let size = u32::from_le_bytes(r[4..8].try_into().unwrap()) as usize;
        let src = u64::from_le_bytes(r[8..].try_into().unwrap()) as usize;
        let at = start
            .checked_add(offset)
            .ok_or_else(|| host("UIR write overflow"))?;
        if at.checked_add(size).is_none_or(|end| end > limit) {
            return Err(host("UIR update outside the write interval"));
        }
        if size == 0 {
            continue;
        }
        total = total
            .checked_add(size)
            .filter(|n| *n <= 64 << 20)
            .ok_or_else(|| host("oversized UIR update batch"))?;
        batch.push((at, super::super::player_buffer::read(e, vm, src, size)?));
    }
    let mut u = uir(e)?;
    if u.queue.bytes + total > 4 << 20 || u.queue.pending.len() + batch.len() > 1024 {
        u.sync()?;
    }
    let after = u.queue.issued;
    for (offset, bytes) in batch {
        u.queue.pending.push_back(Upload {
            after,
            buffer: id,
            offset,
            bytes,
        });
    }
    u.queue.bytes += total;
    if u.queue.bytes > 4 << 20 || u.queue.pending.len() > 1024 {
        u.sync()?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn fence_generation_wrap() {
    let mut q = Queue {
        issued: u32::MAX - 1,
        retired: u32::MAX - 1,
        ..Queue::default()
    };
    assert!(!q.passed(1));
    assert_eq!(q.insert(), u32::MAX);
    assert!(q.passed(0));
    assert_eq!(q.insert(), 1);
    assert!(q.passed(u32::MAX) && q.passed(1) && !q.passed(2));
}
