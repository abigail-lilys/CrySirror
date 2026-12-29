//! The pointer and the keys on parts, the messages that tell scripts of them, and
//! the sounds that go with them.
use super::super::{Answer, Desk, Outcome, float, int, nothing, text, truth};
use super::{
    Parts,
    faces::look,
    scene::LOOKS,
    shelf::{exists, find},
    widgets::Kind,
};
use crate::{assets::Class, input::Input as Device};
use anyhow::Result;
use std::{collections::VecDeque, sync::Arc};

const LEFT_BUTTON: i32 = 1;

/// Something that happened, for a script to ask about.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Message {
    part: i32,
    delegate: i32,
    kind: i32,
    values: Vec<i32>,
    /// The values are yes or no.
    truths: bool,
}
impl Message {
    const ENTER: i32 = 1;
    const MOVE: i32 = 2;
    const LEAVE: i32 = 3;
    const WHEEL: i32 = 4;
    const CLICK: i32 = 5;
    const ON: i32 = 6;
    const DRAG_BEGIN: i32 = 7;
    const DRAGGING: i32 = 8;
    const DRAG_END: i32 = 9;
    const DROP_ENTER: i32 = 10;
    const DROP_ON: i32 = 11;
    const DROPPED: i32 = 12;
    const DROP_LEAVE: i32 = 13;
    const KEY_TRIGGER: i32 = 14;
    const KEY_DOWN: i32 = 15;
    const KEY_PRESS: i32 = 16;
    const KEY_UP: i32 = 17;
    pub(super) const SCROLL: i32 = 20;
    pub(super) const CHANGED: i32 = 22;
}
#[derive(Clone, Debug)]
struct Drag {
    part: i32,
    /// Where the part and the pointer were.
    from: [i32; 2],
    pointer: [i32; 2],
    moved: bool,
}
#[derive(Debug, Default)]
pub(super) struct Input {
    /// A script waits for the pointer.
    pub(super) began: bool,
    pointer: [i32; 2],
    down: bool,
    clicked: i32,
    pressed: Option<i32>,
    drag: Option<Drag>,
    drop: Option<i32>,
    keys: Vec<i32>,
    messages: VecDeque<Message>,
}
impl Input {
    /// Forgets a part that is gone.
    pub(super) fn forget(&mut self, part: i32) {
        if self.drag.as_ref().is_some_and(|d| d.part == part) {
            (self.drag, self.drop) = (None, None);
        }
        self.drop = self.drop.filter(|n| *n != part);
    }
}
/// A sound to be played once a call is done.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Cue {
    Sound(i32),
    Voice(i32),
    /// The bytes of a sound file.
    Wave(Arc<Vec<u8>>),
}

