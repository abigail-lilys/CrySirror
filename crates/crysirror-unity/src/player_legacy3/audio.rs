// SPDX-License-Identifier: MPL-2.0
//! Exact early Unity audio transfers, including inline format-9 clips.
//! Stock Bootcamp's imported class 83 objects have the same audio body, after
//! removing the editor-only Object/EditorExtension prefix.

use super::{Fields, Reader, Value, align, flag, rows, scalar, string};
use anyhow::{Context, Result, ensure};

pub const CLIP_BYTES: u64 = 64 << 20;
pub const SIZE: &str = "crysirror.format8AudioSize";
pub const OFFSET: &str = "crysirror.format8AudioOffset";
pub const FRAMES: &str = "crysirror.format8AudioFrames";

// Win32 3.2/3.3 already use m_Stream ahead of the samples and four-float
// curve keys. Their format-8 envelope still uses the earlier MonoScript layout.
pub(crate) fn stream_before_payload(release: &str) -> bool {
    matches!(release, super::UNITY_32 | super::UNITY_33) || super::win64_release(release)
}

fn integer(value: i32) -> Value {
    Value::Int(i64::from(value))
}

fn curve(r: &mut Reader<'_>, compact_keys: bool) -> Result<Value> {
    // The newer mainData profiles pack four floats per key.
    let n = rows(r, if compact_keys { 16 } else { 20 }, "AudioSource keyframes")?;
    let keys = (0..n)
        .map(|_| {
            let time = scalar(r)?;
            let value = scalar(r)?;
            // The original unweighted Keyframe also permits stepped edges.
            let [i, o] = r.f32s()?;
            ensure!(!i.is_nan() && !o.is_nan(), "NaN in Unity 3.x audio curve");
            let mut key = vec![
                ("time".into(), time),
                ("value".into(), value),
                ("inSlope".into(), Value::Float(f64::from(i))),
                ("outSlope".into(), Value::Float(f64::from(o))),
            ];
            if !compact_keys {
                key.push(("tangentMode".into(), integer(r.i32()?)));
            }
            Ok(Value::Struct(Fields(key)))
        })
        .collect::<Result<_>>()?;
    Ok(Value::Struct(Fields(vec![
        ("m_Curve".into(), Value::Array(keys)),
        ("m_PreInfinity".into(), integer(r.i32()?)),
        ("m_PostInfinity".into(), integer(r.i32()?)),
    ])))
}

pub(super) fn listener(r: &mut Reader<'_>) -> Result<Vec<(&'static str, Value)>> {
    let owner = r.pptr()?;
    let enabled = flag(r)?;
    align(r)?;
    Ok(vec![
        ("m_GameObject", Value::PPtr(owner)),
        ("m_Enabled", enabled),
    ])
}

pub(super) fn source(r: &mut Reader<'_>, release: &str) -> Result<Vec<(&'static str, Value)>> {
    let mut fields = listener(r)?;
    fields.extend([
        ("m_audioClip", Value::PPtr(r.pptr()?)),
        ("m_PlayOnAwake", flag(r)?),
    ]);
    align(r)?;
    fields.extend([
        ("m_Volume", scalar(r)?),
        ("m_Pitch", scalar(r)?),
        ("Loop", flag(r)?),
        ("Mute", flag(r)?),
    ]);
    align(r)?;
    fields.extend([
        ("Priority", integer(r.i32()?)),
        ("DopplerLevel", scalar(r)?),
        ("MinDistance", scalar(r)?),
        ("MaxDistance", scalar(r)?),
        ("Pan2D", scalar(r)?),
        ("rolloffMode", integer(r.i32()?)),
        ("BypassEffects", flag(r)?),
    ]);
    if matches!(release, super::UNITY_42 | super::UNITY_43 | super::UNITY_45 | super::UNITY_46 | super::UNITY_47) {
        fields.extend([
            ("BypassListenerEffects", flag(r)?),
            ("BypassReverbZones", flag(r)?),
        ]);
    }
    align(r)?;
    for name in [
        "rolloffCustomCurve",
        "panLevelCustomCurve",
        "spreadCustomCurve",
    ] {
        fields.push((name, curve(r, stream_before_payload(release))?));
    }
    Ok(fields)
}

#[derive(Debug, PartialEq)]
struct Media {
    channels: u16,
    rate: u32,
    frames: u64,
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes(b.try_into().unwrap())
}
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes(b.try_into().unwrap())
}

