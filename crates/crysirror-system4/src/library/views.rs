//! What the later sprite engines do with the whole screen and with all sprites.
use super::{Answer, Canvas, Desk, canvas::Mode, int, nothing, planes, truth};
use crate::{assets::Class, native_scene_present::NativePresent, sprites::Later};
use crysirror_core::image_processing::RgbaImage;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Views {
    mode: i32,
    /// The kind of a change of the screen, and what it goes between.
    change: Option<(i32, Arc<Canvas>, Arc<Canvas>)>,
}
impl Views {
    pub(super) fn call(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "SP_DeleteAll" => {
                let sprites = desk.bridge.sact.as_ref().and_then(|s| s.sprites.as_ref());
                let numbers: Vec<i32> = sprites.map_or(Vec::new(), |s| s.numbers().collect());
                for number in numbers {
                    if let Some(sprites) =
                        desk.bridge.sact.as_mut().and_then(|s| s.sprites.as_mut())
                    {
                        sprites.delete(desk.owner, number, desk.host)?;
                    }
                    desk.cg
                        .reconcile(desk.owner, number, desk.bridge, desk.host)?;
                    desk.texts.forget_deleted(number, desk.host)?;
                }
                int(1)
            }
            "TRANS_Begin" => {
                let kind = desk.int(0)?;
                let old =
                    Canvas::from_input(&desk.cg.sprite_input(desk.owner, -1, desk.bridge)?)?;
                let Some(new) = desk
                    .image(|desk| NativePresent::begin_frame(desk.owner, desk.bridge, desk.host))?
                else {
                    return int(0);
                };
                self.change = Some((
                    kind,
                    Arc::new(old),
                    Arc::new(Canvas::from_resource(new.as_ref())?),
                ));
                int(1)
            }
            "TRANS_Update" => {
                let at = desk.float(0)?;
                let Some((kind, old, new)) = self.change.clone() else {
                    return int(0);
                };
                let frame = desk.work(move |_| Ok(planes::transition(kind, &old, &new, at)))?;
                let image = RgbaImage::new(desk.owner, frame.size, frame.pixels.clone().into())?;
                desk.cg.present_window_result(
                    desk.owner,
                    Arc::new(image),
                    desk.bridge,
                    desk.host,
                )?;
                desk.shown = true;
                int(1)
            }
            "TRANS_End" => int(self.change.take().is_some().into()),
            "VIEW_SetMode" => {
                self.mode = desk.int(0)?;
                truth(true)
            }
            "VIEW_GetMode" => int(self.mode),
            "KeepPreviousView" => truth(false),
            "SetVolumeMixerMasterGroupNum"
            | "SetVolumeMixerSEGroupNum"
            | "SetVolumeMixerBGMGroupNum" => nothing(),
            "SP_SetCG2X" | "SP_SetCG2X_Nearest" => {
                let [number, cg] = desk.ints(0)?;
                let Some(file) = desk.numbered(Class::Cg, cg)? else {
                    return int(0);
                };
                let Some(small) = desk.decode(&file)? else {
                    return int(0);
                };
                let mut large = Canvas::new(small.size.map(|n| n * 2), [0; 4])?;
                large.stretch(large.bounds(), &small, small.bounds(), Mode::Both);
                desk.set_picture(number, large)?;
                int(1)
            }
            "SP_SetMultipleColor" | "SP_SetAddColor" => {
                let [number, r, g, b] = desk.ints(0)?;
                let color = [r, g, b].map(|c| c.clamp(0, 255) as u8);
                later(desk, number, |l| {
                    if name == "SP_SetAddColor" {
                        l.add = color
                    } else {
                        l.multiply = color
                    }
                })
            }
            "SP_SetSurfaceArea" => {
                let [number, x, y, w, h] = desk.ints(0)?;
                later(desk, number, |l| l.area = [x, y, w, h])
            }
            "SP_GetSurfaceArea" => {
                let area = known(desk, desk.int(0)?).map_or([0; 4], |l| l.area);
                for (i, n) in area.into_iter().enumerate() {
                    desk.set(i + 1, n)?;
                }
                truth(true)
            }
            "SP_SetSpriteTransformMode" => {
                let (number, on) = (desk.int(0)?, desk.int(1)? != 0);
                later(desk, number, |l| {
                    l.corners = if on {
                        Some(l.corners.unwrap_or_default())
                    } else {
                        None
                    }
                })
            }
            "SP_SetSpriteTransformPos" => {
                let number = desk.int(0)?;
                if known(desk, number).is_none_or(|l| l.corners.is_none()) {
                    return truth(false);
                }
                let mut corners = [[0.; 4]; 4];
                for (i, corner) in corners.iter_mut().enumerate() {
                    let n = |at: usize| desk.real(1 + i * 6 + at);
                    let w = if n(3)? == 0. { 1. } else { n(3)? };
                    *corner = [n(0)? / w, n(1)? / w, n(4)?, n(5)?];
                }
                later(desk, number, |l| l.corners = Some(corners))
            }
            // The meaning of this is not known; it changes nothing that shows.
            "SP_Suspend" | "SP_Resume" => {
                let number = desk.int(0)?;
                if known(desk, number).is_none() {
                    return truth(false);
                }
                later(desk, number, |l| l.suspended = name == "SP_Suspend")
            }
            "SP_IsSuspend" => truth(known(desk, desk.int(0)?).is_some_and(|l| l.suspended)),
            // Draws the scene into a sprite.
            "SP_RenderView" => {
                let number = desk.int(0)?;
                if !desk.has_sprite(number) {
                    return truth(false);
                }
                let Some(view) = desk
                    .image(|desk| NativePresent::begin_frame(desk.owner, desk.bridge, desk.host))?
                else {
                    return truth(false);
                };
                let Some(mut picture) = desk.sprite(number)? else {
                    return truth(false);
                };
                let view = Canvas::from_resource(view.as_ref())?;
                picture.copy([0, 0], &view, picture.bounds(), Mode::Color);
                desk.set_sprite(number, picture)?;
                truth(true)
            }
            _ => Ok(None),
        }
    }
}
fn known<'a>(desk: &'a Desk<'_>, number: i32) -> Option<&'a Later> {
    Some(
        &desk
            .bridge
            .sact
            .as_ref()?
            .sprites
            .as_ref()?
            .get(number)?
            .later,
    )
}
fn later(desk: &mut Desk<'_>, number: i32, change: impl FnOnce(&mut Later)) -> Answer {
    let Some(sprites) = desk
        .bridge
        .sact
        .as_mut()
        .and_then(|s| s.sprites.as_mut())
        .filter(|_| number >= 0)
    else {
        return truth(false);
    };
    sprites.update(desk.owner, number, desk.host, |s| {
        change(&mut s.later);
        Ok(())
    })?;
    truth(true)
}