impl Parts {
    /// Puts a message on the queue of the games that have one.
    pub(super) fn tell(&mut self, part: Option<i32>, kind: i32, values: &[i32], truths: bool) {
        if !self.scene.stacked {
            return;
        }
        let delegate = part
            .and_then(|n| self.scene.get(n))
            .map_or(-1, |p| p.delegate);
        let message = Message {
            part: part.unwrap_or(0),
            delegate,
            kind,
            values: values.to_vec(),
            truths,
        };
        self.input.messages.push_back(message);
    }
    pub(super) fn messages(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        let first = self.input.messages.front();
        let value = |truths: bool| -> Result<i32> {
            let at = usize::try_from(desk.int(0)?).unwrap_or(usize::MAX);
            Ok(first
                .filter(|m| m.truths == truths)
                .and_then(|m| m.values.get(at))
                .copied()
                .unwrap_or(0))
        };
        match name {
            "ReleaseMessage" => {
                self.input.messages.clear();
                nothing()
            }
            "PopMessage" => {
                self.input.messages.pop_front();
                nothing()
            }
            "GetMessageType" => int(first.map_or(0, |m| m.kind)),
            "GetMessagePartsNumber" => int(first.map_or(0, |m| m.part)),
            "GetMessageDelegateIndex" => int(first.map_or(-1, |m| m.delegate)),
            "GetMessageVariableCount" => int(first.map_or(0, |m| m.values.len() as i32)),
            "GetMessageVariableType" => {
                let at = usize::try_from(desk.int(0)?).unwrap_or(usize::MAX);
                int(first
                    .filter(|m| at < m.values.len())
                    .map_or(0, |m| if m.truths { 3 } else { 1 }))
            }
            "GetMessageVariableInt" => int(value(false)?),
            "GetMessageVariableBool" => int(value(true)?),
            "GetMessageVariableFloat" => float(0.0),
            "GetMessageVariableString" if desk.count() > 1 => {
                desk.set_text(1, Vec::new())?;
                nothing()
            }
            "GetMessageVariableString" => text(Vec::new()),
            _ => Ok(None),
        }
    }
    pub(super) fn pointing(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "BeginInput" | "BeginClick" => self.input.began = true,
            "EndInput" | "EndClick" => {
                for number in self.scene.order.clone() {
                    if self
                        .scene
                        .part(number)
                        .bar()
                        .is_some_and(|bar| bar.let_go())
                    {
                        self.stale.push(number);
                    }
                }
                self.input.began = false;
                self.input.clicked = 0;
                self.input.keys.clear();
                (self.input.drag, self.input.drop) = (None, None);
            }
            "GetClickPartsNumber" | "GetClickNumber" => return int(self.input.clicked),
            "IsCursorIn" => {
                let [number, x, y] = desk.ints(0)?;
                return truth(
                    look(desk, 3)?.is_some_and(|look| self.scene.hit(number, look, [x, y])),
                );
            }
            "SetPassCursor" => self.scene.part(desk.int(0)?).pass_cursor = desk.flag(1)?,
            "GetPartsPassCursor" => return truth(self.scene.part(desk.int(0)?).pass_cursor),
            "SetClickable" => self.scene.part(desk.int(0)?).clickable = desk.flag(1)?,
            "GetPartsClickable" => return truth(self.scene.part(desk.int(0)?).clickable),
            "SetDrag" => self.scene.part(desk.int(0)?).draggable = desk.flag(1)?,
            "GetPartsDrag" => return truth(self.scene.part(desk.int(0)?).draggable),
            "SetOnCursorShowLinkPartsNumber" => {
                let [number, link] = desk.ints(0)?;
                self.scene.part(number).linked_to = Some(link);
                self.scene.part(link).linked_from = Some(number);
            }
            "GetOnCursorShowLinkPartsNumber" => {
                return int(self.scene.part(desk.int(0)?).linked_to.unwrap_or(-1));
            }
            "SetPartsOnCursorSoundNumber" | "SetPartsClickSoundNumber" | "SetSoundNumber" => {
                let [number, sound] = desk.ints(0)?;
                // The third form names the look that the sound goes with.
                let which = match name {
                    "SetPartsOnCursorSoundNumber" => 0,
                    "SetPartsClickSoundNumber" => 1,
                    _ => usize::from(look(desk, 2)? == Some(2)),
                };
                if sound >= 0 && exists(desk, Class::Sound, sound)?.is_none() {
                    log::warn!("System4 parts: there is no sound {sound}");
                    return truth(false);
                }
                self.scene.part(number).sounds[which] = sound;
                return truth(true);
            }
            "GetSoundNumber" => {
                let which = usize::from(look(desk, 1)? == Some(2));
                return int(self.scene.part(desk.int(0)?).sounds[which]);
            }
            "SetSoundName" => {
                if let Some(look) = look(desk, 2)? {
                    self.scene.part(desk.int(0)?).sound_names[look] = desk.text(1)?;
                }
            }
            "GetSoundName" => {
                let at = desk.count() - 1;
                let name = look(desk, at)?.map(|look| {
                    self.scene.part(desk.int(0).unwrap_or(0)).sound_names[look].clone()
                });
                if at > 1 {
                    desk.set_text(1, name.unwrap_or_default())?;
                    return nothing();
                }
                return text(name.unwrap_or_default());
            }
            // A sound for a click beside everything: the original's is not known well
            // enough to say when it plays.
            "SetClickMissSoundNumber" | "SetClickMissSoundName" => {}
            _ => return Ok(None),
        }
        truth(true)
    }
    /// Takes in what the pointer and the keys did since the last time.
    pub(super) fn point(&mut self, desk: &mut Desk<'_>, passed: i32) -> Result<()> {
        let observation = desk.host.input_observation(desk.owner)?;
        // Without a pointer, as on a touch screen between touches, it stays where it was.
        let pointer = Device::pointer(observation).map_or(self.input.pointer, |(at, _)| at);
        let keys = &desk.bridge.input;
        let held = |code: i32| keys.key(code).is_ok_and(|v| v != 0);
        let down = held(LEFT_BUTTON);
        let wheel = keys.wheel();
        let keys = if self.input.began && self.scene.stacked {
            (1..256).filter(|c| held(*c)).collect()
        } else {
            vec![]
        };
        self.point_at(pointer, down, keys, wheel, passed);
        Ok(())
    }
    pub(super) fn point_at(
        &mut self,
        pointer: [i32; 2],
        down: bool,
        keys: Vec<i32>,
        wheel: [i32; 2],
        passed: i32,
    ) {
        let was = std::mem::replace(&mut self.input.down, down);
        let last = std::mem::replace(&mut self.input.pointer, pointer);
        if self.input.began && self.scene.stacked {
            self.type_keys(keys, wheel);
        }
        let (mut covered, mut taken) = (false, false);
        for number in self.scene.order.clone().into_iter().rev() {
            self.point_part(
                number,
                [last, pointer],
                [was, down],
                passed,
                &mut covered,
                &mut taken,
            );
        }
        self.drag([last, pointer], down);
        if was && !down {
            let drag = self.input.drag.take();
            if let Some(drag) = &drag {
                if drag.moved && self.scene.get(drag.part).is_some_and(|p| p.draggable) {
                    self.tell(Some(drag.part), Message::DRAG_END, &[], false);
                }
                if let Some(target) = self.input.drop {
                    self.tell(
                        Some(target),
                        Message::DROPPED,
                        &[drag.part, pointer[0], pointer[1]],
                        false,
                    );
                    self.tell(Some(target), Message::DROP_LEAVE, &[drag.part], false);
                }
            }
            (self.input.drop, self.input.pressed) = (None, None);
        }
    }
    fn type_keys(&mut self, keys: Vec<i32>, wheel: [i32; 2]) {
        let old = std::mem::replace(&mut self.input.keys, keys.clone());
        for code in 1..256 {
            let (was, is) = (old.contains(&code), keys.contains(&code));
            let kinds: &[i32] = match (was, is) {
                (false, true) => &[Message::KEY_TRIGGER, Message::KEY_DOWN, Message::KEY_PRESS],
                (true, true) => &[Message::KEY_DOWN],
                (true, false) => &[Message::KEY_UP],
                (false, false) => &[],
            };
            for kind in kinds {
                self.tell(None, *kind, &[code], false);
            }
        }
        if wheel != [0, 0] {
            self.tell(None, Message::WHEEL, &wheel, false);
        }
    }
    fn sound(&mut self, number: i32, look: usize) {
        let Some(part) = self.scene.get(number) else {
            return;
        };
        let (sound, name) = (part.sounds[look - 1], part.sound_names[look].clone());
        if sound >= 0 {
            self.cues.push(Cue::Sound(sound));
        }
        if !name.is_empty() {
            self.named_cues.push(name);
        }
    }
    fn point_part(
        &mut self,
        number: i32,
        [last, pointer]: [[i32; 2]; 2],
        [was, down]: [bool; 2],
        passed: i32,
        covered: &mut bool,
        taken: &mut bool,
    ) {
        let on = !*covered
            && self.scene.visible(number, !self.windows_hidden)
            && self.scene.hit(number, 0, pointer);
        let began = self.input.began;
        let visible = self.scene.visible(number, !self.windows_hidden);
        let Some(part) = self.scene.get_mut(number) else {
            return;
        };
        let was_on = std::mem::replace(&mut part.hovered, on);
        *covered |= on && !part.pass_cursor;
        let (at, offset) = (part.all.at, part.faces[0].offset);
        if let Some(bar) = part.bar() {
            let axis = usize::from(!bar.across);
            let begins = began && down && !was && !*taken;
            let changed = bar.pointer(
                pointer[axis] - at[axis] - offset[axis],
                on,
                down && began && visible,
                begins,
                passed,
            );
            *taken |= begins && on;
            if changed {
                self.stale.push(number);
            }
            return;
        }
        if !began {
            return;
        }
        let [x, y] = pointer;
        if on && !was_on {
            part.hover_time = 0;
        }
        let time = part.hover_time;
        part.hover_time = time.saturating_add(if on { passed } else { 0 });
        let (button, check) = (
            matches!(part.kind, Kind::Button(_)),
            matches!(part.kind, Kind::Check(_)),
        );
        let clickable = button || check || part.clickable;
        let enabled = !matches!(&part.kind, Kind::Button(b) if !b.enabled);
        let takes_clicks = clickable || !part.pass_cursor;
        let from = part.own.at;
        if on != was_on {
            self.tell(
                Some(number),
                if on { Message::ENTER } else { Message::LEAVE },
                &pointer,
                false,
            );
        }
        if !on {
            self.scene.part(number).set_look(0);
            return;
        }
        self.tell(Some(number), Message::ON, &[x, y, time], false);
        if pointer != last {
            self.tell(Some(number), Message::MOVE, &pointer, false);
        }
        if !takes_clicks || *taken {
            if !was_on {
                self.sound(number, 1);
            }
            self.scene.part(number).set_look(1);
            return;
        }
        if down && !was {
            self.input.pressed = Some(number);
            *taken = true;
            self.input.drag = Some(Drag {
                part: number,
                from,
                pointer,
                moved: false,
            });
            self.tell(Some(number), Message::KEY_TRIGGER, &[LEFT_BUTTON], false);
        }
        let mine = self.input.pressed == Some(number);
        if was && down && mine {
            self.tell(Some(number), Message::KEY_DOWN, &[LEFT_BUTTON], false);
        }
        if down && mine {
            self.scene.part(number).set_look(2);
        } else {
            if !was_on {
                self.sound(number, 1);
            }
            self.scene.part(number).set_look(1);
        }
        if !clickable || !was || down || !mine {
            return;
        }
        self.sound(number, 2);
        if !button && !check {
            self.input.clicked = number;
        }
        if enabled {
            self.tell(Some(number), Message::CLICK, &[x, y, LEFT_BUTTON], false);
        }
        self.tell(Some(number), Message::KEY_UP, &[LEFT_BUTTON], false);
        if check {
            let on =
                matches!(self.scene.get(number).map(|p| &p.kind), Some(Kind::Check(c)) if c.on);
            self.set_on(number, !on);
        }
    }
    fn drag(&mut self, [last, pointer]: [[i32; 2]; 2], down: bool) {
        let Some(drag) = self.input.drag.clone().filter(|_| down && last != pointer) else {
            return;
        };
        let number = drag.part;
        if self.scene.get(number).is_some_and(|p| p.draggable) {
            let to = [0, 1].map(|i| drag.from[i].saturating_add(pointer[i] - drag.pointer[i]));
            self.scene.change(number, |p| p.at = to);
            if !drag.moved {
                self.tell(Some(number), Message::DRAG_BEGIN, &[], false);
            }
            self.tell(
                Some(number),
                Message::DRAGGING,
                &[drag.pointer[0], drag.pointer[1], pointer[0], pointer[1]],
                false,
            );
            if let Some(drag) = &mut self.input.drag {
                drag.moved = true;
            }
        } else if !drag.moved {
            return;
        }
        let mut target = None;
        for other in self.scene.order.iter().rev().filter(|n| **n != number) {
            if self.scene.hit(*other, 0, pointer) {
                target = Some(*other);
                if self.scene.get(*other).is_some_and(|p| !p.pass_cursor) {
                    break;
                }
            }
        }
        let old = std::mem::replace(&mut self.input.drop, target);
        if old != target {
            if let Some(old) = old {
                self.tell(Some(old), Message::DROP_LEAVE, &[number], false);
            }
            if let Some(new) = target {
                self.tell(Some(new), Message::DROP_ENTER, &[number], false);
            }
        } else if let Some(target) = target {
            self.tell(
                Some(target),
                Message::DROP_ON,
                &[number, pointer[0], pointer[1]],
                false,
            );
        }
    }
    /// The look that a script sees, which is that of the pointer for controls.
    pub(super) fn input_state(&self, number: i32) -> i32 {
        let look = self.scene.get(number).map_or(0, |p| match &p.kind {
            Kind::Picture => p.look.min(LOOKS - 1),
            Kind::Button(_) | Kind::Check(_) | Kind::Scroll(_) => usize::from(p.hovered),
            Kind::Layout(_) | Kind::Radio(_) => 0,
        });
        look as i32 + 1
    }

    pub(super) fn cue_called(&mut self, desk: &Desk<'_>, name: &[u8]) -> Result<Option<Cue>> {
        if let Some(number) = find(desk, Class::Sound, name)? {
            return Ok(Some(Cue::Sound(number)));
        }
        let voice = find(desk, Class::Voice, name)?;
        if voice.is_none() && !name.is_empty() {
            log::warn!(
                "System4 parts: there is no sound {}",
                desk.code_page().readable(name)
            );
        }
        Ok(voice.map(Cue::Voice))
    }
    /// Plays what the call has queued, each on a channel of its own.
    pub(super) fn play_cues(&mut self, desk: &mut Desk<'_>) -> Outcome<()> {
        for name in std::mem::take(&mut self.named_cues) {
            let cue = self.cue_called(desk, &name)?;
            self.cues.extend(cue);
        }
        while let Some(cue) = self.cues.first().cloned() {
            // Channels of sounds that have ended are used again.
            while let Some(channel) = self.channels.get(self.looked).copied() {
                if desk.sound("Sound_IsPlay", &[channel])? == 0 {
                    desk.sound("Sound_Unprepare", &[channel])?;
                    self.channels.remove(self.looked);
                } else {
                    self.looked += 1;
                }
                desk.over_again();
            }
            let channel = desk.sound("Sound_GetUnuseChannel", &[])?;
            let ready = match cue {
                Cue::Sound(number) => desk.sound("Sound_Prepare", &[channel, number])?,
                Cue::Wave(file) => desk.sound_file(channel, &file)?,
                Cue::Voice(number) => match desk.numbered(Class::Voice, number)? {
                    Some(file) => desk.sound_file(channel, &file)?,
                    None => 0,
                },
            };
            if ready != 0 {
                desk.sound("Sound_Play", &[channel])?;
                self.channels.push(channel);
            }
            self.looked = 0;
            self.cues.remove(0);
            desk.over_again();
        }
        Ok(())
    }
}
