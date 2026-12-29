// SPDX-License-Identifier: MPL-2.0
//! Isolated CLIP writes. Layout follows clipencode.cpp and clipwrite.cpp at
//! the revision in the parent module. The source is never edited in place.
use super::*;
use sqlite::{params,Value};
use std::{borrow::Cow, io::Write};

pub type Pixels = ([u32; 2], Arc<[u8]>);
pub enum Change {
    Pixels(i64, Pixels),
    Add {
        template: i64,
        name: String,
        pixels: Option<Pixels>,
        after: i64,
        parent: i64,
    },
    Delete(i64),
    DropThumbnail(i64),
    Resize([u32; 2], f64),
}

fn marker(buf: &mut Vec<u8>, name: &str) {
    buf.extend((name.len() as u32).to_be_bytes());
    buf.extend(name.encode_utf16().flat_map(u16::to_be_bytes));
}

fn encode(
    attr: &mut [u8],
    pixels: Option<&Pixels>,
    check: &dyn Fn() -> Result<()>,
) -> Result<Vec<u8>> {
    let p = plane(attr, None)?;
    let [w, h] = p.size;
    let [bw, bh] = p.block;
    let area = tile_area(p.block)?;
    let count = u32::try_from(u64::from(p.cols) * u64::from(p.rows))?;
    ensure!(
        p.channels == 4 && p.cols == w.div_ceil(bw) && p.rows == h.div_ceil(bh),
        "CLIP requires a consistent RGBA tile grid"
    );
    let len = rgba_len(w, h)?;
    if let Some((size, rgba)) = pixels {
        ensure!(
            *size == p.size && rgba.len() == len,
            "CLIP pixel size differs from full mip"
        );
    }
    let at = 160 + 4 * word(attr, 152)? as usize;
    ensure!(
        count <= 65536 && word(attr, at + 26)? == count,
        "CLIP block count"
    );
    slice(attr, at + 34, count as usize * 4)?;
    let mut payload = Vec::new();
    let mut raw = vec![0u8; 5 * area];
    for index in 0..count {
        check()?;
        let start = payload.len();
        let mut any = false;
        if let Some((_, rgba)) = pixels {
            raw.fill(0);
            let left = index % p.cols * bw;
            let top = index / p.cols * bh;
            for y in 0..(h - top).min(bh) {
                let row = ((top + y) as usize * w as usize + left as usize) * 4;
                for x in 0..(w - left).min(bw) as usize {
                    let src = &rgba[row + x * 4..row + x * 4 + 4];
                    let offset = y as usize * bw as usize + x;
                    let color = area + offset * 4;
                    raw[color..color + 4].copy_from_slice(&[src[2], src[1], src[0], src[3]]);
                    raw[offset] = src[3];
                    any |= src[3] != 0;
                }
            }
        }
        payload.extend([0; 4]);
        marker(&mut payload, "BlockDataBeginChunk");
        for n in [index, raw.len() as u32, bw, bh, u32::from(any)] {
            payload.extend(n.to_be_bytes());
        }
        if any {
            let mut stream =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
            stream.write_all(&raw)?;
            let compressed = stream.finish()?;
            let n = compressed.len() as u32;
            payload.extend((n + 4).to_be_bytes());
            payload.extend(n.to_le_bytes());
            payload.extend(compressed);
        }
        marker(&mut payload, "BlockDataEndChunk");
        ensure!(payload.len() <= 256 << 20, "CLIP payload limit");
        let n = ((payload.len() - start) as u32).to_be_bytes();
        payload[start..start + 4].copy_from_slice(&n);
        let pos = at + 34 + index as usize * 4;
        attr[pos..pos + 4].copy_from_slice(&n);
    }
    for (name, value) in [("BlockStatus", 1u32), ("BlockCheckSum", 0)] {
        marker(&mut payload, name);
        for n in [12, count, 4] {
            payload.extend(n.to_be_bytes());
        }
        for _ in 0..count {
            payload.extend(value.to_be_bytes());
        }
    }
    Ok(payload)
}

fn columns(db: &Connection, table: &str) -> Result<Vec<String>> {
    let mut q = db.prepare("SELECT name FROM pragma_table_info(?1) WHERE name != '_PW_ID'")?;
    let names = q
        .query_map([table], |r| r.get::<_, String>(0))?
        .collect::<sqlite::Result<Vec<_>>>()?;
    ensure!(!names.is_empty() && names.len() <= 512 && names.iter().all(|k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')), "invalid CLIP table {table}");
    Ok(names)
}
fn id(db: &Connection, sql: &str, key: i64) -> Result<i64> {
    Ok(db
        .query_row(sql, [key], |r| r.get::<_, Option<i64>>(0))?
        .unwrap_or(0))
}
fn next_id(db: &Connection, table: &str) -> Result<i64> {
    let max: i64 = db.query_row(
        &format!("SELECT coalesce(max(MainId),0) FROM [{table}]"),
        [],
        |r| r.get(0),
    )?;
    let has: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='ElemScheme')",
        [],
        |r| r.get(0),
    )?;
    let mut current = max;
    if has {
        current = max.max(
            db.query_row(
                "SELECT MaxIndex FROM ElemScheme WHERE TableName=?1",
                [table],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0),
        );
    }
    let next = current.checked_add(1).context("CLIP id overflow")?;
    if has {
        db.execute(
            "UPDATE ElemScheme SET MaxIndex=?1 WHERE TableName=?2",
            params![next, table],
        )?;
    }
    Ok(next)
}

