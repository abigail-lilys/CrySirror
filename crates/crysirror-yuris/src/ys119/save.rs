// SPDX-License-Identifier: MPL-2.0
//! The engine's own save files, kept byte-compatible.
//!
//! `save/NNN.dat` (slot = page·5 − 4 + plate, 100 slots) holds, little
//! endian: version 120; an 80×60 bottom-up BGR thumbnail; the day number
//! (`@01005`) and the first 1024 text queue bytes and kinds for the plate;
//! the program counter, script, IF depth and GOSUB depth; the IF stack and
//! the GOSUB frames (IF depth, return pc, script, text line, 256 each); the
//! line counter at the last line-end call (four copies); the SELECT resume
//! point; the whole text queue (bytes, kinds, colors, cell widths, cell
//! heights, glyph waits); then the story globals `@01000`..`@01050` that
//! the game keeps across a load. Layers are not saved: the scripts rebuild
//! the scene from these globals after a load.
use super::text::Queued;
use anyhow::{Context, Result, ensure};

pub(super) const VERSION: u32 = 120;
pub(super) const THUMB: [usize; 2] = [80, 60];
const QUEUE: usize = 0x2000;
/// Offset of the program state read by POSITION_003.
pub(super) const STATE_AT: usize = 4 + 80 * 60 * 3 + 4 + 0x400 + 0x400;
/// Offset of the globals read when a slot is loaded.
pub(super) const GLOBALS_AT: usize = STATE_AT + 16 + 5 * 0x400 + 16 + 16 + 4 * QUEUE + 0x8000 + 2 * QUEUE;

/// (variable, bytes) of the saved globals, in file order.
pub(super) const GLOBALS: &[(u32, usize)] = &[
    (1000, 0x200),
    (1001, 0x400),
    (1002, 0x80),
    (1004, 0x1000),
    (1005, 4),
    (1006, 4),
    (1009, 0x40),
    (1012, 4),
    (1013, 4),
    (1014, 4),
    (1015, 4),
    (1017, 4),
    (1018, 4),
    (1019, 4),
    (1020, 0x40),
    (1021, 4),
    (1022, 0x40),
    (1023, 0x40),
    (1024, 0x40),
    (1025, 0x40),
    (1026, 0x40),
    (1027, 4),
    (1028, 4),
    (1029, 4),
    (1030, 4),
    (1031, 4),
    (1032, 4),
    (1033, 4),
    (1034, 4),
    (1035, 4),
    (1036, 4),
    (1037, 4),
    (1038, 4),
    (1039, 4),
    (1040, 4),
    (1045, 4),
    (1046, 4),
    (1047, 4),
    (1048, 4),
    (1049, 4),
    (1050, 4),
];

/// Program state of a save: (pc, script, IF depth, GOSUB depth), IF stack,
/// GOSUB frames as (IF depth, pc, script, line), the last line-end counter,
/// and the SELECT resume point.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct State {
    pub at: [u32; 4],
    pub ifs: Vec<u32>,
    pub frames: Vec<[u32; 4]>,
    pub line: u32,
    pub select: [u32; 4],
}

fn put(out: &mut Vec<u8>, v: u32) {
    out.extend(v.to_le_bytes());
}
fn get(b: &[u8], at: &mut usize) -> Result<u32> {
    let v = u32::from_le_bytes(b.get(*at..*at + 4).context("save file truncated")?.try_into()?);
    *at += 4;
    Ok(v)
}

/// Encode queued glyphs as the engine's parallel arrays: a double-byte
/// glyph uses two entries (the second of kind 0), a line break kind 9.
pub(super) fn queue_arrays(queue: &[Queued]) -> Result<[Vec<u8>; 6]> {
    let mut a: [Vec<u8>; 6] = [vec![0; QUEUE], vec![0; QUEUE], vec![0; 4 * QUEUE], vec![0; QUEUE], vec![0; QUEUE], vec![0; 2 * QUEUE]];
    let mut n = 0usize;
    for q in queue {
        let bytes = if q.kind == 9 {
            vec![0]
        } else {
            let mut buf = [0u8; 4];
            let s = q.ch.encode_utf8(&mut buf);
            let (b, _, bad) = encoding_rs::SHIFT_JIS.encode(s);
            ensure!(!bad, "text glyph is not CP932");
            b.into_owned()
        };
        for (k, &byte) in bytes.iter().enumerate() {
            ensure!(n < QUEUE - 1, "text queue overflow");
            a[0][n] = byte;
            a[1][n] = if k == 0 { q.kind } else { 0 };
            a[2][4 * n..4 * n + 4].copy_from_slice(&q.color.to_le_bytes());
            a[3][n] = q.w;
            a[4][n] = q.h;
            a[5][2 * n..2 * n + 2].copy_from_slice(&q.wait.to_le_bytes());
            n += 1;
        }
    }
    Ok(a)
}
/// Decode the engine's text arrays back into queued glyphs.
pub(super) fn queue_from(a: &[&[u8]; 6]) -> Result<Vec<Queued>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < QUEUE && a[1][i] != 0 {
        let kind = a[1][i];
        let width = if kind == 2 { 2 } else { 1 };
        let ch = match kind {
            9 => '\n',
            1 | 2 => {
                let (s, _, bad) = encoding_rs::SHIFT_JIS.decode(&a[0][i..(i + width).min(QUEUE)]);
                ensure!(!bad, "saved text is not CP932");
                s.chars().next().context("empty saved glyph")?
            }
            k => anyhow::bail!("saved text kind {k}"),
        };
        out.push(Queued {
            kind,
            ch,
            color: u32::from_le_bytes(a[2][4 * i..4 * i + 4].try_into()?),
            w: a[3][i],
            h: a[4][i],
            wait: u16::from_le_bytes(a[5][2 * i..2 * i + 2].try_into()?),
        });
        i += width;
    }
    Ok(out)
}

