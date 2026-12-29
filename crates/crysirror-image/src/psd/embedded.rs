// SPDX-License-Identifier: MPL-2.0
//! PlLd/SoLd and document resource framing, per ag-psd 27.0.0
//! additionalInfo and psd-tools fe4cf82a psd.linked_layer. Offsets refer
//! only to this document. File names and external links are never opened.
use super::*;
use std::ops::Range;

#[derive(Default, Debug, Clone)]
pub(super) struct Resources {
    objects: BTreeMap<String, Range<usize>>,
    links: BTreeMap<String, String>,
    resolved: BTreeMap<String, std::sync::Arc<[u8]>>,
    pub(super) patterns: BTreeMap<String, Range<usize>>,
    depth: u8,
}

pub(super) fn pascal(c: &mut Cursor<'_>) -> Result<String> {
    let n = c.u8()? as usize;
    Ok(std::str::from_utf8(c.take(n)?)?
        .trim_end_matches('\0')
        .to_owned())
}

#[derive(Clone, Debug)]
pub(super) struct Placement {
    id: String,
    page: usize,
    corners: [[f32; 2]; 4],
    effects: smart::Effects,
    pub(super) filter_masks: Option<(Range<usize>, bool)>,
}

impl Placement {
    fn new(id: String, corners: [[f32; 2]; 4]) -> Result<Self> {
        ensure!(
            !id.is_empty()
                && corners
                    .iter()
                    .flatten()
                    .all(|v| v.is_finite() && v.abs() <= MAX_SIDE as f32),
            "PSD smart object transform"
        );
        Ok(Self {
            id,
            page: 0,
            corners,
            effects: Default::default(),
            filter_masks: None,
        })
    }

    pub(super) fn legacy(c: &mut Cursor<'_>) -> Result<Self> {
        ensure!(c.key()? == *b"plcL" && c.u32()? == 3, "PSD PlLd version");
        let id = pascal(c)?;
        let page = c.i32()?.max(1) as usize - 1;
        c.skip(12)?;
        let mut corners = [[0.; 2]; 4];
        for v in corners.iter_mut().flatten() {
            *v = c.f64()? as f32;
        }
        let mut place = Self::new(id, corners)?;
        place.page = page;
        Ok(place)
    }

    pub(super) fn modern(c: &mut Cursor<'_>) -> Result<Self> {
        ensure!(
            c.key()? == *b"soLD" && matches!(c.u32()?, 4 | 5) && c.u32()? == 16,
            "PSD SoLd version"
        );
        let d = descriptor(c)?;
        let id = d
            .get("Idnt")
            .and_then(Item::text)
            .context("PSD placement ID")?;
        let Some(Item::List(values)) = d.get("nonAffineTransform").or_else(|| d.get("Trnf")) else {
            bail!("PSD placement transform")
        };
        ensure!(values.len() == 8, "PSD placement corners");
        let mut corners = [[0.; 2]; 4];
        for (v, item) in corners.iter_mut().flatten().zip(values) {
            *v = item.number().context("PSD placement coordinate")? as f32;
        }
        let mut place = Self::new(id, corners)?;
        place.page = d.get("PgNm").and_then(Item::int).unwrap_or(1).max(1) as usize - 1;
        place.effects = smart::Effects::read(&d);
        Ok(place)
    }

    pub(super) fn bounds(&self) -> Rect {
        let axis = |i: usize| self.corners.map(|pt| pt[i]);
        let min = |i| axis(i).into_iter().fold(f32::INFINITY, f32::min).floor() as i32;
        let max = |i| axis(i).into_iter().fold(f32::NEG_INFINITY, f32::max).ceil() as i32;
        Rect {
            left: min(0),
            right: max(0),
            top: min(1),
            bottom: max(1),
        }
    }
}

fn linked(c: &mut Cursor<'_>) -> Result<(String, Range<usize>, String)> {
    let kind = c.key()?;
    let version = c.u32()?;
    ensure!(
        matches!(&kind, b"liFD" | b"liFE") && (1..=8).contains(&version),
        "PSD link kind"
    );
    let id = pascal(c)?;
    let mut name = c.unicode()?;
    c.skip(8)?;
    let size = c.len(true)?;
    if c.u8()? != 0 {
        ensure!(c.u32()? == 16, "PSD open descriptor");
        descriptor(c)?;
    }
    if &kind == b"liFE" {
        ensure!(version >= 2 && c.u32()? == 16, "PSD external preview");
        let info = descriptor(c)?;
        if let Some(relative) = info
            .get("relPath")
            .and_then(Item::text)
            .filter(|s| !s.is_empty())
        {
            name = relative;
        }
        if version > 3 {
            c.skip(16)?;
        }
        c.skip(8)?;
    }
    ensure!(
        (size > 0 || &kind == b"liFE") && size <= crate::MAX_DECODED_BYTES,
        "PSD embedded length"
    );
    let start = c.p;
    c.skip(size)?;
    Ok((id, start..c.p, name))
}

