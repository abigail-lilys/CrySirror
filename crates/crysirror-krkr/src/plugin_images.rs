// SPDX-License-Identifier: MPL-2.0
//! Owned, GC-released images shared by native plugin classes.
use crate::natives::Rt;
use crysirror_image::ImageSurface as Surface;
use crysirror_tjs2::{Result, TjsError, runtime::ObjectHandle as H};

fn error(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(format!("plugin image: {e}"))
}
pub(crate) fn image(rt: &Rt, h: H) -> Result<&Surface> {
    rt.host()
        .plugin_images
        .get(&h.0)
        .ok_or_else(|| error("no image"))
}
pub(crate) fn publish(rt: &mut Rt, h: H, s: Surface) -> Result<()> {
    s.validate().map_err(error)?;
    let retained = rt
        .host()
        .plugin_images
        .iter()
        .filter(|(id, _)| **id != h.0)
        .map(|(_, s)| s.rgba.len())
        .sum::<usize>();
    if retained + s.rgba.len() > 128 * 1024 * 1024 {
        return Err(error("image budget"));
    }
    rt.host_mut().plugin_images.insert(h.0, s);
    Ok(())
}

pub(crate) fn write(rt: &mut Rt, h: H, file: &str, quality: i64) -> Result<()> {
    let s = image(rt, h)?;
    let bytes = match file
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => crysirror_image::encode_png(s),
        "jpg" | "jpeg" => crysirror_image::encode_jpeg(s, quality.clamp(1, 100) as u8),
        "bmp" => crysirror_image::bmp_encode::encode_bmp(
            s.width,
            s.height,
            &s.rgba,
            crysirror_image::bmp_encode::BmpDepth::Bgra32,
        ),
        _ => return Err(error("unknown output format")),
    }
    .map_err(error)?;
    crate::binary_stream::commit(rt, file, &bytes)
}
