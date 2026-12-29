// SPDX-License-Identifier: MPL-2.0
//! FHD Win64 font PAK policy. Convert indexed cells on the scenario worker.
//! Only the scoped font service owns registration, layout and rendering.
use super::*;
use crysirror_core::service::ClientStorage;
use crysirror_core::service::{
    FontInfo, FontJob, FontLibrary, FontLoadSource, FontLoadSpec, FontLoadState,
};
use crysirror_image::luca_cz::CzImage;
use crysirror_resource::{Archive, ArchiveFormat, luca_pak::LucaPak, read_all};
use crysirror_text::precomputed_font::writer::Writer;

// 0x339C70 selects the full-page size by language. History and
// ordinary dialogue retain their independent host strikes.
const DIALOGUE: u16 = 40;
const HISTORY: u16 = 35;

pub(super) struct Encoded {
    style: u8,
    page_size: u16,
    strikes: [Vec<u8>; 3],
}

// 0x2ED8D0 exposes five styles in the shared Japanese/English
// bank, and three separately indexed styles in the Chinese bank.
#[derive(Clone)]
pub(super) struct Source {
    pub info: Arc<dyn Archive>,
    pub dir: String,
    pub language: Language,
}
impl Source {
    pub(super) fn styles(&self) -> &'static [&'static str] {
        match self.language {
            Language::Japanese => &["ゴシック", "丸ゴシック", "太丸ゴシック", "明朝", "モダン"],
            Language::English => &["Gothic1", "Gothic2", "Gothic3", "Mincho", "Modern"],
            Language::SimplifiedChinese => &["黑体", "圆体", "明朝体"],
        }
    }
    pub(super) fn load(
        &self,
        storage: &dyn ClientStorage,
        style: u8,
        cx: &DecodeContext,
    ) -> Result<Encoded> {
        let (prefix, names): (&str, &[&str]) = match self.language {
            Language::SimplifiedChinese => ("FONTZC", &["GOTHIC1", "GOTHIC2", "MINCHO"]),
            _ => (
                "FONT",
                &["GOTHIC1", "GOTHIC2", "GOTHIC3", "MINCHO", "MODERN"],
            ),
        };
        let name = names.get(style as usize).context("unsupported LUCA font")?;
        let path = worker::resolve_asset(storage, cx, &self.dir, &format!("{prefix}_{name}.PAK"))?;
        let atlas = LucaPak.open(storage.open_read(&VfsPath::new(Mount::Asset, &path)?)?, cx)?;
        prepare(&*self.info, &*atlas, self.language, style, cx)
    }
}

// Keep all active strikes live until every replacement is registered.
pub(super) enum Switch {
    Reading(Task<Encoded>),
    Registering(Registration),
}
impl Switch {
    pub(super) fn begin(
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
        settings: &Settings,
    ) -> Result<Self> {
        let source = settings.fonts.clone().context("missing LUCA font source")?;
        let style = settings.style();
        let storage = host.storage(client)?;
        Ok(Self::Reading(pool.spawn(move |cancel| {
            source.load(
                &*storage,
                style,
                &DecodeContext::new(client).with_cancellation(cancel),
            )
        })?))
    }
    pub(super) fn poll(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
    ) -> Result<Option<Arc<Faces>>> {
        match self {
            Self::Reading(job) => {
                if let Some(strikes) = job.poll_owner()? {
                    *self = Self::Registering(Registration::begin(
                        host.font_library(client)?,
                        strikes,
                    )?);
                }
                Ok(None)
            }
            Self::Registering(job) => job.poll(),
        }
    }
}

fn prepare(
    info: &dyn Archive,
    sheet: &dyn Archive,
    language: Language,
    style: u8,
    cx: &DecodeContext,
) -> Result<Encoded> {
    let strike = |size: u16| -> Result<Vec<u8>> {
        cx.check_cancelled()?;
        let prefix = if language == Language::SimplifiedChinese {
            "zc_"
        } else {
            ""
        };
        let id = info
            .resolve(&format!("{prefix}info{size}"))
            .context("missing LUCA font size")?;
        ensure!(
            id / 1000 == if prefix.is_empty() { 0 } else { 1 },
            "LUCA font bank mismatch"
        );
        let table = read_all(&*info.open(id, cx)?, 512 << 10)?;
        // 0xED200 uses the INFO id plus 100 * (style + 1).
        let data = read_all(
            &*sheet.open(id + 100 * (u32::from(style) + 1), cx)?,
            8 << 20,
        )?;
        ensure!(
            data.starts_with(b"CZ2\0") && data.get(12) == Some(&8),
            "unexpected LUCA font texture"
        );
        let image = CzImage::decode(&data)?;
        encode(&table, &image, size, language, cx)
    };
    let page_size = if language == Language::English {
        44
    } else {
        46
    };
    Ok(Encoded {
        style,
        page_size,
        strikes: [strike(DIALOGUE)?, strike(HISTORY)?, strike(page_size)?],
    })
}

