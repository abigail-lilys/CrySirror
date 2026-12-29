// Behaviour of the parts libraries: xsystem4 src/parts and src/hll at 5d7336a6eee9,
// (C) 2019 Nunuhara Cabbage; Rust (C) 2026 CrySirror contributors.
//! The interface of the later games: `GoatGUIEngine`, `GUIEngine`, `PartsEngine`.
//!
//! A part is a picture, a text, a gauge, a film or a control that stands somewhere,
//! belongs to another part, and has a look for each state of the pointer. Scripts
//! change parts by number, move the time on, and ask what was clicked.
mod activity;
mod build;
mod faces;
mod flash;
mod flat;
mod functions;
mod input;
mod motion;
mod paint;
mod recipe;
mod save;
mod scene;
mod shelf;
mod solid;
mod space;
#[cfg(test)]
mod tests;
mod widgets;
mod writing;

use super::{Answer, Desk, Outcome, float, fonts::Fonts, int, nothing, truth};
use crate::vm::external::HllReturn;
use anyhow::{Context, Result};
use faces::{Body, Digits, Face, look};
use input::Message;
pub(super) use paint::Film;
use scene::{Params, Scene};
use std::{collections::BTreeMap, sync::Arc};
use widgets::Kind;

/// The kind of a value with a fraction.
const FLOAT: i32 = 11;