/// Assemble a complete save file.
pub(super) fn encode(
    thumb_bgr: &[u8],
    day: i32,
    plate: (&[u8], &[u8]),
    state: &State,
    queue: &[Vec<u8>; 6],
    globals: &[Vec<u8>],
) -> Result<Vec<u8>> {
    ensure!(thumb_bgr.len() == THUMB[0] * THUMB[1] * 3, "save thumbnail size");
    let mut out = Vec::with_capacity(GLOBALS_AT + 0x2000);
    put(&mut out, VERSION);
    out.extend(thumb_bgr);
    put(&mut out, day as u32);
    out.extend(&plate.0[..0x400]);
    out.extend(&plate.1[..0x400]);
    for v in state.at {
        put(&mut out, v);
    }
    let mut ifs = state.ifs.clone();
    ifs.resize(256, 0);
    for v in ifs {
        put(&mut out, v);
    }
    for k in 0..4 {
        for i in 0..256 {
            put(&mut out, state.frames.get(i).map_or(0, |f| f[k]));
        }
    }
    for _ in 0..4 {
        put(&mut out, state.line);
    }
    for v in state.select {
        put(&mut out, v);
    }
    for a in queue {
        out.extend(a);
    }
    debug_assert_eq!(out.len(), GLOBALS_AT);
    for ((_, size), bytes) in GLOBALS.iter().zip(globals) {
        ensure!(bytes.len() == *size, "save global size");
        out.extend(bytes);
    }
    Ok(out)
}

/// The plate preview of a slot: thumbnail BGR, day, text bytes and kinds.
pub(super) fn plate(b: &[u8]) -> Result<Option<(Vec<u8>, i32, Vec<u8>, Vec<u8>)>> {
    let mut at = 0;
    if get(b, &mut at)? != VERSION {
        return Ok(None);
    }
    ensure!(b.len() >= STATE_AT, "save file truncated");
    let thumb = b[4..4 + 14400].to_vec();
    let day = u32::from_le_bytes(b[14404..14408].try_into()?) as i32;
    Ok(Some((thumb, day, b[14408..14408 + 0x400].to_vec(), b[15432..15432 + 0x400].to_vec())))
}

/// POSITION_003: the program state and text queue of a save.
pub(super) fn state(b: &[u8]) -> Result<(State, Vec<Queued>)> {
    let mut at = STATE_AT;
    let mut s = State::default();
    for v in &mut s.at {
        *v = get(b, &mut at)?;
    }
    s.ifs = (0..256).map(|_| get(b, &mut at)).collect::<Result<_>>()?;
    let mut frames = vec![[0u32; 4]; 256];
    for k in 0..4 {
        for f in frames.iter_mut() {
            f[k] = get(b, &mut at)?;
        }
    }
    s.frames = frames;
    s.line = get(b, &mut at)?;
    at += 12;
    for v in &mut s.select {
        *v = get(b, &mut at)?;
    }
    let sizes = [QUEUE, QUEUE, 4 * QUEUE, QUEUE, QUEUE, 2 * QUEUE];
    let mut parts: Vec<&[u8]> = Vec::new();
    for n in sizes {
        parts.push(b.get(at..at + n).context("save file truncated")?);
        at += n;
    }
    let queue = queue_from(&[parts[0], parts[1], parts[2], parts[3], parts[4], parts[5]])?;
    Ok((s, queue))
}

/// The saved globals, in `GLOBALS` order.
pub(super) fn globals(b: &[u8]) -> Result<Vec<&[u8]>> {
    let mut at = GLOBALS_AT;
    GLOBALS
        .iter()
        .map(|&(_, n)| {
            let part = b.get(at..at + n).context("save file truncated")?;
            at += n;
            Ok(part)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_offsets_match_the_engine_reads() {
        assert_eq!(STATE_AT, 16456);
        assert_eq!(GLOBALS_AT, 103_544);
        let queue = vec![
            Queued { kind: 2, ch: 'あ', color: 0xFFFFFF, w: 22, h: 22, wait: 30 },
            Queued { kind: 1, ch: 'a', color: 0x10, w: 22, h: 22, wait: 30 },
            Queued { kind: 9, ch: '\n', color: 0, w: 22, h: 22, wait: 0 },
        ];
        let arrays = queue_arrays(&queue).unwrap();
        assert_eq!(&arrays[0][..4], &[0x82, 0xA0, b'a', 0]);
        assert_eq!(&arrays[1][..4], &[2, 0, 1, 9]);
        let state = State { at: [8, 21, 1, 2], ifs: vec![40], frames: vec![[0, 1, 2, 3]], line: 5, select: [1, 2, 3, 4] };
        let globals: Vec<Vec<u8>> = GLOBALS.iter().map(|&(_, n)| vec![7; n]).collect();
        let b = encode(&[0; 14400], 3, (&[1; 0x400], &[2; 0x400]), &state, &arrays, &globals).unwrap();
        let (s, q) = super::state(&b).unwrap();
        assert_eq!((s.at, s.ifs[0], s.frames[0], s.line, s.select), (state.at, 40, [0, 1, 2, 3], 5, state.select));
        assert_eq!(q, queue);
        assert_eq!(plate(&b).unwrap().unwrap().1, 3);
        assert!(super::globals(&b).unwrap().iter().all(|g| g.iter().all(|&v| v == 7)));
    }
}
