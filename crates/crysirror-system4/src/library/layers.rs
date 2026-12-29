//! Pictures a library shows beside the numbered sprites, in the same scene.
use super::{Canvas, Desk};
use anyhow::Result;
use crysirror_core::image_processing::RgbaImage;
use serde_json::json;
use std::sync::Arc;

/// Behind the numbers of sprites, sounds and films.
const FIRST: u32 = 0x4300_0000;

#[derive(Debug)]
pub(super) struct Layer {
    id: u32,
    pub(super) at: [i32; 2],
    pub(super) size: [u32; 2],
    pub(super) z: i32,
    pub(super) opacity: u8,
    pub(super) visible: bool,
    picture: Option<String>,
}
impl Layer {
    pub(super) fn put(&self, desk: &mut Desk<'_>) -> Result<()> {
        let [w, h] = self.size;
        let paint = match &self.picture {
            Some(path) => json!({"kind":"image","asset":path,"tint":[255,255,255,255]}),
            None => json!({"kind":"solid","color":[0,0,0,0]}),
        };
        let layer = json!({"id":self.id,"parent":crate::sact::BACK_SCENE,"rect":[self.at[0],self.at[1],w,h],
            "paint":paint,"order":[self.z,i32::MAX],"tie_order":self.id - FIRST,"visible":self.visible,"opacity":self.opacity});
        let batch = json!({"layers":[{"op":"put","layer":layer}]});
        Ok(desk
            .host
            .submit_engine(desk.owner, 1, &serde_json::to_vec(&batch)?)?)
    }
    /// Gives it another picture, or none, and shows it.
    pub(super) fn paint(&mut self, desk: &mut Desk<'_>, picture: Option<Canvas>) -> Result<()> {
        let old = self.picture.take();
        self.size = [1, 1];
        if let Some(canvas) = picture {
            self.size = canvas.size;
            let image = RgbaImage::new(desk.owner, canvas.size, canvas.pixels.into())?;
            let published =
                desk.host
                    .publish_image_resource(desk.owner, self.id, Arc::new(image))?;
            self.picture = Some(published.path.relative().to_owned());
        }
        self.put(desk)?;
        if let Some(old) = old {
            desk.host.release_image_resource(desk.owner, &old)?;
        }
        Ok(())
    }
    pub(super) fn remove(self, desk: &mut Desk<'_>) -> Result<()> {
        let batch = json!({"layers":[{"op":"remove","id":self.id}]});
        desk.host
            .submit_engine(desk.owner, 1, &serde_json::to_vec(&batch)?)?;
        if let Some(old) = &self.picture {
            desk.host.release_image_resource(desk.owner, old)?;
        }
        Ok(())
    }
    pub(super) fn path(&self) -> Option<&String> {
        self.picture.as_ref()
    }
}
/// Gives out the numbers of layers. None is used twice.
#[derive(Default)]
pub(super) struct Numbers(u32);
impl Numbers {
    /// A layer that is not in the scene before `put` or `paint`.
    pub(super) fn layer(&mut self) -> Layer {
        self.0 += 1;
        let id = FIRST + self.0 % 0x00ff_ffff;
        Layer {
            id,
            at: [0, 0],
            size: [1, 1],
            z: 0,
            opacity: 255,
            visible: true,
            picture: None,
        }
    }
}
