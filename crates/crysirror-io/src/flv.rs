// SPDX-License-Identifier: MPL-2.0
//! Bounded, incremental FLV v1 container reader shared by the movie codecs.
use anyhow::{Result, ensure};
use std::io::{Read, Seek, SeekFrom};

const MAX_INPUT_BYTES: u64 = 1 << 30;
const MAX_PACKET: usize = 8 * 1024 * 1024;

pub fn is_input(reader: &mut (impl Read + Seek)) -> Result<bool> {
    let pos = reader.stream_position()?;
    let mut magic = [0; 3];
    let read = reader.read_exact(&mut magic);
    reader.seek(SeekFrom::Start(pos))?;
    match read {
        Ok(()) => Ok(&magic == b"FLV"),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn u24(data: &[u8]) -> u32 {
    (u32::from(data[0]) << 16) | (u32::from(data[1]) << 8) | u32::from(data[2])
}

/// One unfiltered FLV audio or video tag. The payload includes its media header.
pub struct Packet {
    pub timestamp_ms: u32,
    pub data: Vec<u8>,
}

/// Incremental reader shared by video and audio workers. Skipped tags are
/// validated and seeked over, not loaded into memory.
pub struct Demux<R> {
    reader: R,
    end: u64,
    first: u64,
    pub has_audio: bool,
    pub has_video: bool,
}

impl<R: Read + Seek> Demux<R> {
    pub fn new(mut reader: R) -> Result<Self> {
        let end = reader.seek(SeekFrom::End(0))?;
        ensure!((13..=MAX_INPUT_BYTES).contains(&end), "FLV input size");
        reader.seek(SeekFrom::Start(0))?;
        let mut h = [0; 9];
        reader.read_exact(&mut h)?;
        ensure!(
            &h[..4] == b"FLV\x01" && h[4] & !5 == 0,
            "invalid FLV v1 header"
        );
        let offset = u64::from(u32::from_be_bytes(h[5..9].try_into()?));
        ensure!((9..=end - 4).contains(&offset), "invalid FLV data offset");
        reader.seek(SeekFrom::Start(offset))?;
        let mut previous = [0; 4];
        reader.read_exact(&mut previous)?;
        ensure!(previous == [0; 4], "invalid FLV initial previous-tag size");
        Ok(Self {
            reader,
            end,
            first: offset + 4,
            has_audio: h[4] & 4 != 0,
            has_video: h[4] & 1 != 0,
        })
    }

    pub fn rewind(&mut self) -> Result<()> {
        self.reader.seek(SeekFrom::Start(self.first))?;
        Ok(())
    }

    pub fn next_audio(&mut self, cancelled: impl FnMut() -> bool) -> Result<Option<Packet>> {
        self.next(8, cancelled)
    }

    pub fn next_video(&mut self, cancelled: impl FnMut() -> bool) -> Result<Option<Packet>> {
        self.next(9, cancelled)
    }

    fn next(&mut self, kind: u8, mut cancelled: impl FnMut() -> bool) -> Result<Option<Packet>> {
        loop {
            if cancelled() {
                return Ok(None);
            }
            let start = self.reader.stream_position()?;
            if start == self.end {
                return Ok(None);
            }
            ensure!(
                self.end.saturating_sub(start) >= 15,
                "truncated FLV tag header"
            );
            let mut tag = [0; 11];
            self.reader.read_exact(&mut tag)?;
            ensure!(
                tag[0] & 0xe0 == 0,
                "filtered or reserved FLV tags are not supported"
            );
            ensure!(tag[8..11] == [0; 3], "invalid FLV stream ID");
            let size = u24(&tag[1..4]) as usize;
            ensure!(
                size as u64 <= self.end - start - 15,
                "truncated FLV tag body"
            );
            let data = if tag[0] == kind {
                ensure!((1..=MAX_PACKET).contains(&size), "FLV packet size");
                let mut bytes = vec![0; size];
                self.reader.read_exact(&mut bytes)?;
                Some(bytes)
            } else {
                self.reader.seek(SeekFrom::Current(size as i64))?;
                None
            };
            let mut previous = [0; 4];
            self.reader.read_exact(&mut previous)?;
            ensure!(
                u32::from_be_bytes(previous) == size as u32 + 11,
                "invalid FLV previous-tag size"
            );
            if let Some(data) = data {
                return Ok(Some(Packet {
                    timestamp_ms: (u32::from(tag[7]) << 24) | u24(&tag[4..7]),
                    data,
                }));
            }
        }
    }
}
