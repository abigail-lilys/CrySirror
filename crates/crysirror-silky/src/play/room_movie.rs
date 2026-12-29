//! A VSD1 entry carries a size-prefixed prologue followed by an MPEG program
//! stream. The media service owns the decoder, presentation clock and audio.
use super::*;
use crysirror_core::service::{AssetReader, ClientStorage, MediaPhase, MediaRequest};
use std::sync::Arc;

pub(super) const ID: u32 = 0;

fn stream_range(header: [u8; 8], len: u64) -> Result<(u64, u64)> {
    ensure!(&header[..4] == b"VSD1", "unsupported Silky movie header");
    let start = 8 + u64::from(u32::from_le_bytes(header[4..].try_into()?));
    ensure!(
        start + 4 <= len,
        "VSD1 prologue extends past the program stream"
    );
    Ok((start, len - start))
}

pub(crate) fn open(storage: &dyn ClientStorage, path: &str) -> Result<Arc<dyn AssetReader>> {
    let source = storage.open_asset(&VfsPath::new(Mount::Asset, path)?)?;
    program_stream(source)
}

fn program_stream(source: Arc<dyn AssetReader>) -> Result<Arc<dyn AssetReader>> {
    let mut header = [0; 8];
    crysirror_resource::read_exact_at(source.as_ref(), 0, &mut header)?;
    let (start, len) = stream_range(header, source.len()?)?;
    let mut marker = [0; 4];
    crysirror_resource::read_exact_at(source.as_ref(), start, &mut marker)?;
    ensure!(
        marker == [0, 0, 1, 0xba],
        "VSD1 payload is not an MPEG program stream"
    );
    crysirror_resource::subrange(source, start, len)
}

fn skip_requested(input: InputFrame, (enabled, modifiers): (bool, bool)) -> Result<bool> {
    use super::room_input::polled_button_down;
    let down = input.buttons_pressed | input.buttons_down;
    Ok(enabled
        && (polled_button_down(0x101, down)?
            || (modifiers && polled_button_down(0x103, down)?)
            || polled_button_down(0x100, down)?))
}

impl Play {
    pub(super) fn movie_phase(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
    ) -> Result<MediaPhase> {
        let info = host.media_info(client, ID)?;
        ensure!(
            info.phase != MediaPhase::Failed,
            "Silky movie decoder failed"
        );
        if info.published_frames > 0 && !self.movie_visible {
            self.movie_visible = true;
            self.dirty = true;
        }
        Ok(info.phase)
    }

