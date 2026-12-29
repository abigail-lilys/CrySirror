// SPDX-License-Identifier: MPL-2.0
//! MOVIE owns the script receipt until the foreground stream ends.
// Background IMAGELOAD movies instead resume at the first frame.
use super::*;
use crate::{
    media::ImageLoad,
    movie::{MovieLayer, MovieSource},
    script::{string, word},
};
use crysirror_core::service::MediaPhase;
use crysirror_resource::Archive;

const HANDLE: u32 = 368; // follows the three banks of 80 background handles
const LAYER: u32 = 0x4c55_0602;

pub(super) struct Request {
    source: MovieSource,
    gain: f32,
    next: Prepared,
}
pub(super) struct Playback {
    layer: MovieLayer,
    visible: bool,
    next: Prepared,
}

impl Request {
    // 0x48A270 case 85 reads a narrow basename and two byte controls.
    // Keep all name resolution inside this installation's movie directory.
    pub(super) fn webm(
        event: Event,
        storage: &dyn crysirror_core::service::ClientStorage,
        dir: &str,
        pictures: &Pictures<'_>,
        language: Language,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let Operation::Native {
            opcode: 0x77,
            operands,
        } = &event.operation
        else {
            bail!("expected MOVIE")
        };
        let mut data = operands.as_slice();
        let name = string(&mut data)?;
        ensure!(
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "invalid LUCA movie basename"
        );
        let end = match data {
            [0, 2] => 65001,
            &[0, 1, a, b] => u16::from_le_bytes([a, b]),
            _ => bail!("unsupported LB_EN MOVIE options"),
        };
        let localized = format!("{name}_en.webm");
        let file = if language == Language::English
            && storage
                .list(Mount::Asset, dir)?
                .iter()
                .any(|s| s.eq_ignore_ascii_case(&localized))
        {
            localized
        } else {
            format!("{name}.webm")
        };
        let path = worker::resolve_asset(storage, cx, dir, &file)?;
        let source =
            MovieSource::webm(storage.open_read(&VfsPath::new(Mount::Asset, &path)?)?, cx)?;
        let next = pictures.after_movie(event, end, language, cx)?;
        Ok(Self {
            source,
            gain: 1.,
            next,
        })
    }

    pub(super) fn prepare(
        event: Event,
        movies: &dyn Archive,
        pictures: &Pictures<'_>,
        language: Language,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let Operation::Native {
            opcode: 0x77,
            operands,
        } = &event.operation
        else {
            bail!("expected LUCA MOVIE")
        };
        let mut data = operands.as_slice();
        let name = string(&mut data)?;
        let mode = data.split_off_first().copied().unwrap_or(0);
        let control = data.split_off_first().copied().unwrap_or(3);
        let end = if data.is_empty() { 0 } else { word(&mut data)? };
        let gain = if data.is_empty() {
            1.
        } else {
            half::f16::from_bits(word(&mut data)?).to_f32()
        };
        let volume = if data.is_empty() {
            -1
        } else {
            word(&mut data)? as i16
        };
        ensure!(
            mode == 0
                && control == 3
                && (0.0..=1.0).contains(&gain)
                && volume == -1
                && matches!(data.len(), 0 | 2 | 6 | 10)
                && data.iter().all(|&b| b == 0),
            "unsupported LUCA MOVIE options or external audio"
        );
        let id = movies
            .resolve(&name)
            .with_context(|| format!("missing LUCA MOVIE {name:?}"))?;
        let source = MovieSource::prepare(
            &ImageLoad {
                slot: 0,
                mode: 0,
                id: id.try_into()?,
                options: vec![],
            },
            movies,
            cx,
        )?;
        // The named playback task at 0x8B8C0 defaults to the black fill.
        let next = pictures.after_movie(event, if end == 0 { 65001 } else { end }, language, cx)?;
        Ok(Self { source, gain, next })
    }
    pub(super) fn begin(self, host: &mut dyn HostServices) -> Result<Playback> {
        Ok(Playback {
            layer: self.source.play_once(host, HANDLE, self.gain)?,
            visible: false,
            next: self.next,
        })
    }
}

impl Playback {
    pub(super) fn poll(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        skip: bool,
    ) -> Result<bool> {
        if skip {
            return Ok(true);
        }
        let Some(path) = self.layer.surface(host)? else {
            return Ok(false);
        };
        if !self.visible {
            let [w, h] = self.layer.display();
            let rect = [
                (1920. - w as f32) * 0.5,
                (1080. - h as f32) * 0.5,
                w as f32,
                h as f32,
            ];
            host.submit_engine(client,1,&serde_json::to_vec(&json!({"layers":[{"op":"put","layer":{"id":LAYER,"order":[10,0],"rect":rect,"paint":{"kind":"image","asset":path.relative()}}}]}))?)?;
            self.visible = true;
            return Ok(false);
        }
        Ok(host.media_info(client, HANDLE)?.phase == MediaPhase::Ended)
    }
    pub(super) fn close(self, host: &mut dyn HostServices, client: ClientId) -> Result<Prepared> {
        let remove = if self.visible {
            host.submit_engine(
                client,
                1,
                &serde_json::to_vec(&json!({"layers":[{"op":"remove","id":LAYER}]}))?,
            )
        } else {
            Ok(())
        };
        let release = self.layer.remove(host);
        remove?;
        release?;
        Ok(self.next)
    }
}
