// SPDX-License-Identifier: MPL-2.0
//! OpenDML stream indexes. Read each standard index backward from the
//! requested entry, in fixed pages. Never trust a chunk offset as a cursor
//! until its payload and the enclosing movie list have both been checked.
use super::{Chunk, Movie, u32_at};
use anyhow::{Context, Result, ensure};
use std::io::{Read, Seek, SeekFrom};

fn wide(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}

impl<R: Read + Seek> Movie<R> {
    pub(super) fn seek_odml(
        &mut self,
        index: (u64, u64),
        target: u32,
        stream: [u8; 2],
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<bool> {
        let (start, size) = index;
        ensure!((24..=4 << 20).contains(&size), "AVI index header");
        self.reader.seek(SeekFrom::Start(start))?;
        let mut h = [0; 24];
        self.reader.read_exact(&mut h)?;
        ensure!(
            h[8..10] == stream && matches!(&h[10..12], b"db" | b"dc"),
            "AVI index stream"
        );
        let mut tables = Vec::new();
        let mut frames = 0u64;
        let mut budget = 64u64 << 20;
        let target = u64::from(target);
        if matches!(h[..4], [4, 0, 0 | 1, 0]) {
            let count = u64::from(u32_at(&h, 4));
            ensure!(
                count <= 4096 && count * 16 <= size - 24,
                "AVI super index size"
            );
            let mut list = vec![0; count as usize * 16];
            self.reader.read_exact(&mut list)?;
            let end = self.reader.seek(SeekFrom::End(0))?;
            for entry in list.chunks_exact(16) {
                if cancel() {
                    return Ok(false);
                }
                let offset = wide(entry);
                let length = u64::from(u32_at(entry, 8));
                let duration = u64::from(u32_at(entry, 12));
                ensure!(
                    duration > 0 && length >= 32 && length <= budget,
                    "AVI super index entry"
                );
                let c = Chunk::read(&mut self.reader, offset, end)?;
                ensure!(
                    c.kind == [b'i', b'x', stream[0], stream[1]] && c.end - offset == length,
                    "AVI standard index extent"
                );
                let mut header = [0; 24];
                self.reader.read_exact(&mut header)?;
                ensure!(
                    header[2] == h[2]
                        && header[8..12] == h[8..12]
                        && u64::from(u32_at(&header, 4)) == duration,
                    "AVI standard index duration"
                );
                tables.push((frames, c.start, length - 8, header));
                frames += duration;
                if frames > target {
                    break;
                }
            }
        } else {
            tables.push((0, start, size, h));
        }
        for (base, at, len, header) in tables.into_iter().rev() {
            // OpenDML 1.02, AVIFIELDINDEX. The pair is still a single
            // video sample. Both field offsets use the table's qwBaseOffset.
            let stride = match header[..4] {
                [2, 0, 0, 1] => 8u64,
                [3, 0, 1, 1] => 12,
                _ => anyhow::bail!("unsupported AVI index type"),
            };
            let entries = u64::from(u32_at(&header, 4));
            ensure!(entries * stride <= len - 24, "short AVI standard index");
            let mut stop = entries.min(target - base + 1);
            let mut page = [0; 16384];
            while stop > 0 {
                if cancel() {
                    return Ok(false);
                }
                let first = stop.saturating_sub(page.len() as u64 / stride);
                let bytes = (stop - first) * stride;
                budget = budget.checked_sub(bytes).context("AVI index scan limit")?;
                self.reader
                    .seek(SeekFrom::Start(at + 24 + first * stride))?;
                self.reader.read_exact(&mut page[..bytes as usize])?;
                for (i, row) in page[..bytes as usize]
                    .chunks_exact(stride as usize)
                    .enumerate()
                    .rev()
                {
                    let flags = u32_at(row, 4);
                    if flags == 0 || flags & 0x80000000 != 0 {
                        continue;
                    }
                    let slot = base + first + i as u64;
                    if slot == 0 {
                        return Ok(false);
                    }
                    let offset = wide(&header[12..])
                        .checked_add(u64::from(u32_at(row, 0)))
                        .and_then(|p| p.checked_sub(8))
                        .context("AVI index offset")?;
                    ensure!(offset >= self.pos, "AVI index points backward");
                    let (segment, (_, end)) = std::iter::once((self.movi.0, self.movi.1))
                        .chain(self.continuations.iter().copied())
                        .enumerate()
                        .find(|(_, (a, b))| (*a..*b).contains(&offset))
                        .context("AVI index outside movi")?;
                    let actual = Chunk::read(&mut self.reader, offset, end)?;
                    ensure!(
                        actual.kind == header[8..12]
                            && actual.end - actual.start == u64::from(flags),
                        "AVI keyframe mismatch"
                    );
                    if stride == 12 {
                        let second = wide(&header[12..])
                            .checked_add(u64::from(u32_at(row, 8)))
                            .context("AVI field offset overflow")?;
                        ensure!(
                            actual.start < second && second < actual.end,
                            "AVI second field outside frame"
                        );
                    }
                    self.reset_cursor();
                    if segment > 0 {
                        self.continuation = segment;
                        self.limits[0] = (end, end);
                    }
                    self.pos = offset;
                    self.packets = slot;
                    return Ok(true);
                }
                stop = first;
            }
        }
        Ok(false)
    }
}
