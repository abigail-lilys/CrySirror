//! Buttons, check boxes, scroll bars and boxes that set out what is in them.
use super::super::{
    Answer, Canvas, Desk, Outcome,
    canvas::Mode,
    float,
    fonts::{Fonts, Setting, Style},
    int, nothing, truth,
};
use super::{
    Parts,
    faces::{Body, Face, answer_text, font},
    input::Message,
    scene::{LOOKS, Part, Scene, align},
    shelf::find,
};
use crate::assets::Class;
use anyhow::Result;
use std::sync::Arc;

#[derive(Debug, Default)]
pub(super) enum Kind {
    #[default]
    Picture,
    Button(Box<Button>),
    Check(Box<Check>),
    Scroll(Box<Scroll>),
    Layout(Layout),
    /// Check boxes of which one is on.
    Radio(Vec<i32>),
}
impl Kind {
    pub(super) fn code(&self) -> Option<i32> {
        Some(match self {
            Self::Picture => return None,
            Self::Button(_) => 0,
            Self::Check(_) => 1,
            Self::Scroll(s) => 2 + i32::from(s.across),
            Self::Layout(_) => 8,
            Self::Radio(_) => 9,
        })
    }
    pub(super) fn of_code(code: i32) -> Option<Self> {
        Some(match code {
            0 => Self::Button(Box::default()),
            1 => Self::Check(Box::default()),
            2 | 3 => Self::Scroll(Box::new(Scroll::new(code == 3))),
            8 => Self::Layout(Layout::default()),
            9 => Self::Radio(Vec::new()),
            _ => return None,
        })
    }
    pub(super) fn scroll(&self) -> Option<&Scroll> {
        if let Self::Scroll(scroll) = self {
            Some(scroll)
        } else {
            None
        }
    }
    fn trim(&mut self) -> Option<&mut Trim> {
        match self {
            Self::Button(button) => Some(&mut button.trim),
            Self::Check(check) => Some(&mut check.trim),
            _ => None,
        }
    }
}
/// The outside of a button or a check box.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Trim {
    pub(super) size: [i32; 2],
    pub(super) color: [i32; 3],
    pub(super) style: Style,
    /// Pictures and flats have these names with an ending for every look.
    pub(super) cg: Vec<u8>,
    pub(super) flat: Vec<u8>,
    pub(super) text: Vec<u8>,
    pub(super) align: i32,
    pub(super) line_space: i32,
}
impl Trim {
    fn new(size: [i32; 2], color: [u8; 3], align: i32) -> Self {
        Self {
            size,
            color: [200; 3],
            style: Style {
                color,
                ..Default::default()
            },
            cg: Vec::new(),
            flat: Vec::new(),
            text: Vec::new(),
            align,
            line_space: 0,
        }
    }
    fn shade(&self, by: i32) -> [u8; 4] {
        let [r, g, b] = self.color.map(|c| c.saturating_add(by).clamp(0, 255) as u8);
        [r, g, b, 255]
    }
    fn label(&self) -> Setting {
        let s = self.style;
        let (size, edge) = (s.size as i32, s.bold.max(s.edge).max(0.0).ceil() as i32);
        let mut label = Setting::new(s, self.text.clone());
        label.line_height = Some(size + size % 2 + 2 * edge.min(size));
        label.line_space = self.line_space;
        label
    }
    /// A plain look, for a button without a picture.
    fn background(&self, look: usize) -> Result<Option<Canvas>> {
        let [w, h] = self.size;
        if w <= 0 || h <= 0 {
            return Ok(None);
        }
        let [top, bottom, light, dark] = [
            [10, -10, 40, -90],
            [40, 20, 40, -90],
            [0, -20, -50, 40],
            [40, 30, 30, 40],
        ][look];
        let mut out = Canvas::new([w as u32, h as u32], self.shade((top + bottom) / 2))?;
        if w > 7 && h > 7 {
            let (light, dark) = (self.shade(light), self.shade(dark));
            for (rect, color) in [
                ([0, 0, w, 2], light),
                ([0, h - 2, w, 2], dark),
                ([0, 2, 1, h - 3], light),
                ([1, 2, 1, h - 4], light),
                ([w - 2, 2, 1, h - 4], dark),
                ([w - 1, 1, 1, h - 3], dark),
            ] {
                out.fill(rect, color, Mode::Color);
            }
        }
        Ok(Some(out))
    }
}
#[derive(Clone, Debug)]
pub(super) struct Button {
    pub(super) trim: Trim,
    pub(super) enabled: bool,
}
impl Default for Button {
    fn default() -> Self {
        Self {
            trim: Trim::new([200, 30], [0; 3], 5),
            enabled: true,
        }
    }
}
#[derive(Clone, Debug)]
pub(super) struct Check {
    pub(super) trim: Trim,
    pub(super) on: bool,
    /// Looks like a button that stays down.
    pub(super) button: bool,
}
impl Default for Check {
    fn default() -> Self {
        Self {
            trim: Trim::new([16, 16], [255; 3], 4),
            on: false,
            button: false,
        }
    }
}
/// The ending of a name in the encoding of the game.
fn native(desk: &Desk<'_>, text: &str) -> Vec<u8> {
    desk.code_page().encode(text).unwrap_or_default()
}
/// The endings of names: at rest, with the pointer on it, pressed, not to be used.
const LOOK_NAMES: [&str; 4] = ["／通常", "／オン", "／ダウン", "／無効"];