// Table names are internal constants. Column names are checked before quoting.
// INSERT SELECT preserves unknown columns and their original SQLite types.
fn copy(db: &Connection, table: &str, from: i64, changes: &[(&str, Value)]) -> Result<i64> {
    let new_id = next_id(db, table)?;
    let cols = columns(db, table)?;
    let mut names = vec![];
    let mut expr = vec![];
    let mut values = vec![];
    for k in cols {
        let field = format!("[{k}]");
        let change = if k == "MainId" {
            Some(Value::Integer(new_id))
        } else if table == "LayerThumbnail" && k.contains("NeedRefresh") {
            Some(Value::Integer(50))
        } else {
            changes
                .iter()
                .find(|(name, _)| *name == k.as_str())
                .map(|(_, v)| v.clone())
        };
        if let Some(value) = change {
            expr.push("?".to_string());
            values.push(value);
        } else {
            expr.push(field.clone());
        }
        names.push(field);
    }
    values.push(Value::Integer(from));
    let sql = format!(
        "INSERT INTO [{table}] ({}) SELECT {} FROM [{table}] WHERE MainId=?",
        names.join(","),
        expr.join(",")
    );
    ensure!(
        db.execute(&sql, values)? == 1,
        "CLIP template row missing"
    );
    Ok(new_id)
}
fn chain(db: &Connection, mip: i64) -> Result<Vec<(i64, i64)>> {
    let mut node = id(db, "SELECT BaseMipmapInfo FROM Mipmap WHERE MainId=?", mip)?;
    let mut rows = vec![];
    while node != 0 {
        ensure!(
            rows.len() < 64 && !rows.iter().any(|&(n, _)| n == node),
            "CLIP mip cycle or depth"
        );
        let (off, next): (i64, i64) = db.query_row(
            "SELECT Offscreen,coalesce(NextIndex,0) FROM MipmapInfo WHERE MainId=?",
            [node],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        rows.push((node, off));
        node = next;
    }
    ensure!(!rows.is_empty(), "CLIP empty mip chain");
    Ok(rows)
}

struct Writer<'a> {
    db: Connection,
    chunks: BTreeMap<String, Cow<'a, [u8]>>,
    seed: u64,
    check: &'a dyn Fn() -> Result<()>,
}
impl Writer<'_> {
    fn external(&self, off: i64) -> Result<String> {
        let key: String = self.db.query_row(
            "SELECT CAST(BlockData AS TEXT) FROM Offscreen WHERE MainId=?",
            [off],
            |r| r.get(0),
        )?;
        ensure!(key.len() == 40, "invalid CLIP external key");
        Ok(key)
    }
    fn allocate_key(&mut self) -> Result<Vec<u8>> {
        // Zero is a fixed point of xorshift. A saved seed may also repeat
        // the key of a plane that was already written during a previous edit.
        if self.seed == 0 {
            self.seed = 1;
        }
        for _ in 0..64 {
            (self.check)()?;
            let mut key = b"extrnlid".to_vec();
            for _ in 0..32 {
                self.seed ^= self.seed << 13;
                self.seed ^= self.seed >> 7;
                self.seed ^= self.seed << 17;
                key.push(b"0123456789ABCDEF"[((self.seed >> 28) & 15) as usize]);
            }
            let duplicate: bool = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM Offscreen WHERE CAST(BlockData AS BLOB)=?1)",
                [&key],
                |r| r.get(0),
            )?;
            if !duplicate && !self.chunks.contains_key(std::str::from_utf8(&key)?) {
                return Ok(key);
            }
        }
        bail!("CLIP external key retries exhausted")
    }
    fn duplicate_plane(&mut self, off: i64, layer: i64) -> Result<i64> {
        let key = self.allocate_key()?;
        copy(
            &self.db,
            "Offscreen",
            off,
            &[("BlockData", Value::Blob(key)), ("LayerId", layer.into())],
        )
    }
    fn pixels(&mut self, off: i64, pixels: Option<&Pixels>) -> Result<()> {
        let mut attr: Vec<u8> = self.db.query_row(
            "SELECT Attribute FROM Offscreen WHERE MainId=?",
            [off],
            |r| r.get(0),
        )?;
        let payload = encode(&mut attr, pixels, self.check)?;
        let key = self.external(off)?;
        self.db.execute(
            "UPDATE Offscreen SET Attribute=?1 WHERE MainId=?2",
            params![attr, off],
        )?;
        self.chunks.insert(key, Cow::Owned(payload));
        Ok(())
    }
    fn thumbnail(&mut self, layer: i64, delete: bool) -> Result<bool> {
        let thumb = id(
            &self.db,
            "SELECT LayerRenderThumbnail FROM Layer WHERE MainId=?",
            layer,
        )?;
        if thumb == 0 {
            return Ok(false);
        }
        self.edit_thumbnail(thumb, delete)?;
        Ok(true)
    }
    fn edit_thumbnail(&mut self, thumb: i64, delete: bool) -> Result<()> {
        let refs = self.thumbnail_refs(thumb)?;
        ensure!(refs == 1, "shared CLIP thumbnail");
        let off = id(
            &self.db,
            "SELECT ThumbnailOffscreen FROM LayerThumbnail WHERE MainId=?",
            thumb,
        )?;
        if off != 0 {
            self.detach_chunk(off)?;
        }
        if delete {
            self.db
                .execute("DELETE FROM LayerThumbnail WHERE MainId=?", [thumb])?;
            if off != 0 {
                self.db
                    .execute("DELETE FROM Offscreen WHERE MainId=?", [off])?;
            }
        } else {
            for k in columns(&self.db, "LayerThumbnail")?
                .iter()
                .filter(|k| k.contains("NeedRefresh"))
            {
                self.db.execute(
                    &format!("UPDATE LayerThumbnail SET [{k}]=50 WHERE MainId=?"),
                    [thumb],
                )?;
            }
        }
        Ok(())
    }
    fn has_mask_thumbnail(&self) -> Result<bool> {
        Ok(columns(&self.db, "Layer")?
            .iter()
            .any(|k| k == "LayerLayerMaskThumbnail"))
    }
    fn thumbnail_refs(&self, thumb: i64) -> Result<i64> {
        let render = id(
            &self.db,
            "SELECT count(*) FROM Layer WHERE LayerRenderThumbnail=?",
            thumb,
        )?;
        if !self.has_mask_thumbnail()? {
            return Ok(render);
        }
        Ok(render
            + id(
                &self.db,
                "SELECT count(*) FROM Layer WHERE LayerLayerMaskThumbnail=?",
                thumb,
            )?)
    }
    fn detach_chunk(&mut self, off: i64) -> Result<()> {
        let refs = id(
            &self.db,
            "SELECT (SELECT count(*) FROM LayerThumbnail WHERE ThumbnailOffscreen=?1) + (SELECT count(*) FROM MipmapInfo WHERE Offscreen=?1)",
            off,
        )?;
        ensure!(refs == 1, "shared CLIP offscreen");
        let key = self.external(off)?;
        let shared:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM Offscreen WHERE CAST(BlockData AS BLOB)=?1 AND MainId<>?2)", params![key.as_bytes(),off],|r|r.get(0))?;
        ensure!(!shared, "shared CLIP tile data");
        self.chunks.remove(&key);
        Ok(())
    }
    fn remove(&mut self, layer: i64) -> Result<()> {
        let next = id(
            &self.db,
            "SELECT LayerNextIndex FROM Layer WHERE MainId=? AND coalesce(LayerFirstChildIndex,0)=0",
            layer,
        )?;
        let render = id(
            &self.db,
            "SELECT LayerRenderMipmap FROM Layer WHERE MainId=?",
            layer,
        )?;
        let mask = id(
            &self.db,
            "SELECT LayerLayerMaskMipmap FROM Layer WHERE MainId=?",
            layer,
        )?;
        for mip in [render, mask] {
            if mip == 0 {
                continue;
            }
            ensure!(
                id(
                    &self.db,
                    "SELECT count(*) FROM Layer WHERE LayerRenderMipmap=?1 OR LayerLayerMaskMipmap=?1",
                    mip
                )? == 1,
                "shared CLIP mipmap"
            );
            for (node, off) in chain(&self.db, mip)? {
                self.detach_chunk(off)?;
                self.db
                    .execute("DELETE FROM MipmapInfo WHERE MainId=?", [node])?;
                self.db
                    .execute("DELETE FROM Offscreen WHERE MainId=?", [off])?;
            }
            self.db
                .execute("DELETE FROM Mipmap WHERE MainId=?", [mip])?;
        }
        self.thumbnail(layer, true)?;
        if self.has_mask_thumbnail()? {
            let thumb = id(
                &self.db,
                "SELECT LayerLayerMaskThumbnail FROM Layer WHERE MainId=?",
                layer,
            )?;
            if thumb != 0 {
                self.edit_thumbnail(thumb, true)?;
            }
        }
        let links = self.db.execute(
            "UPDATE Layer SET LayerNextIndex=?1 WHERE LayerNextIndex=?2",
            [next, layer],
        )? + self.db.execute(
            "UPDATE Layer SET LayerFirstChildIndex=?1 WHERE LayerFirstChildIndex=?2",
            [next, layer],
        )?;
        ensure!(links == 1, "CLIP layer not linked once");
        self.db
            .execute("DELETE FROM Layer WHERE MainId=?", [layer])?;
        self.db.execute("UPDATE Canvas SET CanvasCurrentLayer=coalesce(nullif(?,0),(SELECT LayerFirstChildIndex FROM Layer WHERE MainId=CanvasRootFolder)) WHERE CanvasCurrentLayer=?",[next,layer])?;
        Ok(())
    }
    fn add(
        &mut self,
        template: i64,
        name: String,
        pixels: Option<Pixels>,
        after: i64,
        parent: i64,
    ) -> Result<i64> {
        ensure!(name.len() <= 4096, "CLIP layer name");
        let source = id(
            &self.db,
            "SELECT LayerRenderMipmap FROM Layer WHERE MainId=? AND (LayerFolder & 1)=0 AND (LayerType & 4096)=0",
            template,
        )?;
        let thumbnail = id(
            &self.db,
            "SELECT LayerRenderThumbnail FROM Layer WHERE MainId=?",
            template,
        )?;
        let link = if after == 0 {
            "LayerFirstChildIndex"
        } else {
            "LayerNextIndex"
        };
        let prev = if after == 0 { parent } else { after };
        let next = id(
            &self.db,
            &format!("SELECT {link} FROM Layer WHERE MainId=?"),
            prev,
        )?;
        let layer = copy(
            &self.db,
            "Layer",
            template,
            &[
                ("LayerName", name.into()),
                ("LayerFirstChildIndex", 0i64.into()),
                ("LayerNextIndex", next.into()),
                ("LayerLayerMaskMipmap", 0i64.into()),
                ("LayerLayerMaskThumbnail", 0i64.into()),
                ("LayerSelect", 0i64.into()),
                ("LayerVisibility", 1i64.into()),
                ("LightTableInfo", Value::Null),
            ],
        )?;
        let mut head = 0i64;
        let mut top = 0;
        let rows = chain(&self.db, source)?;
        for &(node, off) in rows.iter().rev() {
            (self.check)()?;
            top = self.duplicate_plane(off, layer)?;
            head = copy(
                &self.db,
                "MipmapInfo",
                node,
                &[
                    ("LayerId", layer.into()),
                    ("Offscreen", top.into()),
                    ("NextIndex", head.into()),
                ],
            )?;
        }
        let mip = copy(
            &self.db,
            "Mipmap",
            source,
            &[
                ("LayerId", layer.into()),
                ("BaseMipmapInfo", head.into()),
                ("MipmapCount", (rows.len() as i64).into()),
            ],
        )?;
        let thumb = if thumbnail != 0 {
            let old = id(
                &self.db,
                "SELECT ThumbnailOffscreen FROM LayerThumbnail WHERE MainId=?",
                thumbnail,
            )?;
            let off = self.duplicate_plane(old, layer)?;
            copy(
                &self.db,
                "LayerThumbnail",
                thumbnail,
                &[
                    ("LayerId", layer.into()),
                    ("ThumbnailOffscreen", off.into()),
                ],
            )?
        } else {
            0
        };
        self.db.execute(
            "UPDATE Layer SET LayerRenderMipmap=?,LayerRenderThumbnail=? WHERE MainId=?",
            [mip, thumb, layer],
        )?;
        self.db.execute(
            &format!("UPDATE Layer SET {link}=? WHERE MainId=?"),
            [layer, prev],
        )?;
        self.pixels(top, pixels.as_ref())?;
        Ok(layer)
    }

    fn resize(&mut self, size: [u32; 2], dpi: f64) -> Result<()> {
        let [w, h] = size;
        rgba_len(w, h)?;
        ensure!(
            w > 0 && h > 0 && w <= 65536 && h <= 65536 && dpi.is_finite(),
            "CLIP canvas dimensions"
        );
        ensure!(
            self.db.execute(
                "UPDATE Canvas SET CanvasWidth=?, CanvasHeight=?, CanvasUnit=0",
                [w, h]
            )? == 1,
            "CLIP canvas count"
        );
        if dpi > 0. {
            self.db
                .execute("UPDATE Canvas SET CanvasResolution=?", [dpi])?;
        }
        let mips = self
            .db
            .prepare("SELECT MainId FROM Mipmap LIMIT 16385")?
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<sqlite::Result<Vec<_>>>()?;
        ensure!(mips.len() <= 16384, "CLIP mipmap budget");
        for mip in mips {
            (self.check)()?;
            let mut rows = chain(&self.db, mip)?;
            let off = rows.first().context("missing CLIP mip")?.1;
            let attr: Vec<u8> = self.db.query_row(
                "SELECT Attribute FROM Offscreen WHERE MainId=?",
                [off],
                |r| r.get(0),
            )?;
            let [bw, bh] = plane(&attr, None)?.block;
            tile_area([bw, bh])?;
            let mut levels = vec![size];
            loop {
                let [x, y] = *levels.last().unwrap();
                levels.push([(x / 2).max(1), (y / 2).max(1)]);
                if x <= bw && y <= bh {
                    break;
                }
            }
            let layer = id(&self.db, "SELECT LayerId FROM Mipmap WHERE MainId=?", mip)?;
            while rows.len() > levels.len() {
                let (node, off) = rows.pop().unwrap();
                self.db
                    .execute("DELETE FROM MipmapInfo WHERE MainId=?", [node])?;
                self.db
                    .execute("DELETE FROM Offscreen WHERE MainId=?", [off])?;
            }
            while rows.len() < levels.len() {
                let &(node, off) = rows.last().unwrap();
                let new_off = self.duplicate_plane(off, layer)?;
                let new_node = copy(
                    &self.db,
                    "MipmapInfo",
                    node,
                    &[("Offscreen", new_off.into())],
                )?;
                rows.push((new_node, new_off));
            }
            for (i, &(node, off)) in rows.iter().enumerate() {
                let next = rows.get(i + 1).map_or(0, |r| r.0);
                self.db.execute(
                    "UPDATE MipmapInfo SET ThisScale=?,NextIndex=? WHERE MainId=?",
                    params![100. / (1u32 << i) as f64, next, node],
                )?;
                self.retarget(off, levels[i])?;
            }
            self.db.execute(
                "UPDATE Mipmap SET MipmapCount=? WHERE MainId=?",
                [levels.len() as i64, mip],
            )?;
        }
        let thumbs = self
            .db
            .prepare("SELECT ThumbnailOffscreen FROM LayerThumbnail LIMIT 16385")?
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<sqlite::Result<Vec<_>>>()?;
        ensure!(thumbs.len() <= 16384, "CLIP thumbnail budget");
        for off in thumbs {
            let attr: Vec<u8> = self.db.query_row(
                "SELECT Attribute FROM Offscreen WHERE MainId=?",
                [off],
                |r| r.get(0),
            )?;
            self.retarget(off, plane(&attr, None)?.size)?;
        }
        self.chunks.clear();
        Ok(())
    }

    fn retarget(&self, off: i64, [w, h]: [u32; 2]) -> Result<()> {
        let mut attr: Vec<u8> = self.db.query_row(
            "SELECT Attribute FROM Offscreen WHERE MainId=?",
            [off],
            |r| r.get(0),
        )?;
        let [bw, bh] = plane(&attr, None)?.block;
        tile_area([bw, bh])?;
        let at = 160 + word(&attr, 152)? as usize * 4;
        let cols = w.div_ceil(bw);
        let rows = h.div_ceil(bh);
        let count = cols.checked_mul(rows).context("CLIP grid overflow")?;
        ensure!((1..=65536).contains(&count), "CLIP grid size");
        slice(&attr, at, 34)?;
        attr.truncate(at + 34);
        for (offset, n) in [
            (12, 34 + 4 * count),
            (38, w),
            (42, h),
            (46, cols),
            (50, rows),
            (at + 26, count),
        ] {
            attr[offset..offset + 4].copy_from_slice(&n.to_be_bytes());
        }
        for _ in 0..count {
            attr.extend(104u32.to_be_bytes());
        }
        self.db.execute(
            "UPDATE Offscreen SET Attribute=? WHERE MainId=?",
            params![attr, off],
        )?;
        Ok(())
    }

    fn finish(mut self, doc: &Document) -> Result<Document> {
        let head_len = wide(&doc.source, 32)?;
        ensure!(
            slice(&doc.source, 24, 8)? == b"CHNKHead" && head_len >= 16,
            "CLIP header section"
        );
        let mut out = slice(&doc.source, 0, 40 + head_len)?.to_vec();
        let mut stale = self
            .db
            .prepare("SELECT ExternalID FROM ExternalChunk LIMIT 65537")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<sqlite::Result<std::collections::BTreeSet<_>>>()?;
        ensure!(
            stale.len() <= 65536 && self.chunks.len() <= 65536,
            "CLIP external count"
        );
        for (key, body) in self.chunks {
            (self.check)()?;
            ensure!(
                key.len() == 40 && out.len() + body.len() + 72 <= 256 << 20,
                "CLIP external size"
            );
            let sql = if stale.remove(&key) {
                "UPDATE ExternalChunk SET Offset=? WHERE ExternalID=?"
            } else {
                "INSERT INTO ExternalChunk(Offset,ExternalID) VALUES(?,?)"
            };
            ensure!(
                self.db.execute(sql, params![out.len() as i64, key])? == 1,
                "CLIP external id"
            );
            out.extend(b"CHNKExta");
            out.extend((56 + body.len() as u64).to_be_bytes());
            out.extend(40u64.to_be_bytes());
            out.extend(key.as_bytes());
            out.extend((body.len() as u64).to_be_bytes());
            out.extend(body.as_ref());
        }
        for key in stale {
            self.db
                .execute("DELETE FROM ExternalChunk WHERE ExternalID=?", [key])?;
        }
        let offset = out.len() as u64;
        out[48..56].copy_from_slice(&offset.to_be_bytes());
        self.db.execute_batch("COMMIT").context("commit CLIP edit")?;
        let bytes = self.db.snapshot().context("checkpoint CLIP edit")?;
        ensure!(
            bytes.len() <= 64 << 20 && out.len() + bytes.len() + 32 <= 256 << 20,
            "CLIP output limit"
        );
        out.extend(b"CHNKSQLi");
        out.extend((bytes.len() as u64).to_be_bytes());
        out.extend_from_slice(&bytes);
        out.extend(b"CHNKFoot");
        out.extend(0u64.to_be_bytes());
        let len = out.len() as u64;
        out[8..16].copy_from_slice(&len.to_be_bytes());
        Document::parse(out.into())
    }
}

