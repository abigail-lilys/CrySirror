//! `DrawMovie`, its later two versions: a film inside a sprite.
use super::{Answer, Desk, int, nothing, truth};
use anyhow::Result;
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{AssetReader, MediaPhase, MediaRequest, MediaSourceOptions},
};
use serde_json::json;
use std::sync::Arc;

/// Beside the one film that `PlayMovie` shows over everything.
const MEDIA: u32 = 1022;
const LAYER: u32 = 0x53ff_0002;

#[derive(Default)]
pub(super) struct Film {
    file: Option<Arc<dyn AssetReader>>,
    /// Where the film's pictures are, once it runs.
    picture: Option<String>,
    volume: Option<i32>,
    drawn: bool,
    /// The sprite that it was drawn to last.
    sprite: i32,
}
impl Film {
    /// The film while it is drawn, for whoever shows its sprite in another way.
    pub(super) fn showing(&self) -> Option<super::parts::Film<'_>> {
        let path = self.picture.as_deref().filter(|_| self.drawn)?;
        Some(super::parts::Film {
            sprite: self.sprite,
            path,
        })
    }
    pub(super) fn call(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "Release" => {
                self.release(desk)?;
                nothing()
            }
            "Load" => {
                let name = desk.unicode(0)?;
                let path = VfsPath::new(Mount::Asset, &name.replace('\\', "/"))?;
                let storage = desk.host.storage(desk.owner)?;
                let found = desk.work(move |_| {
                    let Some(path) = super::existing(storage.as_ref(), &path)? else {
                        return Ok(None);
                    };
                    match storage.open_asset(&path) {
                        Ok(file) => Ok(Some(file)),
                        Err(Error::NotFound | Error::Io(_)) => Ok(None),
                        Err(error) => Err(error.into()),
                    }
                })?;
                self.release(desk)?;
                self.file = found.as_ref().clone();
                if self.file.is_none() {
                    log::warn!("System4 DrawMovie: no file {name}");
                }
                truth(self.file.is_some())
            }
            "Run" => {
                let Some(file) = &self.file else {
                    return truth(false);
                };
                if self.picture.is_some() {
                    desk.host
                        .media_request(desk.owner, MediaRequest::Resume { id: MEDIA })?;
                    return truth(true);
                }
                let options = MediaSourceOptions {
                    looping: false,
                    audio: true,
                    gain: gain(self.volume.unwrap_or(100)),
                };
                let path = desk
                    .host
                    .media_reader(desk.owner, MEDIA, file.clone(), options)?;
                self.picture = Some(path.relative().to_owned());
                truth(true)
            }
            "Draw" => {
                let number = desk.int(0)?;
                let sprites = desk.bridge.sact.as_ref().and_then(|s| s.sprites.as_ref());
                let (Some(sprite), Some(picture)) =
                    (sprites.and_then(|s| s.get(number)), &self.picture)
                else {
                    return truth(false);
                };
                let ([x, y], [w, h]) = (sprite.position, sprite.size);
                let layer = json!({"id":LAYER,"parent":crate::sact::BACK_SCENE,"rect":[x,y,w.max(1),h.max(1)],
                    "paint":{"kind":"image","asset":picture},"order":[sprite.z,i32::MAX - 1],
                    "visible":sprite.visible,"opacity":sprite.opacity});
                let batch = json!({"layers":[{"op":"put","layer":layer}]});
                desk.host.submit_engine(
                    desk.owner,
                    1,
                    &serde_json::to_vec(&batch).map_err(anyhow::Error::from)?,
                )?;
                (self.drawn, self.sprite) = (true, number);
                truth(true)
            }
            "SetVolume" | "SetInnerVolume" => {
                if self.file.is_none() {
                    return truth(false);
                }
                let volume = desk.int(0)?;
                self.volume = Some(volume);
                if self.picture.is_some() {
                    desk.host.media_request(
                        desk.owner,
                        MediaRequest::SetGain {
                            id: MEDIA,
                            gain: gain(volume),
                        },
                    )?;
                }
                truth(true)
            }
            "UpdateVolume" => nothing(),
            "IsEnd" => {
                if self.picture.is_none() {
                    return truth(self.file.is_none());
                }
                truth(matches!(
                    desk.host.media_info(desk.owner, MEDIA)?.phase,
                    MediaPhase::Ended | MediaPhase::Failed
                ))
            }
            "GetCount" if self.picture.is_none() => int(0),
            "GetCount" => {
                let time = desk.host.media_info(desk.owner, MEDIA)?.position_ms;
                int(i32::try_from(time).unwrap_or(i32::MAX))
            }
            _ => Ok(None),
        }
    }
    fn release(&mut self, desk: &mut Desk<'_>) -> Result<()> {
        if std::mem::take(&mut self.drawn) {
            let batch = json!({"layers":[{"op":"remove","id":LAYER}]});
            desk.host
                .submit_engine(desk.owner, 1, &serde_json::to_vec(&batch)?)?;
        }
        if self.picture.take().is_some() {
            desk.host
                .media_request(desk.owner, MediaRequest::Remove { id: MEDIA })?;
        }
        self.file = None;
        Ok(())
    }
}
fn gain(volume: i32) -> f32 {
    volume.clamp(0, 100) as f32 / 100.0
}