/// Where the pointer is on a scroll bar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Spot {
    #[default]
    None,
    Back,
    Forth,
    Thumb,
    Track,
}
#[derive(Debug, Default)]
struct Art {
    buttons: [[Option<Arc<Canvas>>; 4]; 2],
    thumb: [Option<Arc<Canvas>>; 3],
    track: Option<Arc<Canvas>>,
}
#[derive(Clone, Debug)]
pub(super) struct Scroll {
    pub(super) across: bool,
    pub(super) length: i32,
    pub(super) thick: i32,
    /// The lengths of the two buttons.
    pub(super) ends: [i32; 2],
    pub(super) total: i32,
    pub(super) view: i32,
    pub(super) at: i32,
    pub(super) step: i32,
    pub(super) rate: f32,
    pub(super) cg: Vec<u8>,
    art: Option<Arc<Art>>,
    thumb: i32,
    over: Spot,
    pressed: Spot,
    press_from: i32,
    press_rate: f32,
    repeat: i32,
    told: (i32, f32),
}
impl Scroll {
    pub(super) fn new(across: bool) -> Self {
        Self {
            across,
            length: 256,
            thick: 24,
            ends: [24; 2],
            total: 100,
            view: 1,
            at: 0,
            step: 1,
            rate: 0.0,
            cg: Vec::new(),
            art: None,
            thumb: 0,
            over: Spot::None,
            pressed: Spot::None,
            press_from: 0,
            press_rate: 0.0,
            repeat: 0,
            told: (0, 0.0),
        }
    }
    fn most(&self) -> i32 {
        self.total.saturating_sub(self.view).max(0)
    }
    fn track(&self) -> i32 {
        self.length - self.ends[0] - self.ends[1]
    }
    fn travel(&self) -> i32 {
        self.track() - self.thumb
    }
    fn thumb_at(&self) -> i32 {
        self.ends[0] + ((self.travel() as f32 * self.rate) as i32).max(0)
    }
    fn dragged(&self) -> bool {
        matches!(self.pressed, Spot::Thumb | Spot::Track)
    }
    pub(super) fn size(&self) -> [i32; 2] {
        if self.across {
            [self.length, self.thick]
        } else {
            [self.thick, self.length]
        }
    }
    pub(super) fn go(&mut self, at: i32) {
        self.at = at.clamp(0, self.most());
        self.rate = if self.most() == 0 {
            1.0
        } else {
            self.at as f32 / self.most() as f32
        };
    }
    pub(super) fn go_rate(&mut self, rate: f32) {
        self.rate = if rate.is_nan() {
            0.0
        } else {
            rate.clamp(0.0, 1.0)
        };
        self.at = (self.most() as f32 * self.rate) as i32;
    }
    /// Works out the length of the thumb, and of the whole when it is too short for it.
    fn fit(&mut self) {
        let art = self.art.as_ref().and_then(|a| a.thumb[0].as_ref());
        self.thumb = if self.most() == 0 {
            0
        } else if let Some(art) = art {
            if self.across {
                art.width()
            } else {
                art.height()
            }
        } else {
            ((self.track() as f32 / self.total.max(1) as f32 * self.view as f32) as i32).max(16)
        };
        self.length = self.length.max(self.ends[0] + self.ends[1] + self.thumb);
    }
    fn spot(&self, at: i32) -> Spot {
        let thumb = self.thumb_at();
        match at {
            at if at < self.ends[0] => Spot::Back,
            at if at >= self.length - self.ends[1] => Spot::Forth,
            at if (thumb..thumb + self.thumb).contains(&at) => Spot::Thumb,
            _ => Spot::Track,
        }
    }
    fn by_button(&mut self) {
        let step = if self.pressed == Spot::Back {
            self.step.saturating_neg()
        } else {
            self.step
        };
        self.go(self.at.saturating_add(step));
    }
    /// Lets go of everything; says whether that changed the look.
    pub(super) fn let_go(&mut self) -> bool {
        let old = (self.over, self.pressed);
        (self.over, self.pressed) = (Spot::None, Spot::None);
        old != (Spot::None, Spot::None)
    }
    /// What the pointer does here, `at` pixels from the beginning. Says whether the
    /// look changed.
    pub(super) fn pointer(
        &mut self,
        at: i32,
        on: bool,
        down: bool,
        begins: bool,
        passed: i32,
    ) -> bool {
        let old = (self.over, self.pressed, self.at, self.rate);
        self.over = if on { self.spot(at) } else { Spot::None };
        if !down {
            self.pressed = Spot::None;
        } else if begins && on && self.most() > 0 {
            (self.pressed, self.press_from, self.repeat) = (self.over, at, 500);
            if self.pressed == Spot::Track && self.travel() > 0 {
                self.go_rate((at - self.ends[0] - self.thumb / 2) as f32 / self.travel() as f32);
            }
            self.press_rate = self.rate;
            if matches!(self.pressed, Spot::Back | Spot::Forth) {
                self.by_button();
            }
        } else if self.dragged() && self.travel() > 0 {
            self.go_rate(self.press_rate + (at - self.press_from) as f32 / self.travel() as f32);
        } else if matches!(self.pressed, Spot::Back | Spot::Forth) {
            self.repeat = self.repeat.saturating_sub(passed.max(0));
            if self.repeat < 0 {
                if on && self.over == self.pressed {
                    self.by_button();
                }
                self.repeat = 80;
            }
        }
        old != (self.over, self.pressed, self.at, self.rate)
    }
    /// The place, when a script has not heard of it yet.
    pub(super) fn news(&mut self) -> Option<[i32; 2]> {
        let now = (self.at, self.rate);
        (std::mem::replace(&mut self.told, now) != now).then(|| [self.at, self.most()])
    }
    fn draw(&self) -> Result<Option<Canvas>> {
        if self.thick <= 0 || self.length <= 0 {
            return Ok(None);
        }
        let none = Art::default();
        let art = self.art.as_deref().unwrap_or(&none);
        let button = |n: usize, spot| {
            let look = match () {
                () if self.most() == 0 => 3,
                () if self.pressed == spot => 2,
                () if self.over == spot => 1,
                () => 0,
            };
            art.buttons[n][look].as_ref()
        };
        let look = if self.dragged() {
            2
        } else {
            usize::from(self.over == Spot::Thumb)
        };
        let end = self.length - self.ends[1];
        let mut pieces = vec![
            (self.ends[0], self.track(), art.track.as_ref(), 200u8),
            (0, self.ends[0], button(0, Spot::Back), 150),
            (end, self.ends[1], button(1, Spot::Forth), 150),
        ];
        if self.most() > 0 {
            pieces.push((self.thumb_at(), self.thumb, art.thumb[look].as_ref(), 150));
        }
        let place = |at: i32| if self.across { [at, 0] } else { [0, at] };
        // Pictures may be larger than the bar.
        let mut size = self.size();
        for (at, _, art, _) in &pieces {
            if let Some(art) = art {
                let [x, y] = place(*at);
                size = [size[0].max(x + art.width()), size[1].max(y + art.height())];
            }
        }
        let mut out = Canvas::new(size.map(|n| n as u32), [0; 4])?;
        for (at, length, art, shade) in pieces.into_iter().filter(|p| p.1 > 0) {
            let [x, y] = place(at);
            match art {
                Some(art) => out.copy([x, y], art, art.bounds(), Mode::Both),
                None => {
                    let [w, h] = if self.across {
                        [length, self.thick]
                    } else {
                        [self.thick, length]
                    };
                    out.fill([x, y, w, h], [shade, shade, shade, 255], Mode::Both);
                }
            }
        }
        Ok(Some(out))
    }
}

