// SPDX-License-Identifier: MPL-2.0
//! 2011 and late cmdEnterAnimation/cmdViewAnimation/cmdLeaveAnimation.
//!
//! cmdEnterAnimation (2011 0xde600) splits 12 + (header >> 28) fields:
//! channel, path flag, CG id or file, layer, level, time, x, y, width,
//! height, a layer-creation order, a delta limit, then the optional
//! flags, proxy, composite name and link count. cmdViewAnimation (2011
//! 0xde000, late 0x18e5f0) inserts the exitAnimation time after the delta
//! limit and always waits. UxAdvSystem::initAnimation (0x67140) creates a
//! missing layer at the clip size and binds a TmAsyncDelta; execAnimation
//! (0x519a0) starts it and fades the layer on channel 8.
use crate::{branch, view_definitions};
use anyhow::{Context, Result, bail, ensure};

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Source {
    /// createDltFilename: the CG resource name with a `.dlt` extension.
    Cg(i32),
    Path(String),
}

/// TmAsyncDelta::prepareProxyImage: what drawProxy paints once a waited
/// exit lets the delta finish (-2 black, -3 white, else an image file).
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Proxy {
    None,
    Solid([u8; 3]),
    Image(String),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Enter {
    pub channel: u8,
    pub source: Source,
    /// Native layer (after cmdLid2lid unless flag 2 names it directly).
    pub slot: u8,
    pub level: u8,
    pub ms: u32,
    pub origin: [i32; 2],
    pub proxy: Proxy,
    /// cmdViewAnimation's exitAnimation time (-1 keeps the last image).
    pub exit: Option<i32>,
}

/// The VM's view of the live channel: the record that is waiting for its
/// clip to open, and the proxy a waited exit paints.
#[derive(Default)]
pub(super) struct State {
    pub enter: Option<usize>,
    pub proxy: Option<Proxy>,
}


fn asset(raw: &[u8]) -> Result<String> {
    let name = std::str::from_utf8(raw)?.replace('\\', "/");
    Ok(crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, &name)?.relative().to_owned())
}

/// Native resident-specific layer alias.
fn layer(id: i32, late: bool) -> Result<i32> {
    if late { view_definitions::layer_late(id) } else { view_definitions::layer2011(id) }
}

impl Enter {
    pub fn parse(raw: &[u8], nibble: u8, view: bool, late: bool) -> Result<Self> {
        let count = 12 + usize::from(view) + usize::from(nibble.min(4));
        let f: Vec<&[u8]> = raw.splitn(count, |b| *b == b',').collect();
        ensure!(f.len() == count, "short ExHibit animation record");
        let n = |i: usize| branch::number(f[i]);
        let channel = u8::try_from(n(0)?).ok().filter(|c| *c <= 4).context("unsupported ExHibit animation channel")?;
        let source = if n(1)? != 0 { Source::Path(asset(f[2])?) } else { Source::Cg(n(2)?) };
        let level = u8::try_from(n(4)?).ok().filter(|l| *l <= 16).context("unsupported ExHibit animation level")?;
        let ms = u32::try_from(n(5)?).context("negative ExHibit animation time")?;
        let origin = [n(6)?, n(7)?];
        // Width/height only enlarge a created layer beyond the clip size;
        // the order -2 and the unlimited delta (-1) are all the corpus uses.
        // The delta limit caps the frames TmAsyncDelta applies per pass; the
        // shared delta player keeps its own pacing.
        ensure!(n(8)? == -1 && n(9)? == -1 && n(10)? == -2 && n(11)? >= -1,
            "unsupported ExHibit animation layer size, order or delta limit");
        let exit = if view { Some(n(12)?) } else { None };
        let tail = 12 + usize::from(view);
        let field = |i: usize| f.get(tail + i).copied();
        let flags = field(0).map(branch::number).transpose()?.unwrap_or(0);
        // Bits 1 (layer mask), 0x80 and 4/0x40 (composite surface) are
        // not modelled; 2 names a native layer and 0x100 is a layer hint.
        ensure!(flags & !0x102 == 0, "unsupported ExHibit animation flags {flags:#x}");
        let proxy = match field(1) {
            None | Some(b"NULL") => Proxy::None,
            Some(p) => match branch::number(p) {
                Ok(-1) => Proxy::None,
                Ok(-2) => Proxy::Solid([0; 3]),
                Ok(-3) => Proxy::Solid([255; 3]),
                _ => Proxy::Image(asset(p)?),
            },
        };
        ensure!(matches!(field(2), None | Some(b"NULL")), "unsupported ExHibit animation composite surface");
        ensure!(field(3).map(branch::number).transpose()?.unwrap_or(0) <= 0, "unsupported ExHibit linked animation deltas");
        let id = n(3)?;
        ensure!(id >= -1, "unsupported ExHibit animation layer {id}");
        // -1 plays on the scene surface: the lowest native slot here.
        let native = if id == -1 { SCENE_SLOT } else if flags & 2 != 0 { id } else { layer(id, late)? };
        let slot = u8::try_from(native).context("unsupported ExHibit animation layer")?;
        Ok(Self { channel, source, slot, level, ms, origin, proxy, exit })
    }
}