fn encode(
    table: &[u8],
    image: &CzImage,
    size: u16,
    language: Language,
    cx: &DecodeContext,
) -> Result<Vec<u8>> {
    // 0xEDA90 loads the first 65536-entry map and three signed metric
    // planes. The remaining 128 KiB of this profile is not a second face.
    let word = |at: usize| u16::from_le_bytes([table[at], table[at + 1]]);
    ensure!(
        table.len() >= 8 && size > 0 && size <= 64 && word(0) == size && word(2) == size + 1,
        "LUCA font cell header"
    );
    let columns = u32::from(word(4));
    let count = usize::from(word(6));
    let map = 8 + 3 * count;
    ensure!(
        columns == 100 && (1..=8192).contains(&count) && table.len() == map + 2 * 131072,
        "LUCA font table length"
    );
    let step = u32::from(size) + 1;
    let [width, height] = image.size();
    ensure!(
        width == (columns * step).next_multiple_of(64)
            && height == (count as u32).div_ceil(columns) * step,
        "LUCA font atlas geometry"
    );
    let mut writer = Writer::default();
    for code in 0..=u16::MAX {
        if code % 128 == 0 {
            cx.check_cancelled()?;
        }
        let mut id = word(map + 2 * usize::from(code));
        if code == 0xff0d && id == 0 {
            id = word(map + 2 * 0x2212)
        }
        if id == 0 && code != 32 {
            continue;
        }
        ensure!(usize::from(id) < count, "LUCA glyph outside texture");
        let character = char::from_u32(u32::from(code)).context("LUCA glyph surrogate")?;
        if code == 32 || code == 0x3000 {
            // 0xF6EC0 and 0x171BA0 advance spaces without drawing a cell.
            let advance = if code == 0x3000 {
                size
            } else if language == Language::English {
                size * 9 / 33
            } else {
                size * 15 / 35
            } as i16;
            writer.push(code, [0, 0], [0, 0, advance, 0, advance], &[])?;
            continue;
        }
        let metric = 8 + 3 * usize::from(id);
        let advance = match table[metric + 1] as i8 {
            0 => size,
            value if value > 0 => (value as u16).min(size + (4 * size + 17) / 35),
            _ => bail!("negative LUCA advance"),
        } as i16;
        let dy = i16::from(table[metric + 2] as i8);
        ensure!(dy.unsigned_abs() <= size, "LUCA vertical glyph offset");
        let id = u32::from(id);
        let cell = image.region(
            [(id % columns) * step, (id / columns) * step],
            [u32::from(size); 2],
        )?;
        writer.push_alpha_cell(character, &cell, [0, dy - size as i16], advance)?;
    }
    writer.finish()
}

// A restore candidate shares the live faces. Cancelling either VM cannot
// unpublish them until the last owner and any frozen render leases retire.
pub(super) struct Faces {
    pub style: u8,
    library: Arc<dyn FontLibrary>,
    info: [FontInfo; 3],
    page_size: u16,
}
impl Faces {
    pub(super) fn select(&self, spread: bool) -> (&str, u16) {
        if spread {
            (&self.info[2].alias, self.page_size)
        } else {
            (&self.info[0].alias, DIALOGUE)
        }
    }

    pub(super) fn history(&self) -> (&str, u16) {
        (&self.info[1].alias, HISTORY)
    }
}
impl Drop for Faces {
    fn drop(&mut self) {
        for face in &self.info {
            let _ = self.library.release_font(face.handle);
        }
    }
}