/// A box that puts what belongs to it in rows or columns.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Layout {
    /// 0 leaves everything in its place, 1 goes down, 2 goes across.
    pub(super) way: i32,
    pub(super) wrap: Option<i32>,
    /// Kept while the box does not wrap.
    pub(super) wrap_size: i32,
    pub(super) align: i32,
    /// Top, bottom, left, right.
    pub(super) padding: [i32; 4],
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            way: 1,
            wrap: None,
            wrap_size: 0,
            align: 1,
            padding: [0; 4],
        }
    }
}
pub(super) fn lay_out(scene: &mut Scene, number: i32) {
    let Some((Kind::Layout(layout), origin, children)) = scene
        .get(number)
        .map(|p| (&p.kind, p.origin, p.children.clone()))
    else {
        return;
    };
    let layout = layout.clone();
    if layout.way == 0 {
        return;
    }
    // Along the row first, then across it.
    let along = usize::from(layout.way == 1);
    let across = 1 - along;
    let items = children
        .into_iter()
        .filter_map(|n| {
            let part = scene.get(n)?;
            let [top, bottom, left, right] = part.margin;
            let [w, h] = part.faces[part.look].layout_size();
            Some((
                n,
                [w + left + right, h + top + bottom],
                [[left, top], [right, bottom]],
            ))
        })
        .collect::<Vec<_>>();
    let (mut row, mut longest, mut thickest, mut deep) = (0i32, 0, 0, 0);
    for (_, size, _) in &items {
        if row > 0 && layout.wrap.is_some_and(|wrap| row + size[along] > wrap) {
            (longest, deep) = (longest.max(row), deep + thickest);
            (row, thickest) = (0, 0);
        }
        row += size[along];
        thickest = thickest.max(size[across]);
    }
    let [top, bottom, left, right] = layout.padding;
    let mut total = [left + right, top + bottom];
    total[along] += longest.max(row);
    total[across] += deep + thickest;
    let mode = layout.align;
    // Whether each axis begins at its near end, its far end, or in between.
    let side = [(mode - 1).rem_euclid(3), (mode - 1).div_euclid(3)]
        .map(|n| if (1..=9).contains(&mode) { n } else { 1 });
    let far = side.map(|n| n == 2);
    let (whole, own) = (align(total, mode), align(total, origin));
    let start = [0, 1].map(|axis| {
        let [near, end] = [[left, right], [top, bottom]][axis];
        (if side[axis] == 0 { near } else { -end }) + whole[axis] - own[axis]
    });
    let mut at = start;
    let mut thickest = 0;
    for (n, size, margins) in items {
        let step = |axis: usize, by: i32| if far[axis] { -by } else { by };
        let after = (at[along] + step(along, size[along]) - start[along]).abs();
        if thickest > 0 && layout.wrap.is_some_and(|wrap| after > wrap) {
            at[across] += step(across, thickest);
            at[along] = start[along];
            thickest = 0;
        }
        let place = [0, 1].map(|axis| {
            at[axis]
                + match side[axis] {
                    0 => margins[0][axis],
                    2 => -margins[1][axis],
                    _ => 0,
                }
        });
        if let Some(part) = scene.get_mut(n) {
            part.own.at = place;
            if part.origin != mode {
                part.origin = mode;
                part.measure();
            }
        }
        at[along] += step(along, size[along]);
        thickest = thickest.max(size[across]);
    }
}
impl Part {
    /// Makes a part one of these kinds, unless it is that already.
    fn turn_into(&mut self, code: i32) -> bool {
        if self.kind.code() == Some(code) {
            return false;
        }
        if let Some(kind) = Kind::of_code(code) {
            let bar = kind.scroll().map(Scroll::size);
            self.become_kind(kind);
            if let Some(size) = bar {
                self.look = 0;
                (0..LOOKS).for_each(|look| self.resize(look, size));
            }
        }
        true
    }
    fn layout(&mut self) -> &mut Layout {
        self.turn_into(8);
        match &mut self.kind {
            Kind::Layout(layout) => layout,
            _ => unreachable!("just made one"),
        }
    }
    pub(super) fn bar(&mut self) -> Option<&mut Scroll> {
        if let Kind::Scroll(scroll) = &mut self.kind {
            Some(scroll)
        } else {
            None
        }
    }
}