/// What the libraries of a game say about its parts.
#[derive(Clone, Copy, Debug, Default)]
struct Rules {
    known: bool,
    /// Scenes are kept aside, and saves hold all parts.
    keeps_scenes: bool,
    /// `PartsFunc` counts as in the first game that had it.
    early_numbers: bool,
    /// `GUIEngine` leaves saving to `PartsEngine`.
    two_engines: bool,
}
#[derive(Default)]
pub(super) struct Parts {
    rules: Rules,
    scene: Scene,
    /// Parts of a scene that is over, behind all others.
    back: Scene,
    shelf: shelf::Shelf,
    digits: Vec<Arc<Digits>>,
    input: input::Input,
    motion: motion::Motions,
    painter: paint::Painter,
    cues: Vec<input::Cue>,
    named_cues: Vec<Vec<u8>>,
    /// Channels that play a sound of a part, and how many of them were looked at.
    channels: Vec<i32>,
    looked: usize,
    /// Controls that have to be drawn again.
    stale: Vec<i32>,
    stale_behind: Vec<i32>,
    /// The message window is hidden, and with it the parts that go with it.
    windows_hidden: bool,
    /// The call in progress is one of the oldest library.
    goat: bool,
    /// Looks that a call has made so far.
    cooked: Vec<Face>,
    activities: BTreeMap<Vec<u8>, activity::Activity>,
    kinships: Vec<(i32, Vec<i32>)>,
    /// Sprites that films are drawn to, by part.
    films: Vec<(i32, i32)>,
    /// The answer of a function that is done, while its sounds and controls are not.
    answer: Option<HllReturn>,
}
impl Parts {
    pub(super) const LIBRARIES: [&'static [u8]; 3] =
        [b"PartsEngine", b"GUIEngine", b"GoatGUIEngine"];

    pub(super) fn call(
        &mut self,
        library: &[u8],
        name: &str,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
    ) -> Answer {
        self.learn(desk);
        let answer = match self.answer.take() {
            Some(answer) => answer,
            None => {
                self.goat = library == b"GoatGUIEngine";
                let name = name.strip_prefix("Parts_").unwrap_or(name);
                let saves = matches!(name, "Save" | "SaveWithoutHideParts" | "Load");
                let done = if saves && library == b"GUIEngine" && self.rules.two_engines {
                    truth(true)?
                } else {
                    self.function(name, desk, fonts)?
                };
                let Some(answer) = done else {
                    return Ok(None);
                };
                for number in std::mem::take(&mut self.scene.gone) {
                    self.input.forget(number);
                    self.drop_film(desk, number)?;
                }
                desk.over_again();
                answer
            }
        };
        self.answer = Some(answer);
        self.settle(desk, fonts)?;
        self.shelf.finish();
        Ok(self.answer.take())
    }
    /// Draws what changed and plays what is due, after a function is done.
    fn settle(&mut self, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Outcome<()> {
        while let Some(number) = self.stale.last().copied() {
            self.redraw(desk, fonts, number)?;
            self.stale.retain(|n| *n != number);
            desk.over_again();
        }
        while let Some(number) = self.stale_behind.last().copied() {
            std::mem::swap(&mut self.scene, &mut self.back);
            let done = self.redraw(desk, fonts, number);
            std::mem::swap(&mut self.scene, &mut self.back);
            done?;
            self.stale_behind.retain(|n| *n != number);
            desk.over_again();
        }
        self.play_cues(desk)
    }
    fn learn(&mut self, desk: &Desk<'_>) {
        if self.rules.known {
            return;
        }
        let program = &desk.machine.program;
        let library = |name: &[u8]| program.libraries.iter().find(|l| l.name == name);
        let engine = library(b"PartsEngine");
        let declares =
            |name: &[u8]| engine.is_some_and(|l| l.functions.iter().any(|f| f.name == name));
        self.rules = Rules {
            known: true,
            keeps_scenes: declares(b"SaveBackScene"),
            early_numbers: !program
                .functions
                .iter()
                .any(|f| f.name == b"PARTS_GetLayerIndex"),
            two_engines: engine.is_some() && library(b"GUIEngine").is_some(),
        };
        self.scene.stacked = declares(b"AddController");
        self.back.stacked = self.scene.stacked;
        self.scene.reset_controllers();
    }
    fn function(&mut self, name: &str, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        // The most used families come first.
        macro_rules! first {
            ($($call:expr),* $(,)?) => {
                $(if let done @ Some(_) = $call? { return Ok(done); })*
            };
        }
        first!(
            self.time(name, desk),
            self.messages(name, desk),
            self.pointing(name, desk),
            self.pictures(name, desk, fonts),
            self.texts(name, desk, fonts),
            self.text_questions(name, desk),
            self.motions(name, desk),
            self.builds(name, desk, fonts),
            self.widgets(name, desk),
            self.flats(name, desk),
            self.flashes(name, desk),
            self.whole(name, desk, fonts),
        );
        // Later games say Component where the earlier ones say Parts, or nothing.
        let short = name.replacen("Component", "", 1);
        let short = if short == name {
            name.replacen("Parts", "", 1)
        } else {
            short
        };
        self.values(&short, desk)
    }

    /// The functions that move the time on.
    fn time(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        if name == "UpdateInputState" {
            self.point(desk, desk.int(0)?.max(0))?;
            return nothing();
        }
        if !matches!(name, "Update" | "UpdateComponent" | "UpdateParts") {
            return Ok(None);
        }
        // One game puts two texts first.
        let from = if desk.is_text(0) { 2 } else { 0 };
        let passed = desk.int(from)?.max(0);
        let count = desk.count() - from;
        if count > 1 {
            self.windows_hidden = !desk.flag(desk.count() - 1)?;
        }
        if name != "UpdateParts" {
            self.back.update();
            self.scene.update();
        }
        if name == "UpdateComponent" && count == 1 {
            return nothing();
        }
        self.animate(passed);
        if name != "UpdateParts" {
            self.point(desk, passed)?;
            self.report_scrolling();
        }
        nothing()
    }
    fn animate(&mut self, passed: i32) {
        for number in self.scene.order.clone() {
            let Some(part) = self.scene.get_mut(number) else {
                continue;
            };
            let look = part.look;
            match &mut part.faces[look].body {
                Body::Loop(row) => _ = row.step(passed),
                Body::Flash(film) => _ = film.step(passed, &mut self.cues),
                Body::Flat(flat) => _ = flat.step(passed),
                _ => {}
            }
        }
    }
    fn report_scrolling(&mut self) {
        for number in self.scene.order.clone() {
            if !self.scene.visible(number, !self.windows_hidden) {
                continue;
            }
            if let Some(news) = self
                .scene
                .get_mut(number)
                .and_then(|p| p.bar())
                .and_then(|bar| bar.news())
            {
                self.tell(Some(number), Message::SCROLL, &news, false);
            }
        }
    }

    /// What is about all parts, or about whether there is one.
    fn whole(&mut self, name: &str, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        match name {
            "Init" => truth(true),
            "GetFreeSystemPartsNumber" | "GetFreeSystemPartsNumberNotSaved" | "GetFreeNumber" => {
                int(self.scene.free_number())
            }
            "IsExistParts" | "IsExist" => truth(self.scene.get(desk.int(0)?).is_some()),
            "Release" | "ReleaseParts" => {
                self.scene.release(desk.int(0)?);
                nothing()
            }
            "ReleaseAllWithoutSystem" if desk.count() > 0 => {
                let mine = |n: &i32| {
                    self.scene
                        .get(*n)
                        .is_some_and(|p| p.controller != scene::OVERLAY)
                };
                let numbers = self
                    .scene
                    .order
                    .iter()
                    .copied()
                    .filter(mine)
                    .collect::<Vec<_>>();
                for number in &numbers {
                    self.scene.release(*number);
                }
                self.scene.reset_controllers();
                add_to_row(desk, 0, numbers)?;
                nothing()
            }
            "ReleaseAll"
            | "ReleaseAllParts"
            | "ReleaseAllWithoutSystem"
            | "ReleaseAllPartsWithoutSystem" => {
                self.let_all_go();
                nothing()
            }
            "AddController" => int(self.scene.add_controller(desk.int(0)?)?),
            "RemoveController" => {
                let delegates = self.scene.remove_controller(desk.int(1)?)?;
                add_to_row(desk, 0, delegates)?;
                nothing()
            }
            "Save" | "SaveWithoutHideParts" | "SaveBackScene" => {
                let who = match name {
                    "Save" if self.rules.keeps_scenes => save::Who::All,
                    "Save" => save::Who::Wanted,
                    _ => save::Who::Seen,
                };
                let row = self.save(who).context("parts that cannot be written")?;
                desk.set_numbers(0, row)?;
                truth(true)
            }
            "Load" | "LoadBackScene" => {
                let row = desk.array(0)?;
                truth(self.load(desk, fonts, &row, name == "LoadBackScene")?)
            }
            "ClearBackScene" => {
                self.back.release_all();
                self.back.gone.clear();
                self.back.controllers = Default::default();
                nothing()
            }
            "ReleaseActivity" => self.close_activity(desk),
            "PartsFunc" => self.numbered_function(desk, fonts),
            _ => match name.strip_suffix("ForBackScene") {
                Some(name) => self.behind(name, desk, fonts),
                None => Ok(None),
            },
        }
    }
    /// Changes to a part of the scene that was kept; it is not made when it is missing.
    fn behind(&mut self, name: &str, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        let number = desk.int(0)?;
        if self.back.get(number).is_none() {
            return nothing();
        }
        match name {
            "SetFontColor" => {
                let Some(look) = look(desk, 4)? else {
                    return nothing();
                };
                let mut text = writing::setting(&self.back, number, look);
                text.style.color = color(desk, 1)?;
                self.write(desk, fonts, true, number, look, text)?;
            }
            "SetMulColor" => {
                let color = color(desk, 1)?;
                self.back.change(number, |p| p.multiply = color);
            }
            "SetAlpha" => {
                let alpha = byte(desk.int(1)?);
                self.back.change(number, |p| p.alpha = alpha);
            }
            "SetShow" => {
                let show = desk.flag(1)?;
                self.back.change(number, |p| p.show = show);
            }
            _ => return Ok(None),
        }
        nothing()
    }
    /// What a part has of its own: where it stands, how it looks, what it belongs to.
    fn values(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        let change = |parts: &mut Self, desk: &Desk<'_>, change: &dyn Fn(&mut Params)| -> Answer {
            parts.scene.change(desk.int(0)?, change);
            nothing()
        };
        match name {
            "SetPos" => {
                let at = [desk.real(1)? as i32, desk.real(2)? as i32];
                return change(self, desk, &|p| p.at = at);
            }
            "SetZ" | "SetPosZ" => {
                let z = desk.int(1)?;
                return change(self, desk, &|p| p.z = z);
            }
            "SetShow" => {
                let (number, show) = (desk.int(0)?, desk.flag(1)?);
                if self.scene.is_controller(number) {
                    self.scene.controllers.hidden[number as usize] = !show;
                    return nothing();
                }
                return change(self, desk, &|p| p.show = show);
            }
            "SetAlpha" => {
                let alpha = byte(desk.int(1)?);
                return change(self, desk, &|p| p.alpha = alpha);
            }
            "SetAddColor" => {
                let color = color(desk, 1)?;
                return change(self, desk, &|p| p.add = color);
            }
            "SetMultiplyColor" | "SetMulColor" => {
                let color = color(desk, 1)?;
                return change(self, desk, &|p| p.multiply = color);
            }
            "SetMagX" | "SetMagY" => {
                let (axis, scale) = (usize::from(name.ends_with('Y')), desk.real(1)?);
                return change(self, desk, &|p| p.scale[axis] = scale);
            }
            "SetRotateX" | "SetRotateY" | "SetRotateZ" => {
                let (axis, turn) = (usize::from(name.as_bytes()[9] - b'X'), desk.real(1)?);
                return change(self, desk, &|p| p.turn[axis] = turn);
            }
            "GetShow" | "IsShow" if self.scene.is_controller(desk.int(0)?) => {
                return truth(!self.scene.controllers.hidden[desk.int(0)? as usize]);
            }
            "GetDelegateIndex" => {
                return int(self.scene.get(desk.int(0)?).map_or(-1, |p| p.delegate));
            }
            "GetType" => {
                let part = self.scene.get(desk.int(0)?);
                let look = look(desk, 1)?;
                let code = part
                    .zip(look)
                    .and_then(|(p, look)| p.kind.code().or_else(|| p.faces[look].code()));
                return int(code.unwrap_or(-1));
            }
            "SetType" => {
                let (number, code) = (desk.int(0)?, desk.int(1)?);
                let Some(look) = look(desk, 2)? else {
                    return nothing();
                };
                if Kind::of_code(code).is_some() {
                    self.set_kind(number, code);
                } else {
                    let body = Body::of_code(code)
                        .with_context(|| format!("a part cannot be of the kind {code}"))?;
                    let origin = self.scene.part(number).origin;
                    let face = self.scene.part(number).face(look);
                    if face.code() != Some(code) || matches!(face.body, Body::None) {
                        *face = Face::new(body);
                        face.measure(origin);
                    }
                }
                return nothing();
            }
            // How large pictures of the screen are in saves of the older games is
            // settled when they are written.
            "SetThumbnailReductionSize" | "SetThumbnailMode" => return truth(true),
            "SetGroupNumber" | "SetGroupDecideOnCursor" | "SetGroupDecideClick" => {
                return truth(true);
            }
            "SetPixelDecide" | "SetResetTimerByChangeInputStatus" => return nothing(),
            // The host decides how pictures are scaled, and keys go to all parts.
            "StopSoundWithoutSystemSound" | "SetFocus" | "SetTextureFilterType" | "SetMipmap" => {
                return nothing();
            }
            "SetInputState" => {
                match look(desk, 1)? {
                    Some(look) if matches!(self.scene.part(desk.int(0)?).kind, Kind::Picture) => {
                        self.scene.part(desk.int(0)?).set_look(look);
                    }
                    Some(_) => {}
                    None => log::warn!("System4 parts: there is no state {}", desk.int(1)?),
                }
                return nothing();
            }
            _ => {}
        }
        let known = matches!(
            name,
            "SetDelegateIndex"
                | "SetDrawFilter"
                | "SetOriginPosMode"
                | "SetParentNumber"
                | "SetMessageWindowShowLink"
                | "SetAlphaClipperPartsNumber"
                | "SetAlphaClipper"
                | "GetX"
                | "GetY"
                | "GetPosX"
                | "GetPosY"
                | "GetZ"
                | "GetPosZ"
                | "GetShow"
                | "IsShow"
                | "GetAlpha"
                | "GetDrawFilter"
                | "GetAddColor"
                | "GetMultiplyColor"
                | "GetAddColorR"
                | "GetAddColorG"
                | "GetAddColorB"
                | "GetMulColorR"
                | "GetMulColorG"
                | "GetMulColorB"
                | "GetMagX"
                | "GetMagY"
                | "GetRotateX"
                | "GetRotateY"
                | "GetRotateZ"
                | "GetOriginPosMode"
                | "GetParentNumber"
                | "GetMessageWindowShowLink"
                | "IsMessageWindowShowLink"
                | "GetAlphaClipperPartsNumber"
                | "GetAlphaClipper"
                | "GetInputState"
                | "GetWidth"
                | "GetHeight"
                | "GetUpperLeftPosX"
                | "GetUpperLeftPosY"
        );
        if !known {
            return Ok(None);
        }
        let number = desk.int(0)?;
        let part = self.scene.part(number);
        let own = part.own;
        // Some declare a value with a fraction where others have a whole one.
        let returns = desk.returns;
        let value = |v: f32| {
            if returns == FLOAT {
                float(v)
            } else {
                int(v as i32)
            }
        };
        let colors = |desk: &mut Desk<'_>, color: [u8; 3]| -> Answer {
            for (i, c) in color.into_iter().enumerate() {
                desk.set(i + 1, c.into())?;
            }
            nothing()
        };
        let channel = |color: [u8; 3]| {
            int(color[b"RGB"
                .iter()
                .position(|c| name.as_bytes().last() == Some(c))
                .unwrap_or(0)]
            .into())
        };
        match name {
            "SetDelegateIndex" => part.delegate = desk.int(1)?,
            "SetDrawFilter" => part.filter = desk.int(1)?,
            "SetOriginPosMode" => {
                part.origin = desk.int(1)?;
                part.measure();
            }
            "SetParentNumber" => {
                part.wants = Some(desk.int(1)?);
                self.scene.touch(number);
            }
            "SetMessageWindowShowLink" => part.window = desk.flag(1)?,
            "SetAlphaClipperPartsNumber" | "SetAlphaClipper" => {
                part.own.clipper = desk.int(1)?;
                self.scene.touch(number);
            }
            "GetX" | "GetPosX" => return value(own.at[0] as f32),
            "GetY" | "GetPosY" => return value(own.at[1] as f32),
            "GetZ" | "GetPosZ" => return int(own.z),
            "GetShow" | "IsShow" => return truth(own.show),
            "GetAlpha" => return int(own.alpha.into()),
            "GetDrawFilter" => return int(part.filter),
            "GetAddColor" => return colors(desk, own.add),
            "GetMultiplyColor" => return colors(desk, own.multiply),
            "GetAddColorR" | "GetAddColorG" | "GetAddColorB" => return channel(own.add),
            "GetMulColorR" | "GetMulColorG" | "GetMulColorB" => return channel(own.multiply),
            "GetMagX" => return float(own.scale[0]),
            "GetMagY" => return float(own.scale[1]),
            "GetRotateX" => return float(own.turn[0]),
            "GetRotateY" => return float(own.turn[1]),
            "GetRotateZ" => return float(own.turn[2]),
            "GetOriginPosMode" => return int(part.origin),
            "GetParentNumber" => return int(part.parent.unwrap_or(-1)),
            "GetMessageWindowShowLink" | "IsMessageWindowShowLink" => return truth(part.window),
            "GetAlphaClipperPartsNumber" | "GetAlphaClipper" => return int(own.clipper),
            "GetInputState" => return int(self.input_state(number)),
            _ => {
                let Some(look) = look(desk, 1)? else {
                    return value(0.0);
                };
                let [w, h] = part.faces[look].size;
                let [x, y, _, _] = self.scene.hitbox(number, look);
                return value(match name {
                    "GetWidth" => w,
                    "GetHeight" => h,
                    "GetUpperLeftPosX" => x,
                    _ => y,
                } as f32);
            }
        }
        nothing()
    }
    /// Removes all parts; controllers and what is kept behind stay.
    fn let_all_go(&mut self) {
        self.scene.release_all();
        self.activities.clear();
        self.stale.clear();
    }
    fn drop_film(&mut self, desk: &mut Desk<'_>, part: i32) -> Result<()> {
        while let Some(at) = self.films.iter().position(|f| f.0 == part) {
            let (_, sprite) = self.films.remove(at);
            if let Some(sprites) = desk.bridge.sact.as_mut().and_then(|s| s.sprites.as_mut()) {
                sprites.delete(desk.owner, sprite, desk.host)?;
            }
        }
        Ok(())
    }

