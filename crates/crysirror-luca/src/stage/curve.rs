// SPDX-License-Identifier: MPL-2.0
//! Harmonia's title setup (Win64 0x2B6B00) populates these entries
//! separately from the generic optional PARTS/TCDATA loader.
use super::*;
use crysirror_core::image_processing::RgbaImage;
use crysirror_resource::{Archive, DecodeContext, read_all};

fn lookup(bytes: &[u8], id: u8) -> Result<Vec<u8>> {
    let (power, limit): (f64, f64) = match id {
        1 => (0.9, 255.),
        10 => (10., 28.),
        11 => (1.5, 64.),
        12 => (1., 96.),
        13 | 14 => (1., 108.),
        15 => (0.9, 200.),
        _ => bail!("unsupported LUCA TONECURVE {id}"),
    };
    ensure!(bytes.len() == 1280, "invalid LUCA dark curve");
    let denominator = 255f64.powf(power);
    let mut table = Vec::with_capacity(1024);
    for &v in &bytes[..256] {
        let c = (f64::from(v).powf(power) * limit / denominator) as u8;
        table.extend_from_slice(&[if id == 10 { c >> 1 } else { c }, c, c, 255]);
    }
    Ok(table)
}

pub(super) fn prepare(parts: &dyn Archive, id: u8, cx: &DecodeContext) -> Result<Arc<RgbaImage>> {
    let entry = parts
        .resolve("トーンカーブ_dark_bg")
        .context("missing LUCA dark curve")?;
    let input = parts.open(entry, cx)?;
    let bytes = read_all(&*input, 1280)?;
    let pixels = lookup(&bytes, id)?;
    Ok(Arc::new(RgbaImage::new(
        cx.client,
        [256, 1],
        pixels.into(),
    )?))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_curve_uses_first_plane_and_truncates() -> Result<()> {
        let input: Vec<u8> = (0..=255).chain(std::iter::repeat_n(0, 1024)).collect();
        for (id, r, c) in [
            (1, 255, 255),
            (10, 14, 28),
            (11, 64, 64),
            (12, 96, 96),
            (13, 108, 108),
            (14, 108, 108),
            (15, 200, 200),
        ] {
            let t = lookup(&input, id)?;
            assert_eq!(&t[..4], &[0, 0, 0, 255]);
            assert_eq!(&t[1020..], &[r, c, c, 255]);
        }
        assert_eq!(lookup(&input, 11)?[128 * 4], 22);
        assert!(lookup(&input[..255], 1).is_err());
        assert!(lookup(&input, 9).is_err());
        Ok(())
    }
}
