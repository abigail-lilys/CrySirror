// SPDX-License-Identifier: MPL-2.0
//! CLIP Studio data-only document reader. Layout reference: wamsoft/clipparse
//! 322a273c0e059d1dee9132af78289efa12a59522 (clipfile.cpp, CLIP_FORMAT.md).
//! Layer indices are bottom-up postorder and the synthetic root is excluded.
mod adjust;
mod write;
use crate::{ImageSurface, rgba_len};
use anyhow::{Context, Result, bail, ensure};
use crysirror_sqlite_vfs::{self as sqlite,Connection,OptionalExtension};
use std::{collections::BTreeMap, io::Read, ops::Range, sync::Arc};
pub use write::{Change, Pixels};

#[derive(Clone, Debug)]
pub struct Plane {
    pub size: [u32; 2],
    pub cols: u32,
    pub rows: u32,
    pub mode: u32,
    pub channels: u32,
    pub bits: u32,
    pub plane_bytes: u32,
    pub block: [u32; 2],
    fill: [u8; 4],
    blocks: Vec<Range<usize>>,
}
#[derive(Clone, Debug, Default)]
pub struct Layer {
    pub id: i64,
    pub name: String,
    pub kind: i64,
    pub folder: i64,
    pub visible: bool,
    pub opacity: u16,
    pub composite: i64,
    pub clipping: bool,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub image: Option<Arc<Plane>>,
    pub mask: Option<Arc<Plane>>,
    filter: Vec<u8>,
    first: i64,
    next: i64,
}
pub struct Document {
    source: Arc<[u8]>,
    db: Range<usize>,
    pub root: i64,
    pub size: [u32; 2],
    pub dpi: f64,
    pub layers: Vec<Layer>,
    pub roots: Vec<usize>,
    pub preview: Option<Vec<u8>>,
    pub external_count: usize,
}
fn slice(b: &[u8], p: usize, n: usize) -> Result<&[u8]> {
    b.get(p..p.checked_add(n).context("CLIP offset overflow")?)
        .context("truncated CLIP record")
}
fn word(b: &[u8], p: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(slice(b, p, 4)?.try_into()?))
}
fn wide(b: &[u8], p: usize) -> Result<usize> {
    Ok(usize::try_from(u64::from_be_bytes(
        slice(b, p, 8)?.try_into()?,
    ))?)
}
fn tag(b: &[u8], p: usize, s: &str) -> Result<()> {
    ensure!(
        word(b, p)? as usize == s.len()
            && slice(b, p + 4, s.len() * 2)?
                .iter()
                .copied()
                .eq(s.encode_utf16().flat_map(u16::to_be_bytes)),
        "invalid CLIP {s} tag"
    );
    Ok(())
}
fn tile_area([w, h]: [u32; 2]) -> Result<usize> {
    Ok(rgba_len(w, h)? / 4)
}
fn plane(a: &[u8], data: Option<&Range<usize>>) -> Result<Plane> {
    tag(a, 16, "Parameter")?;
    let n = |off: usize| word(a, 38 + off);
    let mut p = Plane {
        size: [n(0)?, n(4)?],
        cols: n(8)?,
        rows: n(12)?,
        mode: n(16)?,
        channels: n(24)?,
        bits: n(28)?,
        plane_bytes: n(32)?,
        block: [n(60)?, n(56)?],
        fill: [0; 4],
        blocks: vec![],
    };
    tag(a, 118, "InitColor")?;
    if word(a, 144)? != 0 {
        p.fill = word(a, 148)?.to_be_bytes();
    }
    let extra = word(a, 152)? as usize;
    ensure!(extra <= 1024, "CLIP color count");
    let pos = 160 + extra * 4;
    tag(a, pos, "BlockSize")?;
    let count = word(a, pos + 26)? as usize;
    ensure!(
        count <= 65536
            && p.cols > 0
            && p.rows > 0
            && u64::from(p.cols) * u64::from(p.rows) >= count as u64,
        "CLIP block grid"
    );
    if let Some(range) = data {
        let mut at = range.start;
        for i in 0..count {
            let end = at
                .checked_add(word(a, pos + 34 + 4 * i)? as usize)
                .context("block size")?;
            ensure!(end <= range.end, "CLIP block outside external chunk");
            p.blocks.push(at..end);
            at = end;
        }
    }
    Ok(p)
}
fn database(b: &[u8], readonly: bool) -> Result<Connection> {
    ensure!(
        b.len() <= 64 << 20 && b.starts_with(b"SQLite format 3\0"),
        "invalid CLIP database"
    );
    let mut c = Connection::image(b, readonly, 64 << 20)?;
    c.limit_values(32 << 20);
    c.limit_pages(16384)?;
    let mut budget = 50000;
    c.progress_handler(
        1000,
        Some(move || {
            budget -= 1;
            budget <= 0
        }),
    )?;
    Ok(c)
}
fn flatten(
    rows: &mut BTreeMap<i64, Layer>,
    mut id: i64,
    out: &mut Vec<Layer>,
    depth: usize,
) -> Result<Vec<usize>> {
    ensure!(depth <= 64, "CLIP group nesting");
    let mut ids = vec![];
    while id != 0 {
        let mut l = rows
            .remove(&id)
            .context("broken or cyclic CLIP layer chain")?;
        if l.folder & 1 != 0 {
            l.children = flatten(rows, l.first, out, depth + 1)?;
        }
        let index = out.len();
        for &child in &l.children {
            out[child].parent = Some(index);
        }
        id = l.next;
        ids.push(index);
        out.push(l);
    }
    Ok(ids)
}
impl Document {
    pub fn parse(source: Arc<[u8]>) -> Result<Self> {
        let b = &source[..];
        ensure!(
            b.len() <= 256 << 20
                && b.starts_with(b"CSFCHUNK")
                && wide(b, 8)? == b.len()
                && wide(b, 16)? == 24,
            "invalid CLIP header"
        );
        let mut pos = 24;
        let mut chunks = 0usize;
        let mut exts = BTreeMap::new();
        let mut db = None;
        while pos < b.len() {
            chunks += 1;
            ensure!(chunks <= 65540, "CLIP chunk count");
            let kind = slice(b, pos, 8)?;
            let len = wide(b, pos + 8)?;
            let start = pos + 16;
            let chunk = slice(b, start, len)?;
            pos = start + len;
            match kind {
                b"CHNKHead" => (),
                b"CHNKExta" => {
                    ensure!(
                        exts.len() < 65536 && wide(chunk, 0)? == 40,
                        "external chunk header"
                    );
                    let n = wide(chunk, 48)?;
                    slice(chunk, 56, n)?;
                    let name = std::str::from_utf8(slice(chunk, 8, 40)?)?.to_owned();
                    ensure!(
                        exts.insert(name, start + 56..start + 56 + n).is_none(),
                        "duplicate external id"
                    );
                }
                b"CHNKSQLi" => {
                    ensure!(db.is_none(), "duplicate CLIP database");
                    db = Some(start..pos);
                }
                b"CHNKFoot" => {
                    ensure!(pos == b.len(), "trailing CLIP data");
                    break;
                }
                _ => bail!("unknown CLIP chunk"),
            }
        }
        let db = db.context("missing CLIP database")?;
        let c = database(&source[db.clone()], true)?;
        let (w,h,root,dpi):(f64,f64,i64,f64)=c.query_row("SELECT CanvasWidth,CanvasHeight,CanvasRootFolder,coalesce(CanvasResolution,72) FROM Canvas LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        let mut planes = BTreeMap::new();
        let mut budget = 32usize << 20;
        let mut s=c.prepare("SELECT m.MainId,o.Attribute,CAST(o.BlockData AS TEXT) FROM Mipmap m JOIN MipmapInfo i ON i.MainId=m.BaseMipmapInfo JOIN Offscreen o ON o.MainId=i.Offscreen JOIN (SELECT LayerRenderMipmap AS id FROM Layer UNION SELECT LayerLayerMaskMipmap FROM Layer) l ON l.id=m.MainId")?;
        let mut q = s.query([])?;
        while let Some(row) = q.next()? {
            let attr: Vec<u8> = row.get(1)?;
            let id: Option<String> = row.get(2)?;
            budget = budget
                .checked_sub(attr.len())
                .context("CLIP attributes limit")?;
            let range = id
                .as_ref()
                .filter(|s| !s.is_empty())
                // Offscreen rows may reserve a key without physical tiles
                // after resizing or when a lower mip is generated lazily.
                .and_then(|k| exts.get(k));
            let p = plane(&attr, range)?;
            budget = budget
                .checked_sub(p.blocks.len() * std::mem::size_of::<Range<usize>>())
                .context("CLIP block index budget")?;
            planes.insert(row.get::<_, i64>(0)?, Arc::new(p));
        }
        let mut rows = BTreeMap::new();
        let mut s=c.prepare("SELECT MainId,LayerName,LayerType,LayerFolder,LayerVisibility,LayerOpacity,LayerComposite,LayerClip,LayerFirstChildIndex,LayerNextIndex,LayerRenderMipmap,LayerLayerMaskMipmap FROM Layer")?;
        let mut q = s.query([])?;
        while let Some(r) = q.next()? {
            ensure!(rows.len() < 8192, "CLIP layer count");
            let n = |i: usize| r.get::<_, Option<i64>>(i).map(|n| n.unwrap_or(0));
            let name = r.get::<_, Option<String>>(1)?.unwrap_or_default();
            ensure!(name.len() <= 4096, "CLIP name limit");
            let kind = n(2)?;
            let filter = if kind & 4096 != 0 {
                let bytes: Vec<u8> = c.query_row(
                    "SELECT FilterLayerInfo FROM Layer WHERE MainId=?1",
                    [n(0)?],
                    |r| r.get(0),
                )?;
                budget = budget
                    .checked_sub(bytes.len())
                    .context("CLIP filter budget")?;
                bytes
            } else {
                Vec::new()
            };
            let l = Layer {
                id: n(0)?,
                name,
                kind,
                filter,
                folder: n(3)?,
                visible: n(4)? != 0,
                opacity: n(5)?.clamp(0, 256) as u16,
                composite: n(6)?,
                clipping: n(7)? != 0,
                first: n(8)?,
                next: n(9)?,
                image: planes.get(&n(10)?).cloned(),
                mask: planes.get(&n(11)?).cloned(),
                ..Default::default()
            };
            ensure!(rows.insert(l.id, l).is_none(), "duplicate layer id");
        }
        let top = rows.remove(&root).context("missing CLIP root")?;
        let size = top.image.as_ref().map_or([w as u32, h as u32], |p| p.size);
        ensure!(
            size.iter().all(|n| (1..=65536).contains(n)),
            "CLIP canvas size"
        );
        let mut layers = vec![];
        let roots = flatten(&mut rows, top.first, &mut layers, 0)?;
        let preview = if c
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='CanvasPreview'",
                [],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        {
            c.query_row("SELECT ImageData FROM CanvasPreview LIMIT 1", [], |r| {
                r.get::<_, Option<Vec<u8>>>(0)
            })
            .optional()?
            .flatten()
        } else {
            None
        };
        Ok(Self {
            source,
            db,
            root,
            size,
            dpi: if dpi > 0. { dpi } else { 72. },
            layers,
            roots,
            preview,
            external_count: exts.len(),
        })
    }
    fn pixels(
        &self,
        p: &Plane,
        [x, y, w, h]: [i32; 4],
        check: &dyn Fn() -> Result<()>,
    ) -> Result<ImageSurface> {
        let (width, height) = (u32::try_from(w)?, u32::try_from(h)?);
        let mut rgba = p.fill.repeat(rgba_len(width, height)? / 4);
        let [bw, bh] = p.block;
        let area = tile_area(p.block)?;
        for (i, range) in p.blocks.iter().enumerate() {
            check()?;
            let left = i as i64 % i64::from(p.cols) * i64::from(bw);
            let top = i as i64 / i64::from(p.cols) * i64::from(bh);
            let dx = left - i64::from(x);
            let dy = top - i64::from(y);
            if range.is_empty()
                || dx >= w as i64
                || dy >= h as i64
                || dx + bw as i64 <= 0
                || dy + bh as i64 <= 0
            {
                continue;
            }
            let b = &self.source[range.clone()];
            tag(b, 4, "BlockDataBeginChunk")?;
            ensure!(
                word(b, 0)? as usize == b.len() && word(b, 46)? as usize == i,
                "CLIP block index"
            );
            if word(b, 62)? == 0 {
                continue;
            }
            let n = word(b, 50)? as usize;
            ensure!(
                n <= (8 << 20).max(area * 5) && word(b, 54)? == bw && word(b, 58)? == bh,
                "CLIP decoded block size"
            );
            let clen = u32::from_le_bytes(slice(b, 70, 4)?.try_into()?) as usize;
            ensure!(
                clen <= b.len() && word(b, 66)? as usize == clen + 4,
                "CLIP compressed length"
            );
            let mut raw = Vec::with_capacity(n);
            flate2::read::ZlibDecoder::new(slice(b, 74, clen)?)
                .take(n as u64 + 1)
                .read_to_end(&mut raw)?;
            ensure!(raw.len() == n, "CLIP inflate length");
            ensure!(
                p.channels != 1 || p.plane_bytes as usize <= n,
                "invalid CLIP channel offset"
            );
            let byte = |i: usize| raw.get(i).copied().context("short CLIP plane");
            for row in (-dy).max(0)..(h as i64 - dy).min(bh as i64) {
                if top + row >= p.size[1] as i64 {
                    break;
                }
                for col in (-dx).max(0)..(w as i64 - dx).min(bw as i64) {
                    if left + col >= p.size[0] as i64 {
                        break;
                    }
                    let to = (((dy + row) * w as i64 + dx + col) * 4) as usize;
                    let (r, c, stride) = (row as usize, col as usize, bw as usize);
                    let at = r * stride + c;
                    let pixel = match p.channels {
                        4 => {
                            let color = area + at * 4;
                            [byte(color + 2)?, byte(color + 1)?, byte(color)?, byte(at)?]
                        }
                        0 => [255, 255, 255, byte(at)?],
                        1 => {
                            let gray = |base: usize| -> Result<u8> {
                                if p.bits == 1 {
                                    Ok(((byte(base + at / 8)? >> (7 - at % 8)) & 1) * 255)
                                } else {
                                    byte(base + at)
                                }
                            };
                            let g = gray(p.plane_bytes as usize)?;
                            [g, g, g, gray(0)?]
                        }
                        _ => bail!("unsupported CLIP channels"),
                    };
                    rgba[to..to + 4].copy_from_slice(&pixel);
                }
            }
        }
        Ok(ImageSurface {
            width,
            height,
            rgba,
        })
    }
    pub fn region(
        &self,
        index: usize,
        rect: [i32; 4],
        mode: u8,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<ImageSurface> {
        let l = self.layers.get(index).context("CLIP layer index")?;
        ensure!(mode <= 2, "unknown CLIP image mode");
        let get = |p: &Option<Arc<Plane>>| {
            self.pixels(p.as_ref().context("missing CLIP image plane")?, rect, check)
        };
        if mode == 1 {
            let mut mask = get(&l.mask)?;
            for c in mask.rgba.chunks_exact_mut(4) {
                let a = c[3];
                c.copy_from_slice(&[a, a, a, 255]);
            }
            return Ok(mask);
        }
        let mut image = get(&l.image)?;
        if mode == 2 && l.kind & 2 != 0 && l.mask.is_some() {
            let mask = get(&l.mask)?;
            for (a, m) in image
                .rgba
                .iter_mut()
                .skip(3)
                .step_by(4)
                .zip(mask.rgba.iter().skip(3).step_by(4))
            {
                *a = ((u16::from(*a) * u16::from(*m) + 127) / 255) as u8;
            }
        }
        Ok(image)
    }
    /// Render postorder sibling lists. A pass-through folder starts from the
    /// parent backdrop, while isolated folders start with transparent pixels.
    pub fn merged(&self, check: &dyn Fn() -> Result<()>) -> Result<ImageSurface> {
        let [width, height] = self.size;
        let mut rgba = vec![0; rgba_len(width, height)?];
        let mut budget = 1usize << 30;
        self.merge_children(&self.roots, &mut rgba, None, check, &mut budget)?;
        Ok(ImageSurface {
            width,
            height,
            rgba,
        })
    }
    fn merge_children(
        &self,
        indices: &[usize],
        out: &mut [u8],
        mut coverage: Option<&mut [u8]>,
        check: &dyn Fn() -> Result<()>,
        budget: &mut usize,
    ) -> Result<()> {
        use crate::{layer_blend, psd::BlendMode as B};
        let [w, h] = self.size;
        let rect = [0, 0, w as i32, h as i32];
        let mut base = Vec::new();
        for (j, &i) in indices.iter().enumerate() {
            check()?;
            let l = &self.layers[i];
            if !l.clipping {
                base.clear();
            }
            if !l.visible || l.opacity == 0 || (l.clipping && base.is_empty()) {
                continue;
            }
            let capture =
                !l.clipping && indices.get(j + 1).is_some_and(|&k| self.layers[k].clipping);
            if l.kind & 4096 != 0 {
                *budget = budget
                    .checked_sub(out.len().max(65536))
                    .context("CLIP filter budget")?;
                let mut filtered = out.to_vec();
                adjust::apply(&l.filter, &mut filtered, check)?;
                let mask = (l.kind & 2 != 0 && l.mask.is_some())
                    .then(|| self.region(i, rect, 1, check))
                    .transpose()?;
                for (n, (d, s)) in out
                    .chunks_exact_mut(4)
                    .zip(filtered.chunks_exact(4))
                    .enumerate()
                {
                    let mut a = u32::from(l.opacity) * 255 / 256;
                    if let Some(m) = &mask {
                        a = (a * u32::from(m.rgba[n * 4]) + 127) / 255;
                    }
                    if capture {
                        base.push((a * u32::from(d[3]) / 255) as u8);
                    }
                    if l.clipping {
                        a = (a * u32::from(base[n]) + 127) / 255;
                    }
                    for c in 0..3 {
                        d[c] =
                            ((u32::from(d[c]) * (255 - a) + u32::from(s[c]) * a + 127) / 255) as u8;
                    }
                }
                continue;
            }
            let mode = match l.composite {
                0 => B::Normal,
                1 => B::Darken,
                2 => B::Multiply,
                3 => B::ColorBurn,
                4 => B::LinearBurn,
                5 => B::Subtract,
                6 => B::DarkerColor,
                7 => B::Lighten,
                8 => B::Screen,
                9 | 10 => B::ColorDodge,
                11 | 12 => B::LinearDodge,
                13 => B::LighterColor,
                14 => B::Overlay,
                15 => B::SoftLight,
                16 => B::HardLight,
                17 => B::VividLight,
                18 => B::LinearLight,
                19 => B::PinLight,
                20 => B::HardMix,
                21 => B::Difference,
                22 => B::Exclusion,
                23 => B::Hue,
                24 => B::Saturation,
                25 => B::Color,
                26 => B::Luminosity,
                30 if l.folder & 1 != 0 => B::PassThrough,
                36 => B::Divide,
                _ => bail!("unsupported CLIP blend {}", l.composite),
            };
            let pass = mode == B::PassThrough;
            let folder = l.folder & 1 != 0;
            let masked = folder && l.kind & 2 != 0 && l.mask.is_some();
            if pass && l.opacity == 256 && !masked && !l.clipping && !capture {
                self.merge_children(&l.children, out, coverage.as_deref_mut(), check, budget)?;
                continue;
            }
            // A pass-through group blends against its parent, but its clipping
            // matte must exclude the backdrop. Accumulate it in the same traversal.
            let mut matte = if pass && (capture || coverage.is_some()) {
                *budget = budget
                    .checked_sub(out.len() / 4)
                    .context("CLIP matte budget")?;
                Some(vec![0u8; out.len() / 4])
            } else {
                None
            };
            *budget = budget
                .checked_sub(out.len())
                .context("CLIP composite budget")?;
            let src = if folder {
                let mut layer = if pass {
                    out.to_vec()
                } else {
                    vec![0; out.len()]
                };
                self.merge_children(&l.children, &mut layer, matte.as_deref_mut(), check, budget)?;
                layer
            } else {
                self.region(i, rect, 2, check)?.rgba
            };
            let mask = masked.then(|| self.region(i, rect, 1, check)).transpose()?;
            for (index, (d, s)) in out.chunks_exact_mut(4).zip(src.chunks_exact(4)).enumerate() {
                if index % 65536 == 0 {
                    check()?
                }
                let mut a = if pass { 255 } else { u32::from(s[3]) } * u32::from(l.opacity) / 256;
                if let Some(m) = &mask {
                    a = (a * u32::from(m.rgba[index * 4]) + 127) / 255;
                }
                let ink = matte
                    .as_ref()
                    .map_or(a, |m| (a * u32::from(m[index]) + 127) / 255);
                if capture {
                    base.push(ink as u8)
                }
                if !l.clipping
                    && let Some(m) = coverage.as_deref_mut()
                {
                    m[index] = (ink + (u32::from(m[index]) * (255 - ink) + 127) / 255) as u8;
                }
                if l.clipping {
                    a = (a * u32::from(base[index]) + 127) / 255;
                }
                if pass {
                    layer_blend::pass(d, s, a)
                } else if matches!(l.composite, 10 | 12) {
                    adjust::glow(d, s, a, l.composite == 10)
                } else {
                    layer_blend::over(d, s, a, mode)
                }
            }
        }
        Ok(())
    }
    fn editable(&self) -> Result<Connection> {
        let c = database(&self.source[self.db.clone()], false)?;
        ensure!(
            c.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='trigger' OR type='view'",
                [],
                |r| r.get::<_, i64>(0)
            )? == 0,
            "unsupported active CLIP schema"
        );
        Ok(c)
    }
    /// Edit an isolated copy of the metadata database and retain pixel chunks.
    pub fn edit(
        &self,
        updates: &[(i64, String, String)],
        preview: Option<(&[u8], u32, u32)>,
    ) -> Result<Vec<u8>> {
        let mut c = self.editable()?;
        for (id, k, v) in updates {
            let col = match k.as_str() {
                "name" => "LayerName",
                "visibility" => "LayerVisibility",
                "opacity" => "LayerOpacity",
                "composite" => "LayerComposite",
                "clipping" => "LayerClip",
                "folder" => "LayerFolder",
                _ => bail!("unknown layer attribute"),
            };
            let value = if k == "name" {
                sqlite::Value::Text(v.clone())
            } else {
                let n = v.parse::<i64>()?;
                if n < 0 {
                    continue;
                }
                sqlite::Value::Integer(n)
            };
            ensure!(
                c.execute(
                    &format!("UPDATE Layer SET {col}=?1 WHERE MainId=?2"),
                    sqlite::params![value, id]
                )? == 1,
                "CLIP layer id"
            );
        }
        if let Some((png, w, h)) = preview {
            if c.execute(
                "UPDATE CanvasPreview SET ImageType=1,ImageWidth=?1,ImageHeight=?2,ImageData=?3",
                sqlite::params![w, h, png],
            )? == 0
            {
                ensure!(c.execute("INSERT INTO CanvasPreview(MainId,CanvasId,ImageType,ImageWidth,ImageHeight,ImageData) SELECT 1,MainId,1,?1,?2,?3 FROM Canvas",sqlite::params![w,h,png])?==1,"missing canvas preview");
            }
        }
        let db = c.snapshot()?;
        let mut bytes = self.source[..self.db.start].to_vec();
        let at = bytes.len() - 8;
        bytes[at..].copy_from_slice(&(db.len() as u64).to_be_bytes());
        bytes.extend_from_slice(&db);
        bytes.extend_from_slice(&self.source[self.db.end..]);
        let size = bytes.len() as u64;
        bytes[8..16].copy_from_slice(&size.to_be_bytes());
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(next: i64) -> Result<Arc<[u8]>> {
        let c = Connection::open_in_memory()?;
        c.execute_batch(
            "CREATE TABLE Canvas(CanvasWidth, CanvasHeight, CanvasRootFolder, CanvasResolution);
             INSERT INTO Canvas VALUES(4, 3, 1, 300);
             CREATE TABLE Mipmap(MainId, BaseMipmapInfo);
             CREATE TABLE MipmapInfo(MainId, Offscreen);
             CREATE TABLE Offscreen(MainId, Attribute, BlockData);
             CREATE TABLE Layer(MainId INTEGER, LayerName TEXT, LayerType INTEGER,
                 LayerFolder INTEGER, LayerVisibility INTEGER, LayerOpacity INTEGER,
                 LayerComposite INTEGER, LayerClip INTEGER, LayerFirstChildIndex INTEGER,
                 LayerNextIndex INTEGER, LayerRenderMipmap INTEGER, LayerLayerMaskMipmap INTEGER);
             INSERT INTO Layer VALUES(1,'root',0,1,1,256,0,0,2,0,0,0);
             INSERT INTO Layer VALUES(2,'folder',0,1,1,256,0,0,3,0,0,0);
             INSERT INTO Layer VALUES(3,'ink',1,0,1,256,0,0,0,0,0,0);",
        )?;
        c.execute("UPDATE Layer SET LayerNextIndex=?1 WHERE MainId=3", [next])?;
        let db = c.snapshot()?;
        let mut out = b"CSFCHUNK".to_vec();
        out.extend_from_slice(&(db.len() as u64 + 56).to_be_bytes());
        out.extend_from_slice(&24u64.to_be_bytes());
        out.extend_from_slice(b"CHNKSQLi");
        out.extend_from_slice(&(db.len() as u64).to_be_bytes());
        out.extend_from_slice(&db);
        out.extend_from_slice(b"CHNKFoot");
        out.extend_from_slice(&0u64.to_be_bytes());
        Ok(out.into())
    }

    #[test]
    fn layer_order_and_edited_copy() -> Result<()> {
        let original = Document::parse(document(0)?)?;
        assert_eq!(original.size, [4, 3]);
        assert_eq!(original.roots, [1]);
        assert_eq!(original.layers[1].children, [0]);
        assert_eq!(original.layers[0].parent, Some(1));
        let saved = original.edit(
            &[
                (3, "name".into(), "linework".into()),
                (3, "opacity".into(), "120".into()),
            ],
            None,
        )?;
        let edited = Document::parse(saved.into())?;
        assert_eq!(edited.layers[0].name, "linework");
        assert_eq!(edited.layers[0].opacity, 120);
        assert_eq!(original.layers[0].name, "ink");
        assert!(Document::parse(document(3)?).is_err());
        Ok(())
    }
}