impl Parts {
    /// Makes a part a control and has it drawn.
    pub(super) fn set_kind(&mut self, number: i32, code: i32) {
        if self.scene.part(number).turn_into(code) {
            self.stale.push(number);
        }
    }
    pub(super) fn widgets(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        for (word, code) in [
            ("Button", 0),
            ("CheckBox", 1),
            ("VScrollbar", 2),
            ("HScrollbar", 3),
        ] {
            let part = |start: &str| {
                name.strip_prefix(start)
                    .and_then(|rest| rest.strip_prefix(word))
            };
            let answer = if let Some(what) = part("Set") {
                let number = desk.int(0)?;
                self.set_kind(number, code);
                if code < 2 {
                    self.set_trim(what, number, desk)?
                } else {
                    self.set_scroll(what, number, desk)?
                }
            } else if let Some(what) = part("Get").or_else(|| part("Is")) {
                let number = desk.int(0)?;
                self.set_kind(number, code);
                if code < 2 {
                    self.get_trim(what, number, desk)?
                } else {
                    self.get_scroll(what, number, desk)?
                }
            } else {
                None
            };
            if answer.is_some() {
                return Ok(answer);
            }
        }
        match name {
            "CheckBoxChecked" => {
                let number = desk.int(0)?;
                self.set_kind(number, 1);
                self.set_on(number, desk.flag(1)?);
                truth(true)
            }
            _ => self.boxes(name, desk),
        }
    }
    fn set_trim(&mut self, what: &str, number: i32, desk: &mut Desk<'_>) -> Answer {
        let part = self.scene.part(number);
        match what {
            "OnCursorSoundNumber" => part.sounds[0] = desk.int(1)?,
            "ClickSoundNumber" => part.sounds[1] = desk.int(1)?,
            "Drag" => part.draggable = desk.flag(1)?,
            "PixelDecide" => {}
            "Enable" => {
                let on = desk.flag(1)?;
                if let Kind::Button(button) = &mut part.kind
                    && button.enabled != on
                {
                    button.enabled = on;
                    self.stale.push(number);
                }
            }
            _ => {
                let Some(trim) = part.kind.trim() else {
                    return Ok(None);
                };
                let old = trim.clone();
                match what {
                    "Size" => trim.size = desk.ints(1)?,
                    "Color" => trim.color = desk.ints(1)?,
                    "CGName" => trim.cg = desk.text(1)?,
                    "FlatName" => trim.flat = desk.text(1)?,
                    "Text" => trim.text = desk.text(1)?,
                    "FontProperty" => {
                        trim.style = Style {
                            weight: 400,
                            ..font(desk, 1)?
                        }
                    }
                    _ => return Ok(None),
                }
                if *trim != old {
                    self.stale.push(number);
                }
            }
        }
        truth(true)
    }
    fn get_trim(&mut self, what: &str, number: i32, desk: &mut Desk<'_>) -> Answer {
        let part = self.scene.part(number);
        match what {
            "OnCursorSoundNumber" => return int(part.sounds[0]),
            "ClickSoundNumber" => return int(part.sounds[1]),
            "Drag" => return truth(part.draggable),
            "PixelDecide" => return truth(false),
            _ => {}
        }
        match (&part.kind, what) {
            (Kind::Button(button), "Enable") => return truth(button.enabled),
            (Kind::Check(check), "Checked") => return truth(check.on),
            _ => {}
        }
        let Some(trim) = part.kind.trim() else {
            return Ok(None);
        };
        match what {
            "R" => int(trim.color[0]),
            "G" => int(trim.color[1]),
            "B" => int(trim.color[2]),
            "CGName" => give_text(desk, trim.cg.clone()),
            "FlatName" => give_text(desk, trim.flat.clone()),
            "Text" => give_text(desk, trim.text.clone()),
            "FontProperty" => {
                let style = trim.style;
                give_font(desk, 1, &style)
            }
            _ => Ok(None),
        }
    }
    fn set_scroll(&mut self, what: &str, number: i32, desk: &mut Desk<'_>) -> Answer {
        let part = self.scene.part(number);
        match what {
            "OnCursorSoundNumber" => part.sounds[0] = desk.int(1)?,
            "ClickSoundNumber" => part.sounds[1] = desk.int(1)?,
            _ => {
                let Some(bar) = part.bar() else {
                    return Ok(None);
                };
                match what {
                    "Size" => {
                        let [w, h] = desk.ints(1)?;
                        (bar.length, bar.thick) = if bar.across { (w, h) } else { (h, w) };
                    }
                    "UpHeight" | "LeftWidth" => bar.ends[0] = desk.int(1)?.max(0),
                    "DownHeight" | "RightWidth" => bar.ends[1] = desk.int(1)?.max(0),
                    "TotalSize" => bar.total = desk.int(1)?,
                    "ViewSize" => bar.view = desk.int(1)?,
                    "ScrollPos" => bar.go(desk.int(1)?),
                    "ScrollRate" => bar.go_rate(desk.real(1)?),
                    "MoveSizeByButton" => bar.step = desk.int(1)?,
                    "CGName" => (bar.cg, bar.art) = (desk.text(1)?, None),
                    _ => return Ok(None),
                }
                if matches!(what, "TotalSize" | "ViewSize") {
                    bar.go(bar.at);
                }
                self.stale.push(number);
            }
        }
        truth(true)
    }
    fn get_scroll(&mut self, what: &str, number: i32, desk: &mut Desk<'_>) -> Answer {
        let part = self.scene.part(number);
        let sounds = part.sounds;
        let Some(bar) = part.bar() else {
            return Ok(None);
        };
        match what {
            "OnCursorSoundNumber" => int(sounds[0]),
            "ClickSoundNumber" => int(sounds[1]),
            "UpHeight" | "LeftWidth" => int(bar.ends[0]),
            "DownHeight" | "RightWidth" => int(bar.ends[1]),
            "TotalSize" => int(bar.total),
            "ViewSize" => int(bar.view),
            "ScrollPos" => int(bar.at),
            "ScrollRate" => float(bar.rate),
            "MoveSizeByButton" => int(bar.step),
            "CGName" => give_text(desk, bar.cg.clone()),
            _ => Ok(None),
        }
    }
    fn boxes(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        const SIDES: [&str; 4] = ["Top", "Bottom", "Left", "Right"];
        if let Some(side) = name
            .strip_prefix("GetComponentMargin")
            .and_then(|s| SIDES.iter().position(|n| *n == s))
        {
            return int(self.scene.part(desk.int(0)?).margin[side]);
        }
        let number = || desk.int(0);
        let known = |scene: &Scene| -> Result<Option<Layout>> {
            Ok(match scene.get(number()?).map(|p| &p.kind) {
                Some(Kind::Layout(layout)) => Some(layout.clone()),
                _ => None,
            })
        };
        match name {
            "SetComponentMargin" => self.scene.part(number()?).margin = desk.ints(1)?,
            "GetLayoutBoxLayoutType" => return int(known(&self.scene)?.map_or(0, |l| l.way)),
            "GetLayoutBoxAlign" => return int(known(&self.scene)?.map_or(0, |l| l.align)),
            "IsLayoutBoxReturn" => {
                return truth(known(&self.scene)?.is_some_and(|l| l.wrap.is_some()));
            }
            "GetLayoutBoxReturnSize" => {
                let size = known(&self.scene)?.map_or(0, |l| l.wrap_size);
                return if desk.returns == 11 {
                    float(size as f32)
                } else {
                    int(size)
                };
            }
            "SetLayoutBoxLayoutType" => self.set_layout(
                number()?,
                Layout {
                    way: desk.int(1)?,
                    ..self.layout(number()?)
                },
            ),
            "SetLayoutBoxAlign" => self.set_layout(
                number()?,
                Layout {
                    align: desk.int(1)?,
                    ..self.layout(number()?)
                },
            ),
            "SetLayoutBoxReturn" => {
                let size = desk.exact(2)? as i32;
                let wrap = desk.flag(1)?.then_some(size);
                self.set_layout(
                    number()?,
                    Layout {
                        wrap,
                        wrap_size: size,
                        ..self.layout(number()?)
                    },
                );
            }
            _ => return Ok(None),
        }
        nothing()
    }
    pub(super) fn layout(&self, number: i32) -> Layout {
        match self.scene.get(number).map(|p| &p.kind) {
            Some(Kind::Layout(layout)) => layout.clone(),
            _ => Layout::default(),
        }
    }
    pub(super) fn set_layout(&mut self, number: i32, layout: Layout) {
        let old = self.scene.part(number).layout();
        if *old != layout {
            *old = layout;
            self.scene.touch(number);
        }
    }