pub(super) struct Registration {
    page_size: u16,
    style: u8,
    library: Arc<dyn FontLibrary>,
    jobs: Vec<FontJob>,
    ready: Vec<FontInfo>,
}
impl Registration {
    pub(super) fn begin(library: Arc<dyn FontLibrary>, encoded: Encoded) -> Result<Self> {
        let Encoded {
            style,
            strikes,
            page_size,
        } = encoded;
        let mut pending = Self {
            page_size,
            style,
            library,
            jobs: vec![],
            ready: vec![],
        };
        for (bytes, pixel_size) in strikes.into_iter().zip([DIALOGUE, HISTORY, page_size]) {
            let job = pending.library.begin(FontLoadSpec {
                name: if style == 0 {
                    format!("luca-dialogue-{pixel_size}")
                } else {
                    format!("luca-dialogue-{pixel_size}-style-{style}")
                },
                source: FontLoadSource::PrecomputedBytes {
                    bytes: bytes.into(),
                    pixel_size,
                },
                face_index: 0,
            })?;
            pending.jobs.push(job);
        }
        Ok(pending)
    }
    pub(super) fn poll(&mut self) -> Result<Option<Arc<Faces>>> {
        while let Some(&job) = self.jobs.first() {
            match self.library.status(job)? {
                FontLoadState::Pending => return Ok(None),
                FontLoadState::Failed(reason) => bail!("LUCA font: {reason}"),
                FontLoadState::Ready(info) => {
                    ensure!(info.handle.owner == job.owner, "foreign LUCA font lease");
                    self.library.release_job(job)?;
                    self.jobs.remove(0);
                    self.ready.push(info);
                }
            }
        }
        let info = std::mem::take(&mut self.ready)
            .try_into()
            .map_err(|_| anyhow::anyhow!("missing LUCA face"))?;
        Ok(Some(Arc::new(Faces {
            page_size: self.page_size,
            style: self.style,
            library: self.library.clone(),
            info,
        })))
    }
}
impl Drop for Registration {
    fn drop(&mut self) {
        for &job in &self.jobs {
            if let Ok(FontLoadState::Ready(info)) = self.library.status(job) {
                let _ = self.library.release_font(info.handle);
            }
            let _ = self.library.release_job(job);
        }
        for face in &self.ready {
            let _ = self.library.release_font(face.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_text::precomputed_font::PrecomputedFont;

    const MAP: usize = 14;
    fn sample() -> Result<(Vec<u8>, CzImage)> {
        let mut table = vec![4, 0, 5, 0, 100, 0, 2, 0, 0, 0, 0, 0, 3, 255];
        table.resize(MAP + 2 * 131072, 0);
        for code in [65, 0x2212, 0x3000] {
            table[MAP + 2 * code] = 1;
        }
        // One row, two cells. The first opaque pixel follows the gutter.
        let mut data = vec![b'C', b'Z', b'0', 0, 18, 0, 0, 0];
        data.extend(512u16.to_le_bytes());
        data.extend(5u16.to_le_bytes());
        data.push(32);
        data.resize(18 + 512 * 5 * 4, 0);
        data[18 + 5 * 4 + 3] = 255;
        Ok((table, CzImage::decode(&data)?))
    }

    #[test]
    fn strike_import_keeps_spacing_offsets_and_minus_fallback() -> Result<()> {
        let (table, image) = sample()?;
        let cx = DecodeContext::new(ClientId(1));
        let bytes = encode(&table, &image, 4, Language::English, &cx)?;
        let font = PrecomputedFont::from_tft(&bytes, 4, &|| Ok(()))?;
        for ch in ['A', '\u{2212}', '\u{ff0d}'] {
            let id = font.glyph_id(ch).unwrap();
            let glyph = font.glyph(id)?;
            assert_eq!(glyph.size, [4, 4]);
            assert_eq!(glyph.bearing, [0, -5]);
            assert_eq!(glyph.advance, [3, 0]);
            assert_eq!(font.coverage(id)?[0], 64);
            assert_eq!(&font.coverage(id)?[1..], &[0; 15]);
        }
        for (ch, advance) in [(' ', 1), ('\u{3000}', 4)] {
            let id = font.glyph_id(ch).unwrap();
            assert_eq!(font.glyph(id)?.advance, [advance, 0]);
            assert!(font.coverage(id)?.is_empty());
        }
        assert!(font.glyph_id('B').is_none());
        Ok(())
    }

    #[test]
    fn invalid_or_cancelled_strikes_do_not_publish_partial_faces() -> Result<()> {
        let (mut table, image) = sample()?;
        let cx = DecodeContext::new(ClientId(1));
        let convert =
            |table: &[u8], cx: &DecodeContext| encode(table, &image, 4, Language::English, cx);
        assert!(convert(&table[..7], &cx).is_err());
        assert!(convert(&table[..table.len() - 1], &cx).is_err());
        for (index, value) in [
            (2, 4),
            (12, 255),
            (13, 5),
            (MAP + 2 * 65, 2),
            (MAP + 2 * 0xd800, 1),
        ] {
            let previous = std::mem::replace(&mut table[index], value);
            assert!(convert(&table, &cx).is_err());
            table[index] = previous;
        }
        let cancel = crysirror_tasks::Cancellation::default();
        cancel.cancel();
        assert!(convert(&table, &cx.with_cancellation(cancel)).is_err());
        Ok(())
    }
}
