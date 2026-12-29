// SPDX-License-Identifier: MPL-2.0
//! Exercise the native media readers independently of the window and VM.
//! The complete runtime's upstream unit targets are disabled in this crate.
#[path = "../src/native_assets"]
mod native_assets {
    pub mod ogg_xor;
    pub mod omv;
    pub mod ovk;
    pub mod vorbis;
}

use anyhow::{Context, Result, ensure};
use native_assets::ovk::OvkPack;

#[test]
#[ignore = "isolated Summer Pockets Steam koe directory"]
fn summer_pockets_voice_frames_match_the_pack_index() -> Result<()> {
    let root = std::env::var_os("CRYSIRROR_TEST_SUMMER_KOE").context("koe fixture")?;
    let mut packs = 0;
    let mut voices = 0;
    for entry in std::fs::read_dir(root)? {
        let file = entry?;
        let path = file.path();
        if !file.file_type()?.is_file()
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ovk"))
        {
            continue;
        }
        let pack = OvkPack::open(&path)?;
        packs += 1;
        for (i, entry) in pack.entries().iter().enumerate() {
            if entry.size == 0 {
                continue;
            }
            let pcm = pack.decode_entry_vorbis_pcm16(i)?;
            ensure!(pcm.channels != 0 && pcm.sample_rate != 0 && !pcm.samples.is_empty());
            let expected = u64::from(entry.sample_count) * u64::from(pcm.channels);
            ensure!(
                pcm.samples.len() as u64 == expected,
                "OVK {path:?}, voice {} has {} samples, expected {expected}",
                entry.no,
                pcm.samples.len()
            );
            voices += 1;
        }
    }
    assert_eq!((packs, voices), (280, 29_052));
    Ok(())
}

#[test]
#[ignore = "a short OMV with at least one held picture"]
fn omv_empty_packets_hold_the_same_picture_on_replay_and_seek() -> Result<()> {
    use native_assets::omv::OmvFile;
    use siglus_omv_decoder::TheoraVideoStream;

    let path = std::env::var_os("CRYSIRROR_TEST_HELD_OMV").context("OMV fixture")?;
    let movie = OmvFile::open(&path)?;
    let open = || TheoraVideoStream::open(movie.open_embedded_ogg_reader(&path)?);
    let mut ticks = open()?;
    let mut pictures = open()?;
    let mut held = None;
    let mut last = None;
    let mut next = pictures.read_video_frame()?;
    for i in 0..movie.packets.len() {
        let frame = ticks.read_video_tick()?.context("missing indexed tick")?;
        ensure!(ticks.picture_tick() == Some(i as u64));
        if next.is_some() && pictures.picture_tick() == Some(i as u64) {
            last = next.take();
            next = pictures.read_video_frame()?;
        } else if held.is_none() {
            held = Some((i, frame.clone()));
        }
        ensure!(
            last.as_ref() == Some(&frame),
            "picture and tick disagree at {i}"
        );
    }
    ensure!(ticks.read_video_tick()?.is_none());
    let (index, expected) = held.context("fixture needs a held picture")?;
    let at = movie.seek_point_for_frame(index)?;
    let found = ticks.seek_to_indexed_frame(
        at.file_offset,
        at.key_page_file_offset,
        at.first_packet_no,
        at.key_frame_packet_no,
        at.target_packet_no,
    )?;
    ensure!(
        found.as_ref() == Some(&expected),
        "held picture changed after seek"
    );
    Ok(())
}