    /// Switches a check box, and with it the others of its group.
    pub(super) fn set_on(&mut self, number: i32, on: bool) {
        self.switch(number, on, &mut Vec::new());
    }
    fn switch(&mut self, number: i32, on: bool, busy: &mut Vec<i32>) {
        let state = |parts: &mut Self| match parts.scene.get_mut(number).map(|p| &mut p.kind) {
            Some(Kind::Check(check)) => Some(std::mem::replace(&mut check.on, on)),
            _ => None,
        };
        let is_on = |parts: &Self| matches!(parts.scene.get(number).map(|p| &p.kind), Some(Kind::Check(c)) if c.on);
        let Some(old) = state(self).filter(|old| *old != on) else {
            return;
        };
        self.stale.push(number);
        for group in self.scene.order.clone() {
            let members = match self.scene.get(group).map(|p| &p.kind) {
                Some(Kind::Radio(members))
                    if members.contains(&number) && !busy.contains(&group) =>
                {
                    members.clone()
                }
                _ => continue,
            };
            busy.push(group);
            if on {
                members
                    .into_iter()
                    .filter(|n| *n != number)
                    .for_each(|n| self.switch(n, false, busy));
            } else {
                // One of a group is always on.
                self.switch(number, true, busy);
            }
            busy.retain(|n| *n != group);
        }
        if is_on(self) != old {
            self.tell(Some(number), Message::CHANGED, &[on.into()], true);
        }
    }
    /// Draws a control again after a change.
    pub(super) fn redraw(
        &mut self,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
        number: i32,
    ) -> Outcome<()> {
        let Some(kind) = self.scene.get(number).map(|p| &p.kind) else {
            return Ok(());
        };
        let mut faces: [Face; LOOKS] = Default::default();
        match kind {
            Kind::Button(button) => {
                let button = button.clone();
                for (i, face) in faces.iter_mut().enumerate() {
                    let look = if button.enabled { i } else { 3 };
                    *face = self
                        .look_of(desk, fonts, &button.trim, "", look, true, None)?
                        .0;
                }
            }
            Kind::Check(check) => {
                let mut check = check.clone();
                let infix = if check.on { "／チェック" } else { "" };
                for (i, face) in faces.iter_mut().enumerate() {
                    let mark = (check.on && !check.button).then_some(i == 2);
                    let (drawn, own) =
                        self.look_of(desk, fonts, &check.trim, infix, i, check.button, mark)?;
                    *face = drawn;
                    // What is drawn beside pictures takes on their size.
                    if own && i == 0 && !check.on {
                        check.trim.size = face.size;
                    }
                }
                if !check.button && !check.trim.text.is_empty() {
                    self.label_beside(desk, fonts, &check.trim, &mut faces)?;
                }
                if let Some(Kind::Check(old)) = self.scene.get_mut(number).map(|p| &mut p.kind) {
                    old.trim.size = check.trim.size;
                }
            }
            Kind::Scroll(bar) => {
                let mut bar = bar.clone();
                if bar.art.is_none() {
                    bar.art = Some(Arc::new(self.art(desk, &bar.cg, bar.across)?));
                }
                bar.fit();
                let size = bar.size();
                let shown = bar
                    .draw()?
                    .map(|c| self.shelf.show_canvas(desk, c))
                    .transpose()?;
                for face in &mut faces {
                    *face = Face {
                        body: Body::Control(None),
                        size,
                        ..Default::default()
                    };
                }
                faces[0].body = Body::Control(shown);
                self.scene.part(number).kind = Kind::Scroll(bar);
            }
            _ => return Ok(()),
        }
        let part = self.scene.part(number);
        for (new, old) in faces.iter_mut().zip(&part.faces) {
            new.area = old.area;
        }
        part.faces = faces;
        part.measure();
        Ok(())
    }
    /// One look of a button: a flat, a picture, or a plain one with a label, a mark or both.
    /// Says whether it is a picture of the game.
    #[allow(clippy::too_many_arguments)]
    fn look_of(
        &mut self,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
        trim: &Trim,
        infix: &str,
        look: usize,
        label: bool,
        mark: Option<bool>,
    ) -> Outcome<(Face, bool)> {
        let ending = native(desk, &format!("{infix}{}", LOOK_NAMES[look]));
        let named = |base: &[u8]| {
            if base.is_empty() {
                Vec::new()
            } else {
                [base, &ending[..]].concat()
            }
        };
        if let Some(flat) = self.flat_called(desk, &named(&trim.flat))? {
            return Ok((
                Face {
                    size: flat.size(),
                    body: Body::Flat(Box::new(flat)),
                    ..Default::default()
                },
                false,
            ));
        }
        let label = (label && !trim.text.is_empty()).then(|| trim.label());
        let number = find(desk, Class::Cg, &named(&trim.cg))?;
        if let (Some(number), None) = (number, &label) {
            let shown = self.shelf.cg(desk, number)?;
            let size = shown.as_ref().map_or([0, 0], |s| s.size.map(|n| n as i32));
            return Ok((
                Face {
                    size,
                    body: Body::Control(shown),
                    ..Default::default()
                },
                true,
            ));
        }
        let picture = number
            .map(|n| self.shelf.pixels(desk, n))
            .transpose()?
            .flatten();
        let own = picture.is_some();
        let canvas = match picture {
            Some(picture) => Some(picture.as_ref().clone()),
            None => trim.background(look)?,
        };
        let Some(mut canvas) = canvas else {
            return Ok((Face::new(Body::Control(None)), false));
        };
        if let Some(pressed) = mark.filter(|_| !own) {
            check_mark(&mut canvas, pressed);
        }
        if let Some(label) = label {
            let block = self.shelf.letters(desk, fonts, &label)?;
            let room = [
                canvas.width() - block.size[0] - 7,
                canvas.height() - block.size[1] - 6,
            ];
            let aligned = (1..=9).contains(&trim.align);
            let mut at = if aligned {
                align(room, trim.align).map(|n| n + 3)
            } else {
                [0, 0]
            };
            if !own && look == 2 {
                at = at.map(|n| n + 1);
            }
            if let Some(text) = &block.picture {
                canvas.copy(
                    [at[0] + block.offset[0], at[1] + block.offset[1]],
                    text,
                    text.bounds(),
                    Mode::BLEND_ALPHA,
                );
            }
        }
        let size = [canvas.width(), canvas.height()];
        let shown = self.shelf.show_canvas(desk, canvas)?;
        Ok((
            Face {
                size,
                body: Body::Control(Some(shown)),
                ..Default::default()
            },
            own,
        ))
    }
    /// Puts the text of a check box to its right.
    fn label_beside(
        &mut self,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
        trim: &Trim,
        faces: &mut [Face; LOOKS],
    ) -> Outcome<()> {
        let block = self.shelf.letters(desk, fonts, &trim.label())?;
        let [tw, th] = [block.size[0] + 1, block.size[1]];
        let [bw, bh] = faces[0].size;
        if block.size[0] <= 0 || th <= 0 {
            return Ok(());
        }
        let size = [bw + tw, bh.max(th)];
        for face in faces.iter_mut() {
            let Body::Control(shown) = &face.body else {
                continue;
            };
            let mut out = Canvas::new(size.map(|n| n as u32), [0; 4])?;
            if let Some(mark) = shown.as_ref().map(|s| s.canvas()).transpose()?.flatten() {
                out.copy([0, (size[1] - bh) / 2], &mark, mark.bounds(), Mode::Both);
            }
            if let Some(text) = &block.picture {
                let at = [bw + block.offset[0], (size[1] - th) / 2 + block.offset[1]];
                out.copy(at, text, text.bounds(), Mode::Drawn);
            }
            face.body = Body::Control(Some(self.shelf.show_canvas(desk, out)?));
            face.size = size;
        }
        Ok(())
    }
    fn art(&mut self, desk: &mut Desk<'_>, base: &[u8], across: bool) -> Outcome<Art> {
        let mut art = Art::default();
        if base.is_empty() {
            return Ok(art);
        }
        let mut load = |parts: &mut Self, ending: String| -> Outcome<Option<Arc<Canvas>>> {
            let number = find(desk, Class::Cg, &[base, &native(desk, &ending)].concat())?;
            Ok(number
                .map(|n| parts.shelf.pixels(desk, n))
                .transpose()?
                .flatten())
        };
        let ends = if across {
            ["／左ボタン", "／右ボタン"]
        } else {
            ["／上ボタン", "／下ボタン"]
        };
        for (looks, end) in art.buttons.iter_mut().zip(ends) {
            for (picture, look) in looks.iter_mut().zip(LOOK_NAMES) {
                *picture = load(self, format!("{end}{look}"))?;
            }
        }
        for (picture, look) in art.thumb.iter_mut().zip(LOOK_NAMES) {
            *picture = load(self, format!("／バー{look}"))?;
        }
        art.track = load(self, "／背景".into())?;
        Ok(art)
    }
}
fn check_mark(canvas: &mut Canvas, pressed: bool) {
    let (w, h) = (canvas.width() * 3 / 5, canvas.height() * 3 / 5);
    let (x, y) = (
        canvas.width() / 5 + i32::from(pressed),
        canvas.height() / 5 + i32::from(pressed),
    );
    if w < 3 || h < 3 {
        return;
    }
    let bend = (w / 3).max(1);
    for i in 0..w {
        let top = if i < bend {
            h / 2 + i * (h / 2) / bend
        } else {
            h - 1 - (i - bend) * (h - 1) / (w - bend - 1).max(1)
        };
        let end = (top + (h / 5).max(1)).min(h - 1);
        canvas.fill(
            [x + i, y + top, 1, end - top + 1],
            [0, 0, 0, 255],
            Mode::Color,
        );
    }
}
/// Gives back a text, into an argument where there is one for it.
pub(super) fn give_text(desk: &mut Desk<'_>, value: Vec<u8>) -> Answer {
    if desk.count() > 1 {
        desk.set_text(1, value)?;
        return nothing();
    }
    answer_text(&value)
}
/// Gives back a font in the order in which it is set.
pub(super) fn give_font(desk: &mut Desk<'_>, at: usize, style: &Style) -> Answer {
    let color = |c: [u8; 3]| c.map(i32::from);
    let [r, g, b] = color(style.color);
    let [er, eg, eb] = color(style.edge_color);
    let bits = |v: f32| v.to_bits() as i32;
    let values = [
        style.face,
        style.size as i32,
        r,
        g,
        b,
        bits(style.bold),
        er,
        eg,
        eb,
        bits(style.edge),
    ];
    for (i, value) in values.into_iter().enumerate() {
        desk.set(at + i, value)?;
    }
    nothing()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scroll_bar_goes_by_its_buttons_its_track_and_its_thumb() {
        let mut bar = Scroll::new(false);
        (bar.length, bar.ends, bar.total, bar.view) = (148, [24; 2], 110, 10);
        bar.fit();
        // A tenth of the track would be too small to take hold of.
        assert_eq!((bar.thumb, bar.most(), bar.travel()), (16, 100, 84));
        assert!(bar.pointer(140, true, true, true, 0));
        assert_eq!(bar.at, 1);
        bar.pointer(140, true, true, false, 501);
        assert_eq!(bar.at, 2);
        bar.pointer(140, true, false, false, 0);
        // The middle of the thumb comes under the pointer.
        bar.pointer(24 + 8 + 42, true, true, true, 0);
        assert_eq!((bar.at, bar.rate), (50, 0.5));
        bar.pointer(24 + 8 + 63, false, true, false, 0);
        assert_eq!(bar.at, 75);
        assert_eq!(bar.news(), Some([75, 100]));
        assert_eq!(bar.news(), None);
        assert!(bar.let_go() && !bar.let_go());
        bar.total = 5;
        bar.go(bar.at);
        bar.fit();
        assert_eq!((bar.at, bar.rate, bar.thumb), (0, 1.0, 0));
        assert_eq!(bar.draw().unwrap().unwrap().size, [24, 148]);
    }
    #[test]
    fn a_box_sets_out_what_is_in_it() {
        let mut scene = Scene::default();
        scene.part(1).kind = Kind::Layout(Layout {
            way: 2,
            wrap: Some(25),
            wrap_size: 25,
            align: 1,
            padding: [1, 2, 3, 4],
        });
        for n in 2..5 {
            scene.part(n).resize(0, [10, 5 + n]);
            scene.part(n).margin = [0, 1, 2, 0];
            scene.adopt(n, 1);
        }
        scene.update();
        let places = |s: &Scene| [2, 3, 4].map(|n| s.get(n).unwrap().own.at);
        // Two fit into a row; the third stands below the taller of them.
        assert_eq!(places(&scene), [[5, 1], [17, 1], [5, 10]]);
        scene.part(1).kind = Kind::Layout(Layout {
            way: 1,
            align: 9,
            ..Default::default()
        });
        scene.touch(1);
        scene.update();
        // From the lower right corner upwards, with the box's own corner at the upper left.
        assert_eq!(places(&scene), [[12, 26], [12, 18], [12, 9]]);
        assert_eq!(scene.get(2).unwrap().origin, 9);
    }
    #[test]
    fn plain_controls_can_be_told_apart() {
        let trim = Button::default().trim;
        let middle = |look| {
            trim.background(look)
                .unwrap()
                .unwrap()
                .pixel(100, 15)
                .unwrap()[0]
        };
        assert_eq!([0, 1, 2, 3].map(middle), [200, 230, 190, 235]);
        let mut canvas = Check::default().trim.background(0).unwrap().unwrap();
        let before = canvas.clone();
        check_mark(&mut canvas, false);
        assert_ne!(canvas, before);
    }
}
