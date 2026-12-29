// SPDX-License-Identifier: MPL-2.0
//! DirectX .x 0302/0303. Token IDs and matrix/key conventions follow
//! CXMeshFileLoader.cpp from the same pinned Irrlicht tree.
use super::*;
mod clips;
use anyhow::bail;
pub use clips::{DirectXAsset, DirectXClip};
#[derive(Clone, Copy, Debug, PartialEq)]
enum Token<'a> {
    Word(&'a [u8]),
    Number(f64),
    Open,
    Close,
    Other,
}
use Token::*;

// MSZIP resets the Huffman tables for each block but retains the
// preceding 32 KiB of output as the next block's history.
fn expand(bytes: &[u8]) -> Result<std::borrow::Cow<'_, [u8]>> {
    use miniz_oxide::inflate::{
        TINFLStatus,
        core::{
            DecompressorOxide, decompress, inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
        },
    };
    let format = match bytes.get(8..12) {
        Some(b"bzip") => b"bin ",
        Some(b"tzip") => b"txt ",
        _ => return Ok(bytes.into()),
    };
    let mut r = Reader(bytes.get(16..).context("short compressed X header")?);
    let size = r.int()?;
    ensure!((17..=64 << 20).contains(&size), "compressed X size");
    let mut out = vec![0; size];
    out[..16].copy_from_slice(&bytes[..16]);
    out[8..12].copy_from_slice(format);
    let mut pos = 0;
    while !r.0.is_empty() {
        let raw = r.short()? as usize;
        let n = r.short()? as usize;
        let chunk = r
            .take(n)?
            .strip_prefix(b"CK")
            .context("X MSZIP signature")?;
        ensure!(
            (1..=32768).contains(&raw) && pos + raw <= size - 16,
            "X MSZIP block size"
        );
        let mut inflate = |block: &[u8]| {
            decompress(
                &mut DecompressorOxide::new(),
                block,
                &mut out[16..16 + pos + raw],
                pos,
                TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
            )
        };
        let (mut status, mut used, mut written) = inflate(chunk);
        let mut expected = chunk.len();
        // Some X exporters omit NLEN on a final stored DEFLATE block.
        // Only retry when the failed LEN/NLEN read identifies the exact
        // remaining input and output. Revalidate the entire block, including
        // BFINAL and the previously decoded history, through the same inflater.
        if status == TINFLStatus::Failed && used >= 4 && used <= chunk.len() && written < raw {
            let len = u16::from_le_bytes([chunk[used - 4], chunk[used - 3]]);
            if usize::from(len) == raw - written && usize::from(len) == chunk.len() - (used - 2) {
                let mut full = chunk.to_vec();
                full.splice(used - 2..used - 2, (!len).to_le_bytes());
                expected = full.len();
                (status, used, written) = inflate(&full);
            }
        }
        ensure!(
            status == TINFLStatus::Done && written == raw && used == expected,
            "invalid X MSZIP block {status:?} ({used}/{expected}, {written}/{raw})"
        );
        pos += raw;
    }
    ensure!(pos + 16 == size, "truncated compressed X");
    Ok(out.into())
}

