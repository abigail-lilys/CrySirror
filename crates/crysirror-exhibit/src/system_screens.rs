// SPDX-License-Identifier: MPL-2.0
//! Title and system-screen records of the 2011 and late residents that
//! map onto existing movie and control actions.
use crate::{Action, movie, native_numbers::integer2011, registers::Expression};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::path::{Mount, VfsPath};

fn path(raw: &[u8]) -> Result<String> {
    let name = std::str::from_utf8(raw).context("ExHibit movie path")?.replace('\\', "/");
    ensure!(!name.is_empty(), "empty ExHibit movie path");
    Ok(VfsPath::new(Mount::Asset, &name)?.relative().to_owned())
}

/// The string forms of cmdPlayVideo, cmdEnterMovie and cmdLeaveMovie
/// (late 0x184fd0/0x171070/0x182320; 2011 shares the field order).
pub(super) fn movie(op: u16, raw: &[u8]) -> Result<Action> {
    let f: Vec<&[u8]> = raw.split(|b| *b == b',').map(<[u8]>::trim_ascii).collect();
    let n = |i: usize| f.get(i).map_or(0, |v| integer2011(v));
    Ok(match op {
        // id, colour, minimum time, volume, x, y, w, h, layer, path.
        0x70 => {
            ensure!(f.len() == 10 && n(8) == -2, "unsupported ExHibit video record layout or layer");
            let id = n(0);
            let path = if id >= 0 { movie::Movie::path(id) } else { path(f[9])? };
            let rect = if n(6) > 0 { [n(4), n(5), n(6), n(7)] } else { [0; 4] };
            Action::PlayVideo(movie::Movie { cg: (id >= 0).then_some(id), path, sound: -1, rect })
        }
        // channel, id, effect, layer, flags, x, y, w, h, path, extra.
        0x71 => {
            ensure!(f.len() == 11, "unsupported ExHibit movie record layout");
            ensure!(n(0) == 0 && n(3) == -1 && n(4) == 0 && f[10] == b"NULL",
                "unsupported ExHibit movie channel, layer, flags or distributed data");
            let id = n(1);
            let path = if id >= 0 { movie::Movie::path(id) } else { path(f[9])? };
            Action::Movie(movie::Movie { cg: (id >= 0).then_some(id), path, sound: n(2).max(-1), rect: [n(5), n(6), n(7), n(8)] })
        }
        // channel, flags (bit 0 waits for the end), effect fade.
        0x72 => {
            ensure!(f.len() == 3 && n(0) == 0 && n(1) & !1 == 0, "unsupported ExHibit movie leave record");
            Action::LeaveMovie(n(1) & 1 != 0, n(2))
        }
        _ => bail!("unsupported ExHibit movie opcode {op:#06x}"),
    })
}

/// cmdExHIBIT 51 (2011 0xd4e6b.. case 51): condition, flags, layer, x, y,
/// w, h (non-positive: the image size) and the image. Flag 0x80 takes the
/// name literally (else a DLT proxy number), 0x10 loads it with an alpha
/// plane, 2 also copies that plane, 0x8000 skips the screen update.
#[derive(Debug, PartialEq)]
pub(super) struct Paste {
    pub when: crate::branch::Condition,
    pub layer: Expression,
    pub x: Expression,
    pub y: Expression,
    pub w: Expression,
    pub h: Expression,
    pub path: String,
    pub alpha: bool,
}

pub(super) fn paste(tail: &[u8]) -> Result<Action> {
    let f: Vec<&[u8]> = tail.splitn(8, |b| *b == b',').map(<[u8]>::trim_ascii).collect();
    ensure!(f.len() == 8, "short ExHibit layer paste");
    let flags = integer2011(f[1]) as u32;
    ensure!(flags & !(0x8000 | 0x1000 | 0x80 | 0x10 | 2) == 0 && flags & 0x80 != 0,
        "unsupported ExHibit layer paste flags {flags:#x}");
    let e = |i: usize| Expression::parse(f[i]);
    Ok(Action::PasteImage(Paste {
        when: crate::branch::Condition::for_abi(f[0], 3)?,
        layer: e(2)?,
        x: e(3)?,
        y: e(4)?,
        w: e(5)?,
        h: e(6)?,
        path: path(f[7])?,
        alpha: flags & 2 != 0,
    }))
}

/// cmdExHIBIT 25 openURL, 27 skipCancel, 28 autoCancel (2011 cases at
/// 0xd4e6b.., late jump table 0x171bde cases 27/28).
pub(super) fn service(code: i32) -> Action {
    match code {
        27 => Action::CancelSkip,
        28 => Action::CancelAuto,
        // The portable host has no external-browser service.
        _ => Action::NativeMethodReturn,
    }
}