    pub(super) fn movie_result(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        input: InputFrame,
    ) -> Result<Option<i32>> {
        match self.movie_phase(host, client)? {
            MediaPhase::Failed => anyhow::bail!("Silky movie decoder failed"),
            MediaPhase::Ended => Ok(Some(0)),
            MediaPhase::Stopped => Ok(Some(1)),
            MediaPhase::Playing | MediaPhase::Loading => {
                let controls = self
                    .room
                    .as_ref()
                    .context("movie without room")?
                    .movie_controls()?;
                if skip_requested(input, controls)? {
                    host.media_request(client, MediaRequest::Stop { id: ID })?;
                    Ok(Some(1))
                } else {
                    Ok(None)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movie_controls_may_block_all_skip_or_only_modifiers() -> Result<()> {
        for key in [
            buttons::MOUSE_LEFT,
            buttons::MOUSE_RIGHT,
            buttons::CTRL,
            buttons::ENTER,
            buttons::DELETE,
            buttons::ESCAPE,
        ] {
            for (buttons_pressed, buttons_down) in [(key, 0), (0, key)] {
                let input = InputFrame {
                    buttons_pressed,
                    buttons_down,
                    ..Default::default()
                };
                assert!(!skip_requested(input, (false, true))?);
                assert_eq!(skip_requested(input, (true, false))?, key != buttons::CTRL);
                assert!(skip_requested(input, (true, true))?);
            }
        }
        let mut input = InputFrame {
            buttons_down: buttons::CTRL,
            ..Default::default()
        };
        input.buttons_pressed = buttons::ENTER;
        assert!(skip_requested(input, (true, false))?);
        input.buttons_pressed = buttons::INSERT | buttons::SPACE | buttons::MOUSE_MIDDLE
            | buttons::SHIFT | buttons::KEY_0;
        assert!(!skip_requested(input, (true, false))?);
        input.buttons_down = 0;
        assert!(!skip_requested(input, (true, true))?);
        Ok(())
    }

    #[test]
    #[ignore = "requires installed movie archive and independent member/ffprobe inventory"]
    fn installed_movies_play_and_release() -> Result<()> {
        use crysirror_core::service::AudioRequest;
        use crysirror_runtime::media::{MediaManager, MediaState};
        use sha2::{Digest, Sha256};
        use std::io::{Read, Seek, SeekFrom};
        use std::time::{Duration, Instant};

        // The inventory locates stored members and supplies independent
        // reference counts. No private data is bundled in this test.
        #[derive(serde::Deserialize)]
        struct Entry {
            name: String,
            offset: u64,
            bytes: usize,
            sha256: String,
            pts_min: f64,
            sequence_rate_code: u8,
            streams: Vec<Stream>,
        }
        #[derive(serde::Deserialize)]
        struct Stream {
            codec_name: String,
            nb_read_frames: String,
        }
        let entries: Vec<Entry> =
            serde_json::from_slice(&std::fs::read(std::env::var("KIMATEN_MOVIE_LIST")?)?)?;
        let mut arc = std::fs::File::open(std::env::var("KIMATEN_MOVIE_ARC")?)?;
        assert_eq!(entries.len(), 10);
        let client = ClientId(1);
        let mut media = MediaManager::default();
        let mut now = 0;
        let mut names = std::collections::BTreeSet::new();
        for entry in entries {
            assert!(names.insert(entry.name.clone()));
            assert!(entry.bytes <= 192 << 20);
            let mut raw = vec![0; entry.bytes];
            arc.seek(SeekFrom::Start(entry.offset))?;
            arc.read_exact(&mut raw)?;
            assert_eq!(format!("{:x}", Sha256::digest(&raw)), entry.sha256);
            let stream = program_stream(crysirror_resource::io::memory(raw))?;
            let frames = entry
                .streams
                .iter()
                .find(|s| s.codec_name == "mpeg1video")
                .context("missing MPEG video")?
                .nb_read_frames
                .parse::<u64>()?;
            let samples = entry
                .streams
                .iter()
                .find(|s| s.codec_name == "mp2")
                .map(|s| s.nb_read_frames.parse::<usize>())
                .transpose()?
                .map(|n| n * 1152);
            // Exercise abandonment before the media worker's first publication.
            media.play_reader(client, ID, stream.clone(), Default::default())?;
            media.stop(client, ID)?;
            media.remove(client, ID)?;
            assert!(!media.has_client_resources(client));
            media.play_reader(client, ID, stream, Default::default())?;
            let start = Instant::now();
            let mut pcm = None;
            let mut stopped = false;
            let mut first = None;
            assert_eq!(entry.sequence_rate_code, 5);
            let anchor = (entry.pts_min * 90_000.).round() as u64;
            let picture_ms = |index: u64| (anchor + index * 3000) / 90;
            let origin = now;
            let mut published = 0;
            loop {
                let changes = media.tick(now)?;
                let state = media.status(client, ID).context("lost movie slot")?;
                ensure!(
                    state.error.is_none() && start.elapsed() < Duration::from_secs(120),
                    "{} at {state:?}",
                    entry.name
                );
                for event in changes.audio {
                    match event.request {
                        AudioRequest::PlayPcm { source, .. } => {
                            assert_eq!(source.sample_rate(), 44100);
                            assert!(pcm.replace(source.frame_count()).is_none());
                        }
                        AudioRequest::Stop { .. } => stopped = true,
                        _ => anyhow::bail!("unexpected movie audio event"),
                    }
                }
                if let Some(pts) = state.frame_pts_ms {
                    first.get_or_insert(pts);
                }
                for update in &changes.frames {
                    assert_eq!(
                        update.frame.pts_ms,
                        picture_ms(published) as i64,
                        "{} picture {published}",
                        entry.name
                    );
                    published += 1;
                }
                if state.state == MediaState::Ended {
                    eprintln!(
                        "{} frames={} first={first:?} final={:?} pcm={pcm:?}",
                        entry.name, state.decoded_frames, state.frame_pts_ms
                    );
                    assert_eq!(state.size, Some([1280, 720]));
                    assert_eq!(state.decoded_frames, frames);
                    assert!(state.published_frames > 1);
                    assert_eq!(state.published_frames, frames);
                    assert_eq!(published, frames);
                    let span = state.frame_pts_ms.context("missing last image")?
                        - first.context("missing first image")?;
                    // MPEG sequence code 5 and presentation timestamps establish
                    // 30 pictures/s, regardless of a probe's reported field rate.
                    assert!(
                        span.abs_diff(((frames - 1) * 1000 / 30) as i64) <= 1,
                        "unexpected PTS span {span}"
                    );
                    assert_eq!(pcm, samples);
                    assert_eq!(stopped, samples.is_some());
                    break;
                }
                // Advance to the next independent presentation time only
                // after the current image arrives. A slow worker must not
                // cause the service to coalesce frames in this comparison.
                if changes.frames.is_empty() {
                    std::thread::sleep(Duration::from_millis(1));
                } else if published < frames {
                    now = origin + (picture_ms(published) - picture_ms(0));
                } else {
                    // Release the final image after a full 30 Hz interval.
                    now += 34;
                }
            }
            media.remove(client, ID)?;
            assert!(media.status(client, ID).is_none() && media.frame(client, ID).is_none());
            assert!(!media.has_resources() && !media.has_client_resources(client));
        }
        assert!(names.contains("ED00.VSD") && names.contains("ED01.VSD"));
        Ok(())
    }

    #[test]
    fn movie_reader_uses_declared_prefix_and_excludes_archive_neighbors() {
        assert_eq!(stream_range(*b"VSD1\x0c\0\0\0", 61).unwrap(), (20, 41));
        assert!(stream_range(*b"VSD1\xff\xff\xff\xff", 32).is_err());
        assert!(stream_range(*b"VSD1\x0c\0\0\0", 23).is_err());
        assert!(stream_range(*b"VSD0\0\0\0\0", 10).is_err());
    }
}