impl Resources {
    pub(super) fn index(&mut self, key: &[u8; 4], body: &[u8], base: usize) {
        let pattern = matches!(key, b"Patt" | b"Pat2" | b"Pat3");
        if !pattern && !matches!(key, b"lnkD" | b"lnk2" | b"lnk3" | b"lnkE") {
            return;
        }
        let mut c = Cursor::new(body, 0);
        for _ in 0..4096 {
            let Ok(len) = c.len(!pattern) else { break };
            let offset = base + c.p;
            let Ok(record) = c.take(len) else { break };
            let mut r = Cursor::new(record, 0);
            if pattern {
                if let Ok((id, _)) = pattern::header(&mut r) {
                    self.patterns.insert(id, offset..offset + len);
                }
            } else if let Ok((id, range, name)) = linked(&mut r) {
                if !range.is_empty() {
                    self.objects
                        .insert(id, offset + range.start..offset + range.end);
                } else if let Some(relative) = relative_name(&name) {
                    self.links.insert(id, relative);
                }
            }
            if c.skip((4 - len % 4) % 4).is_err() {
                break;
            }
        }
    }

    pub(super) fn render(
        &self,
        bytes: &[u8],
        placement: &Placement,
        rect: &Rect,
        budget: &mut u64,
    ) -> Result<Vec<u8>> {
        let data = match self.objects.get(&placement.id) {
            Some(range) => &bytes[range.clone()],
            None => self
                .resolved
                .get(&placement.id)
                .context("PSD smart object has no cached, embedded or resolved data")?
                .as_ref(),
        };
        let source = if data.starts_with(b"8BPS") {
            ensure!(self.depth < 4, "PSD smart object nesting");
            let mut nested = Document::parse(data)?;
            nested.embedded.depth = self.depth + 1;
            let (width, height) = (nested.width, nested.height);
            let cost = u64::from(width) * u64::from(height);
            ensure!(
                cost <= crate::effects::MAX_EFFECT_PIXELS
                    && cost * u64::from(nested.channels) <= 128 << 20,
                "PSD smart object surface"
            );
            *budget = budget
                .checked_sub(cost)
                .context("PSD smart object budget")?;
            let rgba = nested
                .composite_with_budget([0, 0, width, height], budget)?
                .context("empty PSD smart object")?;
            crate::ImageSurface {
                width,
                height,
                rgba,
            }
        } else if data.trim_ascii_start().starts_with(b"%!PS") {
            smart::artwork::illustrator(data, [rect.width() as u32, rect.height() as u32], budget)?
        } else if data.trim_ascii_start().starts_with(b"%PDF-") {
            smart::artwork::pdf(
                data,
                placement.page,
                [rect.width() as u32, rect.height() as u32],
                budget,
            )?
        } else if data
            .strip_prefix(&[0xef, 0xbb, 0xbf])
            .unwrap_or(data)
            .trim_ascii_start()
            .starts_with(b"<")
        {
            smart::svg(data, [rect.width() as u32, rect.height() as u32], budget)?
        } else {
            let image = crate::decode_standard(data)?;
            *budget = budget
                .checked_sub(u64::from(image.width) * u64::from(image.height))
                .context("PSD embedded image budget")?;
            image
        };
        let quad = placement
            .corners
            .map(|[x, y]| [x - rect.left as f32, y - rect.top as f32]);
        let masks = placement
            .filter_masks
            .as_ref()
            .map(|(range, large)| (&bytes[range.clone()], *large));
        placement.effects.render(source, quad, rect, masks, budget)
    }
}

// A document cannot grant access to an absolute path, parent directory,
// virtual protocol, archive member syntax or a Windows device.
pub(super) fn relative_name(name: &str) -> Option<String> {
    let name = name.replace('\\', "/");
    let name = name.strip_prefix("./").unwrap_or(&name);
    if name.len() > 1024
        || name.contains([':', '>', '#', '?', '%', '|'])
        || name.chars().any(char::is_control)
        || name
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    Some(name.into())
}

impl Document {
    /// Resolve uncached external placements through an owner-scoped asset
    /// callback. The callback receives a relative name and remaining byte cap.
    pub fn bind_linked_assets(&mut self, mut read: impl FnMut(&str, usize) -> Option<Vec<u8>>) {
        let mut left = 64usize << 20;
        let mut seen = BTreeMap::new();
        let mut resolve = |name: &str| {
            if let Some(data) = seen.get(name) {
                return Option::clone(data);
            }
            if left == 0 || seen.len() >= 128 {
                return None;
            }
            let data = read(name, left)
                .filter(|b| !b.is_empty() && b.len() <= left)
                .map(|bytes| {
                    left -= bytes.len();
                    std::sync::Arc::<[u8]>::from(bytes)
                });
            seen.insert(name.to_owned(), data.clone());
            data
        };
        for layer in &mut self.layers {
            let Some(place) = &mut layer.placed else {
                continue;
            };
            if (0..3).all(|i| layer.channels.iter().any(|ch| ch.id == i && ch.length > 2)) {
                continue;
            }
            let id = &place.id;
            if !self.embedded.objects.contains_key(id)
                && !self.embedded.resolved.contains_key(id)
                && let Some(name) = self.embedded.links.get(id)
                && let Some(bytes) = resolve(name)
            {
                self.embedded.resolved.insert(id.clone(), bytes);
            }
            place.effects.bind_maps(&mut resolve);
        }
    }
}
