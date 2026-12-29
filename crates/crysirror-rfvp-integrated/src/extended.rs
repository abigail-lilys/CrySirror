//! Native host extensions absent from RFVP host-session.
use super::{Movie, MovieCommand, MovieOutput};
use anyhow::{Result, ensure};
use crysirror_core::path::Mount;
use crysirror_rfvp_native as rfvp;
use rfvp::{RfvpCore, host_api::*};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
#[path = "audio.rs"]
mod audio;
#[path = "session.rs"]
pub(crate) mod session;
use session::{NativeHost, Session, native_error};
const EXTENSIONS: Option<session::Extensions> = Some(session::Extensions {
    initialize,
    observe,
    updates,
});
const NAME: &str = "native-extensions";
#[derive(Default)]
struct State {
    cursors: BTreeMap<u32, String>,
    cursor: Option<u32>,
}
fn stream_len(stream: &AudioByteStream) -> RfvpResult<u64> {
    stream.len()
}
fn shutdown(core: &mut RfvpCore, host: &mut NativeHost) {
    core.shutdown(host)
}
fn initialize(s: &mut Session) -> Result<Vec<Value>> {
    s.cursors()
}
impl Session {
    fn cursors(&mut self) -> Result<Vec<Value>> {
        let mut ops = Vec::new();
        for name in self.host.storage.list(Mount::Asset, &self.host.root)? {
            let Some((stem, ext)) = name.rsplit_once('.') else {
                continue;
            };
            if !ext.eq_ignore_ascii_case("ani") {
                continue;
            }
            let prefix = stem.trim_end_matches(|c: char| c.is_ascii_digit());
            if prefix.is_empty()
                || prefix == stem
                || !prefix.bytes().all(|c| c.is_ascii_alphabetic() || c == b'_')
            {
                continue;
            }
            let Some(id) = stem[prefix.len()..]
                .parse::<u32>()
                .ok()
                .filter(|i| *i > 0 && *i < 256)
            else {
                continue;
            };
            ensure!(
                !self.extra.cursors.contains_key(&id),
                "ambiguous RFVP cursor slot"
            );
            let mut file = self.host.open(&name).map_err(native_error)?;
            let bytes = file.read_to_vec(16 * 1024 * 1024).map_err(native_error)?;
            let cursor = crysirror_image::cursor::decode_cursor(&bytes)?;
            let frames:Vec<_>=cursor.frames.into_iter().map(|f|json!({"width":f.image.width,"height":f.image.height,"hotspot":f.hotspot,"rgba":f.image.rgba})).collect();
            let steps: Vec<_> = cursor
                .steps
                .into_iter()
                .map(|(i, ms)| [i as u32, ms])
                .collect();
            ops.push(
                json!({"op":"define_cursor","id":id,"cursor":{"frames":frames,"steps":steps}}),
            );
            self.extra.cursors.insert(id, name);
        }
        self.core
            .initialize_cursor(self.extra.cursors.contains_key(&1));
        Ok(ops)
    }
    fn cursor_ops(&mut self) -> Vec<Value> {
        let c = self.core.take_cursor_state();
        let mut ops = Vec::new();
        if self.extra.cursor != Some(c.index) {
            let cursor = if self.extra.cursors.contains_key(&c.index) {
                json!({"kind":"custom","id":c.index})
            } else {
                json!({"kind":"standard","shape":"default"})
            };
            ops.push(json!({"op":"set_cursor","cursor":cursor}));
            self.extra.cursor = Some(c.index);
        }
        if let Some(v) = c.visible {
            ops.push(json!({"op":"set_cursor_visible","visible":v}));
        }
        if let Some(p) = c.position {
            ops.push(json!({"op":"warp_pointer","position":p}));
        }
        ops
    }
}
impl audio::Audio {
    pub fn observations(&self) -> Vec<(AudioStreamId, bool)> {
        self.loaded
            .keys()
            .map(|&id| (AudioStreamId(id), self.mixer.is_playing(AudioStreamId(id))))
            .collect()
    }
}
fn observe(s: &mut Session, movie: Option<Movie>) -> Result<()> {
    if let Some(m) = movie {
        s.core
            .observe_movie(m.epoch, m.playing, m.frame)
            .map_err(native_error)?;
    }
    s.core.observe_audio_sources(&s.host.audio.observations());

    Ok(())
}
fn updates(s: &mut Session) -> Result<(Vec<MovieOutput>, Vec<Value>)> {
    let mut movies = Vec::new();
    for command in s.core.drain_movie_commands() {
        let reader = match &command {
            MovieCommand::Play { name, .. } => Some(
                media_reader(s.core.open_game_stream(name).map_err(native_error)?)
                    .map_err(native_error)?,
            ),
            _ => None,
        };
        movies.push(MovieOutput { command, reader });
    }

    Ok((movies, s.cursor_ops()))
}
/// The same seekable native source can be retained by the managed movie worker.
fn media_reader(
    stream: AudioByteStream,
) -> RfvpResult<Arc<dyn crysirror_core::service::AssetReader>> {
    let len = stream.len()?;
    Ok(Arc::new(audio::Source { stream, len }))
}
