// SPDX-License-Identifier: MPL-2.0
//! Vorbis loop comments in decoded source frames. Interpreting a loop
//! marker as a playback request remains the caller's decision.
use anyhow::{Context, Result, ensure};
use crysirror_core::service::{AudioLoopRange, AudioLoopTimebase};
use std::io::Cursor;

/// Read only the first logical stream's identification and comment packets.
/// LOOPEND values 0 and -1 designate the end of the source.
pub fn read(bytes: &[u8]) -> Result<Option<AudioLoopRange>> {
    let mut ogg =
        ogg::reading::PacketReader::new(Cursor::new(&bytes[..bytes.len().min(1024 * 1024)]));
    let id = ogg.read_packet_expected()?;
    ensure!(
        id.data.starts_with(b"\x01vorbis"),
        "expected Vorbis identification"
    );
    let comments = ogg.read_packet_expected()?;
    ensure!(
        comments.stream_serial() == id.stream_serial(),
        "interleaved Vorbis headers"
    );
    parse(&comments.data)
}

fn parse(packet: &[u8]) -> Result<Option<AudioLoopRange>> {
    fn word(data: &mut &[u8]) -> Result<usize> {
        Ok(u32::from_le_bytes(
            data.split_off(..4)
                .context("short Vorbis length")?
                .try_into()?,
        ) as usize)
    }
    fn field<'a>(data: &mut &'a [u8]) -> Result<&'a [u8]> {
        let size = word(data)?;
        data.split_off(..size).context("short Vorbis field")
    }
    let mut data = packet
        .strip_prefix(b"\x03vorbis")
        .context("expected Vorbis comment")?;
    field(&mut data)?;
    let count = word(&mut data)?;
    ensure!(count <= data.len() / 4, "Vorbis comment count");
    let (mut start, mut end, mut length) = (None, None, None);
    for _ in 0..count {
        let mut parts = field(&mut data)?.splitn(2, |&c| c == b'=');
        let Some((key, value)) = parts.next().zip(parts.next()) else {
            continue;
        };
        let target = if key.eq_ignore_ascii_case(b"LOOPSTART") {
            &mut start
        } else if key.eq_ignore_ascii_case(b"LOOPEND") {
            &mut end
        } else if key.eq_ignore_ascii_case(b"LOOPLENGTH") {
            &mut length
        } else {
            continue;
        };
        let n = if key.eq_ignore_ascii_case(b"LOOPEND") && value == b"-1" {
            0
        } else {
            std::str::from_utf8(value)?.parse::<u64>()?
        };
        ensure!(
            target.replace(n).is_none_or(|prev| prev == n),
            "conflicting Vorbis loop tags"
        );
    }
    ensure!(
        data.first().is_some_and(|v| v & 1 != 0),
        "Vorbis comment framing"
    );
    if (start, end, length) == (None, None, None) {
        return Ok(None);
    }
    let start_frame = start.unwrap_or(0);
    let mut end_frame = end.filter(|&v| v != 0);
    if let Some(len) = length.filter(|&v| v != 0) {
        let at = start_frame
            .checked_add(len)
            .context("Vorbis loop overflow")?;
        ensure!(
            end_frame.is_none_or(|v| v == at),
            "conflicting Vorbis loop end"
        );
        end_frame = Some(at);
    }
    ensure!(
        end_frame.is_none_or(|v| v > start_frame),
        "empty Vorbis loop"
    );
    Ok(Some(AudioLoopRange {
        timebase: AudioLoopTimebase::DecodedFrames,
        start_frame,
        end_frame,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn packet(fields: &[&str]) -> Vec<u8> {
        let mut out = b"\x03vorbis\0\0\0\0".to_vec();
        out.extend((fields.len() as u32).to_le_bytes());
        for field in fields {
            out.extend((field.len() as u32).to_le_bytes());
            out.extend(field.as_bytes());
        }
        out.push(1);
        out
    }
    #[test]
    fn bounded_comments_not_arbitrary_payloads() -> Result<()> {
        assert_eq!(parse(&packet(&["TITLE=LOOPSTART=77"]))?, None);
        assert_eq!(
            parse(&packet(&["LOOPSTART=8", "LOOPEND=-1"]))?
                .unwrap()
                .end_frame,
            None
        );
        assert!(parse(&packet(&["LOOPSTART=-1"])).is_err());
        let bytes = packet(&["loopstart=12", "LOOPLENGTH=4"]);
        let range = parse(&bytes)?.unwrap();
        assert_eq!((range.start_frame, range.end_frame), (12, Some(16)));
        for n in 0..bytes.len() {
            assert!(parse(&bytes[..n]).is_err());
        }
        assert_eq!(parse(&packet(&["LOOPEND=0"]))?.unwrap().end_frame, None);
        assert!(parse(&packet(&["LOOPSTART=99", "LOOPEND=89"])).is_err());
        assert!(parse(&packet(&["LOOPSTART=18446744073709551615", "LOOPLENGTH=2"])).is_err());
        assert!(parse(&packet(&["LOOPEND=10", "loopend=9"])).is_err());
        Ok(())
    }
}
