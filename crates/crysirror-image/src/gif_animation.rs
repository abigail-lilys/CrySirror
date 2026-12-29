// SPDX-License-Identifier: MPL-2.0
//! Animated GIF decoding: composited full-canvas frames, per-frame delays
//! and the NETSCAPE2.0 loop count. Engine-neutral.
use crate::ImageSurface;
use anyhow::{Context, Result, ensure};
use image::AnimationDecoder;

pub struct GifAnimation {
    pub frames: Vec<ImageSurface>,
    /// Delay of each frame in milliseconds.
    pub delays_ms: Vec<u32>,
    /// NETSCAPE2.0 repetition count (0 = forever); None without the block.
    pub loop_count: Option<u16>,
}

/// Decode every frame, bounded by `max_pixels` over all frames.
pub fn decode_gif_animation(bytes: &[u8], max_pixels: u64) -> Result<GifAnimation> {
    ensure!(bytes.starts_with(b"GIF8"), "not a GIF image");
    let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)).context("GIF header")?;
    let mut frames = Vec::new();
    let mut delays_ms = Vec::new();
    let mut total = 0u64;
    for frame in decoder.into_frames() {
        let frame = frame.context("GIF frame")?;
        let (num, den) = frame.delay().numer_denom_ms();
        let buffer = frame.into_buffer();
        let (w, h) = buffer.dimensions();
        total += u64::from(w) * u64::from(h);
        ensure!(total <= max_pixels, "GIF animation pixel budget");
        delays_ms.push(if den == 0 { 0 } else { num / den });
        frames.push(ImageSurface { width: w, height: h, rgba: buffer.into_raw() });
    }
    Ok(GifAnimation { frames, delays_ms, loop_count: netscape_loop_count(bytes) })
}

/// The loop count from the NETSCAPE2.0 / ANIMEXTS1.0 application block.
pub fn netscape_loop_count(bytes: &[u8]) -> Option<u16> {
    let at = bytes.windows(11).position(|w| w == b"NETSCAPE2.0" || w == b"ANIMEXTS1.0")?;
    let sub = bytes.get(at + 11..at + 15)?;
    (sub[0] == 3 && sub[1] == 1).then(|| u16::from_le_bytes([sub[2], sub[3]]))
}