/// A layer-surface copy (cmdCopyLayer 0xf8, 2011 0x1035d0 → copyLayer
/// 0xd4030) or draw (late cmdDrawLayer 0x4b, 0x16bba0).
#[derive(Debug, PartialEq)]
pub(super) struct LayerDraw {
    pub source: LayerSource,
    /// Source rectangle; non-positive sizes take the source's.
    pub from: [i32; 4],
    /// Destination layer id (aliased by the executor) and rectangle;
    /// non-positive sizes take the source rectangle's.
    pub layer: i32,
    pub to: [i32; 4],
    /// Copy colour (bit 0) and the alpha plane (bit 1).
    pub planes: u8,
}

#[derive(Debug, PartialEq)]
pub(super) enum LayerSource {
    Layer(i32),
    Cg(i32),
    /// A fill: 0xRRGGBB, or the alpha byte when only alpha is drawn.
    Fill(i32),
}

/// cmdCopyLayer: extra filter count, flags, source layer and rectangle,
/// destination layer and rectangle. Flag 1 copies colour, 2 the alpha
/// plane; 0x10 stretches (admitted at equal sizes), 0x40 names the source.
pub(super) fn copy_layer(raw: &[u8]) -> Result<Action> {
    let f: Vec<&[u8]> = raw.split(|b| *b == b',').map(<[u8]>::trim_ascii).collect();
    ensure!(f.len() >= 12, "short ExHibit layer copy");
    let n = |i: usize| integer2011(f[i]);
    ensure!(n(0) == 0 && f[12..].iter().all(|v| *v == b"*" || v.is_empty()),
        "unsupported ExHibit layer copy filters");
    let flags = n(1);
    ensure!(flags & !(1 | 2 | 0x10) == 0 && flags & 3 != 0, "unsupported ExHibit layer copy flags {flags:#x}");
    let draw = LayerDraw {
        source: LayerSource::Layer(n(2)),
        from: [n(3), n(4), n(5), n(6)],
        layer: n(7),
        to: [n(8), n(9), n(10), n(11)],
        planes: (flags & 3) as u8,
    };
    ensure!(flags & 0x10 == 0 || draw.to[2] <= 0 || [draw.to[2], draw.to[3]] == [draw.from[2], draw.from[3]],
        "unsupported ExHibit stretched layer copy");
    Ok(Action::DrawLayer(draw))
}

/// cmdDrawLayer words: value, mask, effect, time, surface flags, flags,
/// layer, x, y, w, h, source x, y, w, h, two reserved words and (format
/// 1) the level. Flag bits 8..11 pick the source (0: a CG below 256 is a
/// fill), bit 7 draws the alpha plane alone. Only the immediate effect.
pub(super) fn draw_layer(w: &[i32]) -> Result<Action> {
    ensure!(matches!(w.len(), 17 | 18), "unsupported ExHibit layer draw arity {}", w.len());
    ensure!(w[1] == -1 && w[2] == 255 && w[4] == 0 && w.get(17).is_none_or(|l| *l == 255),
        "unsupported ExHibit layer draw mask, effect, surface or level");
    let flags = w[5];
    ensure!(flags & !0xf80 == 0, "unsupported ExHibit layer draw flags {flags:#x}");
    let kind = match (flags >> 8) & 15 {
        0 => i32::from(w[0] < 256) + 1,
        k => k,
    };
    let source = match kind {
        1 => LayerSource::Cg(w[0]),
        2 => LayerSource::Fill(w[0]),
        3 => LayerSource::Layer(w[0]),
        k => bail!("unsupported ExHibit layer draw source {k}"),
    };
    Ok(Action::DrawLayer(LayerDraw {
        source,
        from: [w[11], w[12], w[13], w[14]],
        layer: w[6],
        to: [w[7], w[8], w[9], w[10]],
        planes: if flags & 0x80 != 0 { 2 } else { 3 },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movie_string_forms_keep_paths_sound_and_wait() -> Result<()> {
        let Action::Movie(m) = movie(0x71, b"0,-1,-1,-1,0,0,0,1920,1080,res\\g\\ev\\02\\0297.wmv,NULL")? else { panic!() };
        assert_eq!((m.path.as_str(), m.sound, m.rect), ("res/g/ev/02/0297.wmv", -1, [0, 0, 1920, 1080]));
        let Action::Movie(m) = movie(0x71, b"0,386,69,-1,0,0,0,1024,576,NULL,NULL")? else { panic!() };
        assert_eq!((m.cg, m.sound), (Some(386), 69));
        assert!(matches!(movie(0x72, b"0,1,-1")?, Action::LeaveMovie(true, -1)));
        let Action::PlayVideo(v) = movie(0x70, b"1299,0,2000,-1,0,0,0,0,-2,")? else { panic!() };
        assert_eq!((v.cg, v.rect), (Some(1299), [0; 4]));
        assert!(movie(0x71, b"1,-1,-1,-1,0,0,0,1,1,a.wmv,NULL").is_err());
        Ok(())
    }
}