fn format_guard(channels: u16, rate: u32, frames: u64) -> Result<Media> {
    ensure!(
        (1..=2).contains(&channels) && (8000..=192000).contains(&rate),
        "unsupported Unity 3.x audio channels/rate"
    );
    ensure!(
        (1..=i32::MAX as u64).contains(&frames),
        "Unity 3.x audio frame count"
    );
    Ok(Media {
        channels,
        rate,
        frames,
    })
}

/// Read the complete page table, not PCM. Capture/page pointers are checked;
/// Vorbis setup and packets are opened on the host's decoder workers.
fn vorbis(mut bytes: &[u8]) -> Result<Media> {
    let mut channels = 0;
    let mut rate = 0;
    let mut stream = None;
    let mut index = 0;
    while let Some(h) = bytes.get(..27) {
        ensure!(
            &h[..5] == b"OggS\0" && h[5] & !7 == 0,
            "invalid Unity 3.x Ogg page"
        );
        let end = 27 + usize::from(h[26]);
        let lacing = bytes
            .get(27..end)
            .context("truncated Unity 3.x Ogg lacing")?;
        let page_size = end + lacing.iter().map(|&n| usize::from(n)).sum::<usize>();
        let page = bytes
            .get(end..page_size)
            .context("truncated Unity 3.x Ogg page")?;
        let id = le32(&h[14..18]);
        ensure!(le32(&h[18..22]) == index, "misordered Unity 3.x Ogg stream");
        if stream.is_none() {
            ensure!(
                h[5] == 2
                    && lacing.first() == Some(&30)
                    && page.len() >= 30
                    && &page[..11] == b"\x01vorbis\0\0\0\0"
                    && page[29] == 1,
                "unsupported Unity 3.x Ogg identification"
            );
            channels = u16::from(page[11]);
            rate = le32(&page[12..16]);
            stream = Some(id);
        } else {
            ensure!(
                stream == Some(id) && h[5] & 2 == 0,
                "chained Unity 3.x Ogg is unsupported"
            );
        }
        bytes = &bytes[page_size..];
        if h[5] & 4 != 0 {
            ensure!(bytes.is_empty(), "audio bytes after Unity 3.x Ogg EOS");
            return format_guard(channels, rate, u64::from_le_bytes(h[6..14].try_into()?));
        }
        index += 1;
    }
    anyhow::bail!("Unity 3.x Vorbis EOS missing")
}

fn wave(bytes: &[u8]) -> Result<Media> {
    ensure!(
        bytes.get(..4) == Some(b"RIFF")
            && bytes.get(8..12) == Some(b"WAVE")
            && u64::from(le32(&bytes[4..8])) + 8 == bytes.len() as u64,
        "invalid Unity 3.x PCM RIFF header"
    );
    let mut cursor = 12;
    let mut format = None;
    let mut data = None;
    while cursor < bytes.len() {
        let header = bytes
            .get(cursor..cursor + 8)
            .context("truncated Unity 3.x PCM chunk")?;
        let n = le32(&header[4..8]) as usize;
        cursor += 8;
        let end = cursor
            .checked_add(n)
            .context("Unity 3.x PCM chunk size overflow")?;
        let chunk = bytes
            .get(cursor..end)
            .context("Unity 3.x PCM chunk outside RIFF")?;
        match &header[..4] {
            b"fmt " => {
                ensure!(
                    format.is_none()
                        && n == 16
                        && le16(&chunk[..2]) == 1
                        && le16(&chunk[14..16]) == 16,
                    "unsupported Unity 3.x WAV format (requires PCM16)"
                );
                let channels = le16(&chunk[2..4]);
                let rate = le32(&chunk[4..8]);
                let align = u32::from(le16(&chunk[12..14]));
                ensure!(
                    align != 0
                        && align == u32::from(channels) * 2
                        && rate.checked_mul(align) == Some(le32(&chunk[8..12])),
                    "invalid Unity 3.x WAV block alignment"
                );
                format = Some((channels, rate, align as usize));
            }
            b"data" => ensure!(
                data.replace(n).is_none(),
                "multiple Unity 3.x PCM data chunks"
            ),
            _ => {}
        }
        cursor = end + (n & 1);
        ensure!(cursor <= bytes.len(), "missing Unity 3.x PCM padding");
    }
    let (channels, rate, align) = format.context("Unity 3.x WAV format missing")?;
    let bytes = data.context("Unity 3.x WAV data missing")?;
    ensure!(bytes % align == 0, "partial Unity 3.x PCM frame");
    format_guard(channels, rate, (bytes / align) as u64)
}