fn lex(bytes: &[u8]) -> Result<Vec<Token<'_>>> {
    ensure!(
        bytes.len() >= 16 && matches!(&bytes[4..8], b"0302" | b"0303"),
        "invalid X header"
    );
    let wide = match &bytes[12..16] {
        b"0032" => false,
        b"0064" => true,
        _ => bail!("X number width"),
    };
    let mut r = Reader(&bytes[16..]);
    let mut tokens = Vec::new();
    const MAX: usize = 2_000_000;
    match &bytes[8..12] {
        b"txt " => {
            while !r.0.is_empty() {
                ensure!(tokens.len() < MAX, "X token budget");
                if r.0.starts_with(b"//") || r.0[0] == b'#' {
                    let n = r.0.iter().position(|&c| c == b'\n').unwrap_or(r.0.len());
                    r.take(n)?;
                    continue;
                }
                let t = match r.0[0] {
                    b'{' => {
                        r.byte()?;
                        Open
                    }
                    b'}' => {
                        r.byte()?;
                        Close
                    }
                    b'"' => {
                        r.byte()?;
                        let n =
                            r.0.iter()
                                .position(|&c| c == b'"')
                                .context("unterminated X name")?;
                        let word = r.take(n)?;
                        r.byte()?;
                        Word(word)
                    }
                    c if c.is_ascii_whitespace() || b",;".contains(&c) => {
                        r.byte()?;
                        continue;
                    }
                    _ => {
                        let n =
                            r.0.iter()
                                .position(|c| c.is_ascii_whitespace() || b"{},;\"".contains(c))
                                .unwrap_or(r.0.len());
                        Word(r.take(n)?)
                    }
                };
                tokens.push(t);
            }
        }
        b"bin " => {
            while !r.0.is_empty() {
                ensure!(tokens.len() < MAX, "X token budget");
                let tag = r.short()?;
                let t = match tag {
                    1 | 2 => {
                        let n = r.int()?;
                        let name = r.take(n)?;
                        if tag == 2 {
                            r.take(2)?;
                        }
                        Word(name.strip_suffix(&[0]).unwrap_or(name))
                    }
                    3 => Number(r.int()? as f64),
                    5 => {
                        r.take(16)?;
                        Other
                    }
                    6 | 7 => {
                        let n = r.int()?;
                        ensure!(n <= MAX - tokens.len(), "X list size");
                        for _ in 0..n {
                            tokens.push(Number(if tag == 6 {
                                r.int()? as f64
                            } else if wide {
                                f64::from_le_bytes(r.take(8)?.try_into()?)
                            } else {
                                f64::from(r.f()?)
                            }));
                        }
                        continue;
                    }
                    10 => Open,
                    11 => Close,
                    19 | 20 => continue,
                    31 => Word(b"template"),
                    12..=18 | 40..=52 => Other,
                    _ => bail!("invalid X token {tag}"),
                };
                tokens.push(t);
            }
        }
        _ => bail!("unsupported X stream encoding"),
    }
    Ok(tokens)
}
struct Stream<'a, 'b>(&'a [Token<'b>]);
impl<'b> Stream<'_, 'b> {
    fn take(&mut self) -> Result<Token<'b>> {
        let (t, tail) = self.0.split_first().context("short X stream")?;
        self.0 = tail;
        Ok(*t)
    }
    fn word(&mut self) -> Result<&'b [u8]> {
        let Word(s) = self.take()? else {
            bail!("X identifier expected")
        };
        ensure!(s.len() <= 1024, "X identifier too long");
        Ok(s)
    }
    fn closed(&mut self) -> bool {
        if self.0.first() == Some(&Close) {
            self.0 = &self.0[1..];
            true
        } else {
            false
        }
    }
    fn open(&mut self) -> Result<Option<&'b [u8]>> {
        let name = if self.0.first() == Some(&Open) {
            None
        } else {
            Some(self.word()?)
        };
        ensure!(self.take()? == Open, "X opening brace expected");
        Ok(name)
    }
    fn skip(&mut self) -> Result<()> {
        let mut n = 1;
        while n > 0 {
            match self.take()? {
                Open => n += 1,
                Close => n -= 1,
                _ => {}
            }
        }
        Ok(())
    }
    fn number(&mut self) -> Result<f64> {
        let n = match self.take()? {
            Number(n) => n,
            Word(s) if s.len() <= 64 => std::str::from_utf8(s)?.parse::<f64>()?,
            _ => bail!("expected X number"),
        };
        ensure!((n as f32).is_finite(), "invalid X number");
        Ok(n)
    }
    fn index(&mut self) -> Result<usize> {
        let n = self.number()?;
        ensure!(
            (0.0..=1_000_000.).contains(&n) && n.fract() == 0.,
            "invalid X index"
        );
        Ok(n as usize)
    }
    fn f(&mut self) -> Result<f32> {
        Ok(self.number()? as f32)
    }
    fn v(&mut self) -> Result<Vec3> {
        Ok(Vec3::new(self.f()?, self.f()?, self.f()?))
    }
    fn matrix(&mut self) -> Result<Mat4> {
        let mut a = [0.; 16];
        for x in &mut a {
            *x = self.f()?;
        }
        // X row-vector matrices become column-vector matrices in glam.
        let m = Mat4::from_cols_array(&a);
        ensure!(m.inverse().is_finite(), "singular X matrix");
        Ok(m)
    }
}
fn named(b: &mut Builder, name: &[u8]) -> Result<usize> {
    let name = String::from_utf8_lossy(name);
    if !name.is_empty()
        && let Some(i) = b.joints.iter().position(|j| j.name == name)
    {
        return Ok(i);
    }
    b.joint(name.into_owned(), None)
}
pub(super) fn parse(bytes: &[u8], b: &mut Builder) -> Result<()> {
    let bytes = expand(bytes)?;
    let tokens = lex(&bytes)?;
    block(&mut Stream(&tokens), b, None, 0)
}
fn block(r: &mut Stream, b: &mut Builder, parent: Option<usize>, depth: usize) -> Result<()> {
    ensure!(depth < 64, "X frame depth");
    while !r.0.is_empty() {
        if depth > 0 && r.closed() {
            return Ok(());
        }
        let ty = r.word()?;
        let name = r.open()?.unwrap_or_default();
        match ty {
            b"Frame" => {
                let id = named(b, name)?;
                b.joints[id].parent = parent;
                block(r, b, Some(id), depth + 1)?;
            }
            b"FrameTransformMatrix" => {
                b.joints[parent.context("orphan X transform")?].bind = r.matrix()?;
                ensure!(r.closed(), "X transform terminator");
            }
            b"Mesh" => mesh(r, b, parent)?,
            b"AnimationSet" => block(r, b, parent, depth + 1)?,
            b"Animation" => animation(r, b)?,
            _ => r.skip()?,
        }
    }
    ensure!(depth == 0, "unclosed X frame");
    Ok(())
}
fn mesh(r: &mut Stream, b: &mut Builder, parent: Option<usize>) -> Result<()> {
    let n = r.index()?;
    let base = b.vertices.len();
    ensure!(n <= LIMIT - base, "X vertex limit");
    for _ in 0..n {
        b.vertex(r.v()?, [0.; 2])?;
    }
    let mut faces = Vec::new();
    let start = b.triangles.len();
    for _ in 0..r.index()? {
        let size = r.index()?;
        ensure!((3..=65538).contains(&size), "X polygon size");
        faces.push(size - 2);
        let a = base + r.index()?;
        let mut prev = base + r.index()?;
        for _ in 2..size {
            let next = base + r.index()?;
            b.face([a, prev, next])?;
            prev = next;
        }
    }
    b.x_materials.resize(b.triangles.len(), None);
    let mut skinned = false;
    while !r.closed() {
        let ty = r.word()?;
        r.open()?;
        match ty {
            b"MeshMaterialList" => {
                let base = b.x_textures.len();
                let count = r.index()?;
                let indices = r.index()?;
                ensure!(
                    base + count <= 65536 && (indices == faces.len() || indices <= 1),
                    "X material count"
                );
                let mut tri = start;
                let mut index = 0;
                for (i, &n) in faces.iter().enumerate() {
                    if i < indices {
                        index = r.index()?;
                    }
                    if index < count {
                        b.x_materials[tri..tri + n].fill(Some(base + index));
                    }
                    tri += n;
                }
                if faces.is_empty() && indices == 1 {
                    r.index()?;
                }
                while !r.closed() {
                    let body = r.0;
                    if body.first() != Some(&Open) {
                        r.word()?;
                    }
                    r.open()?;
                    r.skip()?;
                    let name = body[..body.len() - r.0.len()]
                        .windows(4)
                        .find_map(|w| match w {
                            [Word(b"TextureFilename"), Open, Word(name), _]
                            | [Word(b"TextureFilename"), Word(_), Open, Word(name)] => {
                                Some(String::from_utf8_lossy(name).into_owned())
                            }
                            _ => None,
                        });
                    b.x_textures.push(name);
                }
                // External references may supply fewer inline materials.
                b.x_textures.resize(base + count, None);
                continue;
            }
            b"MeshTextureCoords" => {
                ensure!(r.index()? == n, "X UV count");
                for uv in &mut b.uv[base..] {
                    *uv = [r.f()?, r.f()?];
                }
            }
            b"SkinWeights" => {
                skinned = true;
                let j = named(b, r.word()?)?;
                let count = r.index()?;
                ensure!(count <= n, "X weights count");
                let mut ids = Vec::with_capacity(count);
                for _ in 0..count {
                    ids.push(base + r.index()?);
                }
                for id in ids {
                    b.influence(id, j, r.f()?)?;
                }
                let m = r.matrix()?;
                if m != Mat4::IDENTITY {
                    if let Some(old) = b.offsets.insert(j, m) {
                        ensure!(old.abs_diff_eq(m, 1e-4), "conflicting X offsets");
                    }
                }
            }
            _ => {
                r.skip()?;
                continue;
            }
        }
        ensure!(r.closed(), "X mesh block terminator");
    }
    if !skinned && let Some(j) = parent {
        b.rigid.push((base..base + n, j));
    }
    Ok(())
}
fn animation(r: &mut Stream, b: &mut Builder) -> Result<()> {
    let mut id = None;
    let (mut positions, mut angles, mut scales) = (vec![], vec![], vec![]);
    while !r.closed() {
        if r.0.first() == Some(&Open) {
            r.take()?;
            id = Some(named(b, r.word()?)?);
            ensure!(r.closed(), "X animation reference");
            continue;
        }
        let ty = r.word()?;
        let target = r.open()?;
        if ty == b"Frame" {
            id = Some(named(b, target.context("unnamed X animation frame")?)?);
            r.skip()?;
            continue;
        }
        if ty != b"AnimationKey" {
            r.skip()?;
            continue;
        }
        let channel = r.index()?;
        for _ in 0..r.index()? {
            let t = b.time(r.index()?)?;
            let components = r.index()?;
            match (channel, components) {
                (0, 4) => angles.push((t, quaternion(r.f()?, r.v()?)?)),
                (1, 3) => scales.push((t, r.v()?)),
                (2, 3) => positions.push((t, r.v()?)),
                (3 | 4, 16) => {
                    let (s, q, p) = r.matrix()?.to_scale_rotation_translation();
                    positions.push((t, p));
                    angles.push((t, q.normalize()));
                    scales.push((t, s));
                }
                _ => bail!("invalid X animation key"),
            }
        }
        ensure!(r.closed(), "X key terminator");
    }
    let j = &mut b.joints[id.context("missing X animation target")?];
    j.positions.extend(positions);
    j.angles.extend(angles);
    j.scales.extend(scales);
    Ok(())
}

#[cfg(test)]
#[test]
fn mszip_short_final_stored_header_requires_matching_lengths_and_end() {
    let make = |deflate: &[u8]| {
        let mut b = b"xof 0303tzip0032".to_vec();
        b.extend(21u32.to_le_bytes());
        b.extend(5u16.to_le_bytes());
        b.extend(((deflate.len() + 2) as u16).to_le_bytes());
        b.extend(b"CK");
        b.extend(deflate);
        b
    };
    for packed in [
        b"\x01\x05\x00hello".as_slice(),
        b"\x01\x05\x00\xfa\xffhello",
    ] {
        assert_eq!(&expand(&make(packed)).unwrap()[16..], b"hello");
    }
    for bad in [
        b"\x00\x05\x00hello".as_slice(),
        b"\x01\x04\x00hello",
        b"\x01\x05\x00hell",
        b"\x01\x05\x00\x00\x00hello",
    ] {
        assert!(expand(&make(bad)).is_err());
    }
}