impl Document {
    /// A worker owns the private database and publishes only a fully reparsed copy.
    pub fn change(
        &self,
        change: Change,
        seed: u64,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<(Document, i64, u64)> {
        check()?;
        let db = self.editable()?;
        let mut chunks = BTreeMap::new();
        let mut pos = 24;
        while pos < self.db.start - 16 {
            let len = wide(&self.source, pos + 8)?;
            let start = pos + 16;
            match slice(&self.source, pos, 8)? {
                b"CHNKHead" if pos == 24 => {}
                b"CHNKExta" => {
                    let key = std::str::from_utf8(slice(&self.source, start + 8, 40)?)?.to_owned();
                    chunks.insert(
                        key,
                        Cow::Borrowed(slice(
                            &self.source,
                            start + 56,
                            wide(&self.source, start + 48)?,
                        )?),
                    );
                }
                _ => bail!("CLIP chunk order"),
            }
            pos = start + len;
        }
        ensure!(
            chunks.len() == self.external_count && self.db.end + 16 == self.source.len(),
            "CLIP noncanonical layout"
        );
        // Keep the linked layer, mip and chunk updates in one transaction.
        db.execute_batch("BEGIN IMMEDIATE").context("begin CLIP edit")?;
        let mut writer = Writer {
            db,
            chunks,
            seed,
            check,
        };
        let result = match change {
            Change::Pixels(layer, pixels) => {
                let mip = id(
                    &writer.db,
                    "SELECT LayerRenderMipmap FROM Layer WHERE MainId=?",
                    layer,
                )?;
                writer.pixels(chain(&writer.db, mip)?[0].1, Some(&pixels))?;
                writer.thumbnail(layer, false)?;
                1
            }
            Change::DropThumbnail(layer) => i64::from(writer.thumbnail(layer, false)?),
            Change::Delete(layer) => {
                ensure!(layer != self.root && layer != 0, "CLIP cannot remove root");
                writer.remove(layer)?;
                1
            }
            Change::Add {
                template,
                name,
                pixels,
                after,
                parent,
            } => {
                let parent = if parent == 0 { self.root } else { parent };
                let children = if parent == self.root {
                    &self.roots
                } else {
                    &self
                        .layers
                        .iter()
                        .find(|l| l.id == parent && l.folder & 1 != 0)
                        .context("CLIP parent folder")?
                        .children
                };
                let after = if after < 0 {
                    children.last().map_or(0, |&i| self.layers[i].id)
                } else {
                    after
                };
                ensure!(
                    after == 0 || children.iter().any(|&i| self.layers[i].id == after),
                    "CLIP sibling belongs to another parent"
                );
                writer.add(template, name, pixels, after, parent).context("insert CLIP layer")?
            }
            Change::Resize(size, dpi) => {
                writer.resize(size, dpi).context("resize CLIP canvas")?;
                1
            }
        };
        let seed = writer.seed;
        Ok((writer.finish(self)?, result, seed))
    }
}

impl Document {
    /// Check the references used by the writer without opening any external file.
    pub fn problems(&self, check: &dyn Fn() -> Result<()>) -> Result<Vec<String>> {
        let db = database(&self.source[self.db.clone()], true)?;
        let mut errors = vec![];
        for (query, message) in [
            (
                "SELECT count(*) FROM Canvas WHERE CanvasCurrentLayer!=0 AND CanvasCurrentLayer NOT IN (SELECT MainId FROM Layer)",
                "CanvasCurrentLayer points at a deleted layer",
            ),
            (
                "SELECT count(*) FROM Offscreen WHERE typeof(BlockData)!='blob'",
                "Offscreen.BlockData must be stored as blob",
            ),
            (
                "SELECT count(*) FROM ExternalChunk WHERE typeof(ExternalID)!='text'",
                "ExternalChunk.ExternalID must be stored as text",
            ),
            (
                "SELECT count(*) FROM Layer WHERE LayerRenderThumbnail!=0 AND LayerRenderThumbnail NOT IN (SELECT MainId FROM LayerThumbnail)",
                "missing layer thumbnail",
            ),
            (
                "SELECT count(*) FROM LayerThumbnail WHERE ThumbnailOffscreen NOT IN (SELECT MainId FROM Offscreen)",
                "missing thumbnail offscreen",
            ),
            (
                "SELECT count(*) FROM MipmapInfo WHERE Offscreen NOT IN (SELECT MainId FROM Offscreen)",
                "missing mipmap offscreen",
            ),
        ] {
            if db.query_row(query, [], |r| r.get::<_, i64>(0))? != 0 {
                errors.push(message.to_owned());
            }
        }
        if columns(&db,"Layer")?.iter().any(|k|k=="LayerLayerMaskThumbnail") &&
            db.query_row("SELECT EXISTS(SELECT 1 FROM Layer WHERE LayerLayerMaskThumbnail!=0 AND LayerLayerMaskThumbnail NOT IN (SELECT MainId FROM LayerThumbnail))",[], |r|r.get::<_,bool>(0))? {
            errors.push("missing mask thumbnail".into());
        }
        for table in ["Offscreen", "Mipmap", "MipmapInfo", "LayerThumbnail"] {
            let sql = format!(
                "SELECT count(*) FROM [{table}] WHERE LayerId NOT IN (SELECT MainId FROM Layer)"
            );
            if db.query_row(&sql, [], |r| r.get::<_, i64>(0))? != 0 {
                errors.push(format!("{table} has orphan rows"));
            }
        }
        if db.query_row("SELECT count(*) FROM ExternalChunk", [], |r| {
            r.get::<_, i64>(0)
        })? != self.external_count as i64
        {
            errors.push("ExternalChunk count mismatch".into());
        }
        if db.query_row("SELECT count(*) FROM Layer", [], |r| r.get::<_, i64>(0))?
            != self.layers.len() as i64 + 1
        {
            errors.push("unreachable CLIP layer".into());
        }
        let mut stmt =
            db.prepare("SELECT MainId,LayerRenderMipmap FROM Layer WHERE LayerRenderMipmap!=0")?;
        let mut q = stmt.query([])?;
        while let Some(row) = q.next()? {
            check()?;
            let layer: i64 = row.get(0)?;
            let mip: i64 = row.get(1)?;
            match chain(&db, mip) {
                Ok(nodes)
                    if nodes.len() as i64
                        == id(&db, "SELECT MipmapCount FROM Mipmap WHERE MainId=?", mip)? => {}
                Ok(_) => errors.push(format!("Mipmap {mip} count mismatch")),
                Err(e) => errors.push(format!("Layer {layer} mip chain: {e}")),
            }
        }
        Ok(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Result<Document> {
        let c = Connection::open_in_memory()?;
        c.execute_batch("
        CREATE TABLE Canvas(CanvasWidth,CanvasHeight,CanvasRootFolder,CanvasCurrentLayer,CanvasUnit,CanvasResolution);
        INSERT INTO Canvas VALUES(4,3,1,2,0,300);
        CREATE TABLE Layer(MainId INTEGER PRIMARY KEY, LayerName, LayerType, LayerFolder, LayerVisibility,
          LayerOpacity, LayerComposite, LayerClip, LayerFirstChildIndex, LayerNextIndex,
          LayerRenderMipmap, LayerLayerMaskMipmap, LayerRenderThumbnail);
        INSERT INTO Layer VALUES(1,'root',0,1,1,256,0,0,2,0,0,0,0),(2,'ink',1,0,1,256,0,0,0,0,1,0,0);
        CREATE TABLE Mipmap(MainId, BaseMipmapInfo, LayerId, MipmapCount);
        INSERT INTO Mipmap VALUES(1,1,2,1);
        CREATE TABLE MipmapInfo(MainId, Offscreen, LayerId, NextIndex, ThisScale);
        INSERT INTO MipmapInfo VALUES(1,1,2,0,100);
        CREATE TABLE LayerThumbnail(MainId,ThumbnailOffscreen,LayerId);
        CREATE TABLE ExternalChunk(ExternalID, Offset);
        CREATE TABLE Offscreen(MainId, LayerId, Attribute, BlockData);")?;
        let mut a = vec![0; 16];
        marker(&mut a, "Parameter");
        a.resize(118, 0);
        marker(&mut a, "InitColor");
        a.resize(160, 0);
        marker(&mut a, "BlockSize");
        a.resize(198, 0);
        for (i, n) in [
            (0, 16u32),
            (4, 102),
            (8, 42),
            (12, 38),
            (38, 4),
            (42, 3),
            (46, 1),
            (50, 1),
            (62, 4),
            (66, 8),
            (94, 5),
            (98, 7),
            (182, 12),
            (186, 1),
            (190, 4),
            (194, 104),
        ] {
            a[i..i + 4].copy_from_slice(&n.to_be_bytes());
        }
        c.execute(
            "INSERT INTO Offscreen VALUES(1,2,?,?)",
            params![a, vec![b'X'; 40]],
        )?;
        let db = c.snapshot()?;
        let mut bytes = b"CSFCHUNK".to_vec();
        for n in [db.len() as u64 + 88, 24] {
            bytes.extend(n.to_be_bytes());
        }
        bytes.extend(b"CHNKHead");
        for n in [16u64, 0, 56] {
            bytes.extend(n.to_be_bytes());
        }
        bytes.extend(b"CHNKSQLi");
        bytes.extend((db.len() as u64).to_be_bytes());
        bytes.extend_from_slice(&db);
        bytes.extend(b"CHNKFoot");
        bytes.extend(0u64.to_be_bytes());
        Document::parse(bytes.into())
    }

    #[test]
    fn pass_through_clips_to_child_alpha_not_the_parent() -> Result<()> {
        let mut doc = fixture()?;
        let color = |rgba: [u8; 4]| {
            let mut layer = doc.layers[0].clone();
            let mut p = layer.image.as_ref().unwrap().as_ref().clone();
            p.fill = rgba;
            p.blocks.clear();
            layer.image = Some(Arc::new(p));
            layer
        };
        let background = color([20, 50, 70, 255]);
        let group = Layer {
            visible: true,
            opacity: 256,
            folder: 1,
            composite: 30,
            children: vec![1],
            ..Default::default()
        };
        let mut clipped = color([200, 120, 33, 255]);
        clipped.clipping = true;
        let empty = color([255, 0, 0, 0]);
        let filled = color([0, 128, 0, 255]);
        doc.roots = vec![0, 2, 3];
        doc.layers = vec![background, empty, group, clipped];
        assert_eq!(&doc.merged(&|| Ok(()))?.rgba[..4], &[20, 50, 70, 255]);
        doc.layers[1] = filled;
        assert_eq!(&doc.merged(&|| Ok(()))?.rgba[..4], &[200, 120, 33, 255]);
        Ok(())
    }

    #[test]
    fn zero_seed_and_replayed_keys_do_not_alias() -> Result<()> {
        let doc = fixture()?;
        let db = database(&doc.source[doc.db.clone()], false)?;
        let mut writer = Writer {
            db,
            chunks: BTreeMap::new(),
            seed: 0,
            check: &|| Ok(()),
        };
        let first = writer.duplicate_plane(1, 2)?;
        writer.seed = 0;
        let second = writer.duplicate_plane(1, 2)?;
        assert_ne!(writer.external(first)?, writer.external(second)?);
        writer.db.execute_batch(
            "ALTER TABLE Layer ADD COLUMN LayerLayerMaskThumbnail INTEGER;
            UPDATE Layer SET LayerLayerMaskThumbnail=3 WHERE MainId=2;",
        )?;
        writer
            .db
            .execute("INSERT INTO LayerThumbnail VALUES(3,?,2)", [first])?;
        writer
            .db
            .execute("DELETE FROM Offscreen WHERE MainId=?", [second])?;
        writer.remove(2)?;
        assert_eq!(
            id(
                &writer.db,
                "SELECT count(*) FROM LayerThumbnail WHERE MainId=?",
                3
            )?,
            0
        );
        assert_eq!(
            id(
                &writer.db,
                "SELECT count(*) FROM Offscreen WHERE MainId=?",
                first
            )?,
            0
        );
        Ok(())
    }

    #[test]
    fn writer_rebuilds_external_offsets_and_mip_chains() -> Result<()> {
        let doc = fixture()?;
        let check = || Ok(());
        let rgba: Arc<[u8]> = (0..48u8).collect::<Vec<_>>().into();
        let (painted, _, seed) =
            doc.change(Change::Pixels(2, ([4, 3], rgba.clone())), 23, &check)?;
        assert_eq!(
            painted.region(0, [0, 0, 4, 3], 0, &check)?.rgba.as_slice(),
            rgba.as_ref()
        );
        assert_eq!(doc.external_count, 0);
        let (added, new, seed) = painted.change(
            Change::Add {
                template: 2,
                name: "second".into(),
                pixels: None,
                after: -1,
                parent: 0,
            },
            seed,
            &check,
        )?;
        assert_eq!(added.external_count, 2);
        assert_eq!(added.layers[1].id, new);
        assert!(added.problems(&check)?.is_empty());
        let (removed, _, seed) = added.change(Change::Delete(2), seed, &check)?;
        assert_eq!(removed.layers[0].id, new);
        assert_eq!(removed.external_count, 1);
        let (large, _, seed) = removed.change(Change::Resize([513, 3], 144.), seed, &check)?;
        assert_eq!(large.size, [513, 3]);
        assert_eq!(large.external_count, 0);
        let mut bytes = vec![0; 513 * 3 * 4];
        bytes[513 * 4 * 3 - 4..].copy_from_slice(&[1, 2, 3, 4]);
        let (changed, _, _) =
            large.change(Change::Pixels(new, ([513, 3], bytes.into())), seed, &check)?;
        assert_eq!(
            changed.region(0, [512, 2, 1, 1], 0, &check)?.rgba,
            [1, 2, 3, 4]
        );
        assert!(changed.problems(&check)?.is_empty());
        assert!(changed.change(Change::Delete(1), seed, &check).is_err());
        Ok(())
    }
}