pub(super) fn clip(r: &mut Reader<'_>) -> Result<Vec<(&'static str, Value)>> {
    decode_clip(r, false)
}

pub(super) fn clip_with_stream_mode(r: &mut Reader<'_>) -> Result<Vec<(&'static str, Value)>> {
    decode_clip(r, true)
}

fn decode_clip(r: &mut Reader<'_>, stream_first: bool) -> Result<Vec<(&'static str, Value)>> {
    let name = string(r)?;
    let format = r.i32()?;
    let kind = r.i32()?;
    let positional = flag(r)?;
    let hardware = flag(r)?;
    align(r)?;
    let stream_mode = if stream_first {
        // These native transfers read m_Stream here. Mode 2 reads
        // StreamingInfo from the player resource file instead of this vector.
        let mode = r.i32()?;
        ensure!(
            matches!(mode, 0 | 1),
            "unsupported Unity AudioClip stream mode {mode}"
        );
        Some(integer(mode))
    } else {
        None
    };
    let count = r.count(1)?;
    ensure!(
        count as u64 <= CLIP_BYTES,
        "Unity 3.x inline audio exceeds byte budget"
    );
    let offset = r.position();
    let data = r.take(count)?;
    let media = match (format, kind) {
        (2, 14) => vorbis(data)?,
        (2, 20) => wave(data)?,
        _ => anyhow::bail!("unverified Unity 3.x AudioClip format/type {format}/{kind}"),
    };
    align(r)?;
    let stream = match stream_mode {
        Some(mode) => mode,
        None => flag(r)?,
    };
    Ok(vec![
        ("m_Name", Value::String(name)),
        ("m_Format", integer(format)),
        ("m_Type", integer(kind)),
        ("m_3D", positional),
        ("m_UseHardware", hardware),
        ("m_Stream", stream),
        ("m_Channels", integer(i32::from(media.channels))),
        ("m_Frequency", integer(media.rate as i32)),
        (
            "m_Length",
            Value::Float(media.frames as f64 / f64::from(media.rate)),
        ),
        (FRAMES, Value::Int(media.frames as i64)),
        // Keep a reference/range only; don't retain a second serialized audio
        // allocation just to answer length, frequency or channel queries.
        (SIZE, Value::Int(count as i64)),
        (OFFSET, Value::Int(offset as i64)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_frames() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(b"RIFF");
        bytes.extend(40u32.to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend([1, 0, 1, 0]);
        bytes.extend(48000u32.to_le_bytes());
        bytes.extend(96000u32.to_le_bytes());
        bytes.extend([2, 0, 16, 0]);
        bytes.extend(b"data");
        bytes.extend(4u32.to_le_bytes());
        bytes.extend([1, 0, 0, 0x80]);
        bytes
    }

    #[test]
    fn old_clip_wave_limit_format_and_object_tails() -> Result<()> {
        let bytes = two_frames();
        assert_eq!(
            wave(&bytes)?,
            Media {
                channels: 1,
                rate: 48000,
                frames: 2
            }
        );
        assert!(wave(&bytes[..47]).is_err());
        let mut record = Vec::new();
        record.extend(0u32.to_le_bytes()); // name
        record.extend(2u32.to_le_bytes()); // format
        record.extend(20u32.to_le_bytes()); // type
        record.extend([0, 0, 0, 0]); // positional/hardware/pad
        record.extend((bytes.len() as u32).to_le_bytes());
        record.extend(&bytes);
        record.push(1); // stream, not a pointer to external data
        let fields = super::super::decode(83, &record)?;
        assert_eq!(fields.int(FRAMES), Some(2));
        assert_eq!(fields.int(OFFSET), Some(20));
        assert_eq!(fields.int(SIZE), Some(48));
        record[8] = 14;
        assert!(super::super::decode(83, &record).is_err()); // WAV masquerading as Vorbis
        record[8] = 20;
        record.push(0);
        assert!(super::super::decode(83, &record).is_err());
        Ok(())
    }
}