/// The native slot a scene-surface delta (layer -1) plays on.
const SCENE_SLOT: i32 = 0;

/// cmdLeaveAnimation: exitAnimation(channel, time, wait).
pub(super) fn parse_leave(words: &[i32]) -> Result<(u8, i32, bool)> {
    let [channel, ms, wait] = words else { bail!("unsupported ExHibit animation exit operands") };
    let channel = u8::try_from(*channel).ok().filter(|c| *c <= 4).context("unsupported ExHibit animation channel")?;
    ensure!(*ms >= -1, "invalid ExHibit animation exit time");
    Ok((channel, *ms, *wait != 0))
}

impl Enter {
    pub fn asset(&self) -> String {
        match &self.source {
            Source::Path(p) => p.clone(),
            Source::Cg(id) => format!("res/g/ev/{:02}/{id:04}.dlt", id / 100),
        }
    }
    pub fn cg(&self) -> i32 {
        match self.source {
            Source::Cg(id) => id,
            Source::Path(_) => -1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_and_view_fields_follow_the_native_split() -> Result<()> {
        let e = Enter::parse(b"0,0,1206,305,16,150,0,0,-1,-1,-2,-1,256,NULL,NULL,0", 4, false, false)?;
        assert_eq!((e.channel, e.slot, e.level, e.ms, e.exit, e.cg()), (0, 9, 16, 150, None, 1206));
        assert_eq!(e.asset(), "res/g/ev/12/1206.dlt");
        let v = Enter::parse(
            br"0,1,res\g\ev\transition\0001.dlt,0,16,0,0,0,-1,-1,-2,-1,-1,2,-2,NULL,0", 4, true, true)?;
        assert_eq!((v.slot, v.exit, v.proxy.clone()), (0, Some(-1), Proxy::Solid([0; 3])));
        assert_eq!(v.asset(), "res/g/ev/transition/0001.dlt");
        let k = Enter::parse(
            br"0,1,res\g\ev\effect\katana.dlt,605,16,0,0,0,-1,-1,-2,-1,-1,0,res\g\ev\effect\katana.gyu,NULL,0", 4, true, true)?;
        assert_eq!(k.proxy, Proxy::Image("res/g/ev/effect/katana.gyu".into()));
        assert!(Enter::parse(b"0,0,1206,305,16,150,0,0,-1,-1,-2,-1,1,NULL,NULL,0", 4, false, false).is_err());
        assert!(Enter::parse(b"0,0,1206,305,16,150,0,0,-1,-1,-2,-1,0,NULL,NULL,2", 4, false, false).is_err());
        assert_eq!(parse_leave(&[0, 300, 1])?, (0, 300, true));
        Ok(())
    }
}