    /// Brings the scene up to date, before the game shows it.
    pub(super) fn paint(&mut self, desk: &mut Desk<'_>, film: Option<Film<'_>>) -> Result<()> {
        if !self.rules.known {
            return Ok(());
        }
        self.painter.paint(
            desk,
            &mut self.shelf,
            [&self.scene, &self.back],
            !self.windows_hidden,
            film,
        )?;
        self.digits.retain(|d| Arc::strong_count(d) > 1);
        self.shelf.sweep(desk)
    }
    pub(super) fn paths(&self) -> impl Iterator<Item = &String> {
        self.shelf.paths()
    }
    /// The call in progress is given up.
    pub(super) fn cancel(&mut self) {
        self.answer = None;
        self.cooked.clear();
        self.looked = 0;
        self.shelf.finish();
    }
}
fn byte(value: i32) -> u8 {
    value.clamp(0, 255) as u8
}
fn color(desk: &Desk<'_>, from: usize) -> Result<[u8; 3]> {
    Ok(desk.ints(from)?.map(byte))
}
/// Puts numbers behind those that an array has.
fn add_to_row(desk: &mut Desk<'_>, i: usize, numbers: Vec<i32>) -> Result<()> {
    if numbers.is_empty() {
        return Ok(());
    }
    let mut row = desk.array(i)?;
    row.extend(numbers);
    desk.set_numbers(i, row)
}
