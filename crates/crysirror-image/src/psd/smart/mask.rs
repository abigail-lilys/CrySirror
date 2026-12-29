// SPDX-License-Identifier: MPL-2.0
//! FEid/FXid layouts per ag-psd 27.0.0 and psd-tools fe4cf82a.
//! Color channels in these records cache filter pixels, not mask coverage.
use super::*;

#[derive(Clone, Debug)]
pub(super) struct Options {
    id: Option<String>,
    linked: bool,
    outside: u8,
}

struct Plane<'a> {
    rect: Rect,
    depth: u16,
    encoded: &'a [u8],
}

fn rect(c: &mut Cursor<'_>) -> Result<Rect> {
    Ok(Rect {
        top: c.i32()?,
        left: c.i32()?,
        bottom: c.i32()?,
        right: c.i32()?,
    })
}

fn block<'a>(c: &mut Cursor<'a>) -> Result<&'a [u8]> {
    let len = c.len(true)?;
    c.take(len)
}

fn record<'a>(record: &mut Cursor<'a>) -> Result<Option<Plane<'a>>> {
    ensure!(record.u32()? <= 1, "PSD filter effect version");
    let mut c = Cursor::new(block(record)?, 0);
    let bounds = rect(&mut c)?;
    let depth = u16::try_from(c.u32()?)?;
    let channels = c.u32()?;
    ensure!(channels <= 56, "PSD filter mask channel count");
    let mut plane = None;
    for index in 0..channels + 2 {
        if c.u32()? != 0 {
            let encoded = block(&mut c)?;
            if index >= channels && plane.is_none() && !encoded.is_empty() {
                plane = Some(Plane {
                    rect: bounds.clone(),
                    depth,
                    encoded,
                });
            }
        }
    }
    if record.rest() > 0 && record.u8()? != 0 {
        let bounds = rect(record)?;
        let encoded = block(record)?;
        if !encoded.is_empty() {
            plane = Some(Plane {
                rect: bounds,
                depth,
                encoded,
            });
        }
    }
    Ok(plane)
}

impl Options {
    pub(super) fn read(d: &Descriptor, stack: &Descriptor) -> Self {
        Self {
            id: d
                .get("placed")
                .or_else(|| d.get("Idnt"))
                .and_then(Item::text),
            linked: stack
                .get("filterMaskLinked")
                .and_then(Item::boolean)
                .unwrap_or(true),
            outside: if stack
                .get("filterMaskExtendWithWhite")
                .and_then(Item::boolean)
                .unwrap_or(false)
            {
                255
            } else {
                0
            },
        }
    }

    pub(super) fn decode(
        &self,
        bytes: &[u8],
        large: bool,
        layer: &Rect,
        budget: &mut u64,
    ) -> Result<Option<Mask>> {
        let mut c = Cursor::new(bytes, 0);
        ensure!((1..=3).contains(&c.u32()?), "PSD filter effects version");
        let mut selected = None;
        for _ in 0..4096 {
            if c.rest() <= 8 {
                break;
            }
            let bytes = block(&mut c)?;
            let mut r = Cursor::new(bytes, 0);
            let id = embedded::pascal(&mut r)?;
            if let Some(plane) = record(&mut r)? {
                if self.id.as_ref() == Some(&id) {
                    selected = Some(plane);
                    break;
                }
                selected.get_or_insert(plane);
            }
            c.skip(((4 - bytes.len() % 4) % 4).min(c.rest()))?;
        }
        let Some(Plane {
            rect,
            depth,
            encoded,
        }) = selected
        else {
            return Ok(None);
        };
        let (w, h) = (rect.width() as u32, rect.height() as u32);
        if w == 0 || h == 0 {
            return Ok(None);
        }
        ensure!(
            matches!(depth, 1 | 8 | 16 | 32) && w.max(h) <= MAX_SIDE,
            "PSD filter mask dimensions"
        );
        let cost = u64::from(w) * u64::from(h);
        ensure!(cost <= 16 << 20, "PSD filter mask surface");
        *budget = budget
            .checked_sub(cost)
            .context("PSD filter mask work limit")?;
        let mut data = Cursor::new(encoded, 0);
        let compression = data.u16()?;
        let values = Document::decode_plane(&mut data, compression, w, h, depth, large)?;
        // Some producers store a linked full-size mask in layer-local space.
        let local = self.linked
            && rect.left == 0
            && rect.top == 0
            && rect.width() == layer.width()
            && rect.height() == layer.height();
        let origin = if local {
            [0, 0]
        } else {
            [
                rect.left.saturating_sub(layer.left),
                rect.top.saturating_sub(layer.top),
            ]
        };
        Ok(Some(Mask {
            origin,
            width: w as usize,
            height: h as usize,
            values,
            outside: self.outside,
        }))
    }
}

pub(super) struct Mask {
    origin: [i32; 2],
    width: usize,
    height: usize,
    values: Vec<u8>,
    outside: u8,
}

impl Mask {
    pub(super) fn mix(&self, image: &mut ImageSurface, original: &[u8]) {
        let w = image.width as usize;
        for (i, (dst, src)) in image
            .rgba
            .chunks_exact_mut(4)
            .zip(original.chunks_exact(4))
            .enumerate()
        {
            let x = (i % w).wrapping_sub_signed(self.origin[0] as isize);
            let y = (i / w).wrapping_sub_signed(self.origin[1] as isize);
            let a = u16::from(if x < self.width && y < self.height {
                self.values[y * self.width + x]
            } else {
                self.outside
            });
            mix_coverage(dst, src, 1. - f32::from(a) / 255.);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_matching_user_plane_instead_of_cached_color() -> Result<()> {
        let mut bytes = 3u32.to_be_bytes().to_vec();
        for (id, value) in [(b'A', 0), (b'B', 191)] {
            // One cached color channel, a 16-bit user mask and no sheet mask.
            let mut body = [0u32, 0, 1, 1, 16, 1]
                .into_iter()
                .flat_map(u32::to_be_bytes)
                .collect::<Vec<_>>();
            for v in [255, value] {
                body.extend(1u32.to_be_bytes());
                body.extend(4u64.to_be_bytes());
                body.extend([0, 0, v, 0]);
            }
            body.extend(0u32.to_be_bytes());
            let mut record = vec![1, id, 0, 0, 0, 1];
            record.extend((body.len() as u64).to_be_bytes());
            record.extend(body);
            bytes.extend((record.len() as u64).to_be_bytes());
            bytes.extend(record);
            bytes.resize(bytes.len().next_multiple_of(4), 0);
        }
        let options = Options {
            id: Some("B".into()),
            linked: true,
            outside: 0,
        };
        let rect = Rect {
            left: -5,
            top: 3,
            right: -4,
            bottom: 4,
        };
        let mask = options.decode(&bytes, false, &rect, &mut 1)?.unwrap();
        assert_eq!(mask.origin, [0, 0]);
        assert_eq!(mask.values, [191]);
        assert!(options.decode(&bytes, false, &rect, &mut 0).is_err());
        assert!(options.decode(&bytes[..20], false, &rect, &mut 1).is_err());
        Ok(())
    }
}
