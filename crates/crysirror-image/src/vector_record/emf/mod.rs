// SPDX-License-Identifier: MPL-2.0
//! MS-EMF §2.3.3 and MS-EMFPLUS (2024-04-23) §§2.2–2.3.
//! Dual-mode files use EMF+ exclusively. Plain EMF uses the GDI record reader.
//! No GDI calls, external references or device handles.
use super::*;
use crate::vector_geometry as geo;
use anyhow::bail;
use crysirror_core::{
    image_processing::ImageResource,
    vector_scene::{
        PathCommand as Cmd, VectorBrush as Brush, VectorEndCap as End, VectorGradientStop as Stop,
        VectorLineCap as Cap, VectorLineJoin as Join, VectorSpread as Spread, VectorStroke as Pen,
        VectorWrap as Wrap,
    },
};

mod effects;
mod objects;
mod pen;
mod read;
mod region;
pub(super) use region::Region;
mod write;

const VERSION: u32 = 0xdbc01002;
const EMF: u32 = 0x464d4520;
const PLUS: u32 = 0x2b464d45;
const MAX_RECORDS: usize = 1 << 17;
const MAX_DEPTH: usize = 8;
type Color = [u8; 4];
type Point = [f32; 2];
type Bitmap = (ImageInput, [u32; 2]);

fn unit_scale(unit: u32, dpi: u32) -> Result<f32> {
    let dpi = dpi as f32;
    Ok(match unit {
        0..=2 => 1.,
        3 => dpi / 72.,
        4 => dpi,
        5 => dpi / 300.,
        6 => dpi / 25.4,
        _ => bail!("invalid metafile unit"),
    })
}

#[derive(Clone, Copy)]
struct Input<'a>(&'a [u8]);
impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (part, rest) = self.0.split_at_checked(n).context("truncated EMF+ field")?;
        self.0 = rest;
        Ok(part)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn word(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?))
    }
    fn dword(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }
    fn count(&mut self, max: usize) -> Result<usize> {
        let n = self.dword()? as usize;
        ensure!(n <= max, "EMF+ count exceeds {max}");
        Ok(n)
    }
    fn version(&mut self) -> Result<()> {
        ensure!(
            self.dword()? >> 12 == 0xdbc01,
            "invalid EMF+ graphics version"
        );
        Ok(())
    }
    fn float(&mut self) -> Result<f32> {
        let v = f32::from_bits(self.dword()?);
        ensure!(v.is_finite(), "non-finite EMF+ coordinate");
        Ok(v)
    }
    fn floats<const N: usize>(&mut self) -> Result<[f32; N]> {
        let mut a = [0.; N];
        for v in &mut a {
            *v = self.float()?;
        }
        Ok(a)
    }
    fn matrix(&mut self) -> Result<Affine2> {
        let m = self.floats()?;
        geo::validate_affine(m)?;
        Ok(m)
    }
    fn color(&mut self) -> Result<Color> {
        let [b, g, r, a] = self.dword()?.to_le_bytes();
        Ok([r, g, b, a])
    }
    fn rect(&mut self, flags: u16) -> Result<[f32; 4]> {
        if flags & 0x4000 == 0 {
            return self.floats();
        }
        let mut r = [0.; 4];
        for v in &mut r {
            *v = self.word()? as i16 as f32;
        }
        Ok(r)
    }
    fn string(&mut self, n: usize) -> Result<String> {
        let units = self
            .take(n * 2)?
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>();
        Ok(String::from_utf16(&units)?
            .trim_end_matches('\0')
            .to_owned())
    }
    fn delta(&mut self) -> Result<f32> {
        let a = self.byte()?;
        Ok(if a & 0x80 == 0 {
            ((a << 1) as i8 >> 1) as f32
        } else {
            ((u16::from_be_bytes([a, self.byte()?]) << 1) as i16 >> 1) as f32
        })
    }
    fn points(&mut self, n: usize, flags: u16) -> Result<Vec<Point>> {
        ensure!(
            n <= MAX_COMMANDS && n <= self.0.len() / 2,
            "invalid EMF+ point count"
        );
        let mut prev = [0.; 2];
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            prev = if flags & 0x0800 != 0 {
                [prev[0] + self.delta()?, prev[1] + self.delta()?]
            } else if flags & 0x4000 != 0 {
                [self.word()? as i16 as f32, self.word()? as i16 as f32]
            } else {
                self.floats()?
            };
            out.push(prev);
        }
        Ok(out)
    }
}

/// SourceCopy replaces even fully transparent samples. Erase the geometric
/// coverage first, then add premultiplied source samples with the same clip.
/// This also gives the correct partial coverage at antialiased edges.
pub(super) fn source_copy(
    node: &VectorNode,
    clip: Option<&Region>,
    out: &mut Vec<VectorNode>,
) -> Result<()> {
    use crysirror_core::vector_scene::VectorBlend;
    let mut coverage = node.clone();
    let VectorNode::Path { fill, stroke, .. } = &mut coverage else {
        bail!("expected metafile path")
    };
    let opaque = Brush::Solid { color: [255; 4] };
    if let Some(f) = fill {
        *f = opaque.clone();
    }
    if let Some(s) = stroke {
        s.brush = opaque;
    }
    for (draw, blend) in [
        (coverage, VectorBlend::Erase),
        (node.clone(), VectorBlend::Add),
    ] {
        let mut group = if let Some(area) = clip {
            area.apply(draw)?
        } else {
            VectorNode::Group {
                nodes: vec![draw],
                transform: IDENTITY,
                opacity: 1.,
                blend,
                color_transform: None,
                filters: vec![],
                clip: None,
                mask: None,
            }
        };
        if let VectorNode::Group { blend: mode, .. } = &mut group {
            *mode = blend;
        }
        out.push(group);
    }
    Ok(())
}

pub(super) fn decode_with_layout(bytes: &[u8], layout: &MetafileLayout<'_>) -> Result<Recording> {
    read::decode(bytes, 0, layout)
}

impl Recording {
    /// Inputs in paint order. Resolve them through the owner's image service
    /// and pass the immutable results to encode_emf_plus in the same order.
    pub fn texture_inputs(&self) -> impl Iterator<Item = &ImageInput> {
        self.passes.iter().filter_map(|pass| pass.source.as_ref())
    }
    pub fn encode_emf_plus(
        &self,
        size: [u32; 2],
        textures: &[Arc<dyn ImageResource>],
    ) -> Result<Vec<u8>> {
        write::encode(self, size, textures)
    }
    pub fn decode_emf_plus(bytes: &[u8]) -> Result<Self> {
        decode_with_layout(bytes, &|_| bail!("metafile requires a scoped font library"))
    }
}

#[cfg(test)]
mod tests;
