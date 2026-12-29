//! Activity files: whole screens of parts with names, made with a tool of the maker.
//!
//! Format: xsystem4 `parts/activity.c`, versions 6 and 7.
use super::super::{
    Answer, Desk, Outcome, Reader,
    fonts::{Fonts, Setting, Style},
    inflate, truth,
};
use super::{
    Parts,
    build::{Fill, Filter, Step},
    recipe::{Look, Recipe},
    scene::{LOOKS, OVERLAY, Part, Rect, Scene},
    shelf::{Want, find},
    widgets::{Button, Check, Kind, Layout, Scroll, Trim},
};
use crate::assets::Class;
use std::sync::Arc;

type Name = Vec<u8>;
/// What a part refers to by name: what cuts it out, what shows with the pointer on
/// it, three that go with a scroll bar, and the check box that shows it.
const LINKS: usize = 6;

/// A part as the file has it.
#[derive(Debug)]
struct Piece {
    name: Name,
    children: Vec<Name>,
    links: [Option<Name>; LINKS],
    /// With everything but its looks and its kind.
    part: Part,
    kind: Kind,
    looks: [Look; LOOKS],
    radio: Vec<Name>,
}
#[derive(Debug, Default)]
struct Rest {
    /// Where a script goes from a part: a name, places and a kind.
    intents: Vec<(Name, Vec<Name>, i32)>,
    /// For a part and a state: the functions for each map.
    functions: Vec<(Name, i32, Vec<(Name, Name)>)>,
    end_keys: Vec<i32>,
}
#[derive(Debug)]
struct File {
    pieces: Vec<Piece>,
    rest: Arc<Rest>,
}
/// A file whose parts are there.
#[derive(Debug)]
pub(super) struct Activity {
    parts: Vec<(Name, i32)>,
    rest: Arc<Rest>,
}
impl Activity {
    fn number(&self, name: &[u8]) -> i32 {
        self.parts.iter().find(|p| p.0 == name).map_or(0, |p| p.1)
    }
}

impl Reader<'_> {
    fn flag(&mut self) -> Option<bool> {
        Some(self.take(1)?[0] != 0)
    }
    fn row<const N: usize>(&mut self) -> Option<[i32; N]> {
        let mut out = [0; N];
        for v in &mut out {
            *v = self.int()?;
        }
        Some(out)
    }
    fn real(&mut self) -> Option<f32> {
        Some(f32::from_bits(self.int()? as u32))
    }
    fn color(&mut self) -> Option<[u8; 3]> {
        Some(self.row()?.map(|n: i32| n as u8))
    }
    fn list<T>(&mut self, mut each: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        (0..self.items(1)?).map(|_| each(self)).collect()
    }
    fn words(&mut self) -> Option<Vec<Name>> {
        self.list(Self::text)
    }
    /// A style and the space between lines.
    fn decoration(&mut self) -> Option<(Style, i32)> {
        let [face, size] = self.row()?;
        let mut style = Style {
            face,
            size: size as f32,
            color: self.color()?,
            ..Default::default()
        };
        (style.bold, style.edge) = (self.real()?, self.real()?);
        style.weight = (style.bold * 1000.0) as i32;
        style.edge_color = self.color()?;
        let [spacing, line_space] = self.row()?;
        style.spacing = spacing as f32;
        Some((style, line_space))
    }
    fn step(&mut self) -> Option<Step> {
        let kind = self.int()?;
        let rgba = |[r, g, b]: [u8; 3], a: u8| [r, g, b, a];
        Some(match kind {
            0 | 1 => Step::Create(self.row()?),
            2 => Step::Picture(self.text()?),
            3 | 10 => {
                let how = if kind == 3 { Fill::Color } else { Fill::Frame };
                Step::Fill {
                    how,
                    rect: self.row()?,
                    color: rgba(self.color()?, 255),
                }
            }
            4 | 6 => {
                let how = if kind == 4 { Fill::Mixed } else { Fill::Both };
                let (rect, color, alpha) = (self.row()?, self.color()?, self.int()? as u8);
                Step::Fill {
                    how,
                    rect,
                    color: rgba(color, alpha),
                }
            }
            5 => Step::Fill {
                how: Fill::Alpha,
                rect: self.row()?,
                color: [0, 0, 0, self.int()? as u8],
            },
            7 | 8 => {
                let (at, text) = (self.row()?, self.text()?);
                let [face, size] = self.row()?;
                let mut style = Style {
                    face,
                    size: size as f32,
                    weight: 0,
                    color: self.color()?,
                    ..Default::default()
                };
                style.bold = self.real()?;
                style.edge_color = self.color()?;
                style.edge = self.real()?;
                let [spacing, line_space] = self.row()?;
                style.spacing = spacing as f32;
                Step::Text {
                    at,
                    setting: Setting {
                        line_space,
                        ..Setting::new(style, text)
                    },
                    copy: kind == 8,
                }
            }
            9 => Step::Shades {
                rect: self.row()?,
                top: self.color()?,
                bottom: self.color()?,
            },
            11..=14 => {
                let step = Step::Cut {
                    name: self.text()?,
                    to: self.row()?,
                    from: self.row()?,
                    scaled: kind >= 13,
                    copy: kind % 2 == 0,
                };
                self.int()?;
                step
            }
            15 => {
                let rect = self.row()?;
                Step::Filter {
                    how: Filter::Gray,
                    rect: (!self.flag()?).then_some(rect),
                    color: [0; 3],
                }
            }
            16 | 17 => {
                let (rect, color) = (self.row()?, self.color()?);
                let how = if kind == 16 {
                    Filter::Add
                } else {
                    Filter::Multiply
                };
                Step::Filter {
                    how,
                    rect: (!self.flag()?).then_some(rect),
                    color,
                }
            }
            18 => {
                let ([from, to], color) = ([self.row()?, self.row()?], self.color()?);
                Step::Line {
                    from,
                    to,
                    color: rgba(color, self.int()? as u8),
                }
            }
            _ => return None,
        })
    }
    fn look(&mut self, deform: &mut i32) -> Option<Look> {
        let kind = self.int()?;
        let (recipe, area): (_, Rect) = match kind {
            11 => {
                let name = self.text()?;
                *deform = self.int()?;
                (Recipe::Cg { number: 0, name }, self.row()?)
            }
            13 => {
                let (style, line_space) = self.decoration()?;
                // The small letters over a line, which nothing here shows yet.
                self.decoration()?;
                self.flag()?;
                self.row::<3>()?;
                let area = self.row()?;
                self.list(|r| r.row::<5>())?;
                let text = self.text()?;
                [self.flag()?, self.flag()?];
                (
                    Recipe::Text(Setting {
                        line_space,
                        ..Setting::new(style, text)
                    }),
                    area,
                )
            }
            17 => {
                self.flag()?;
                self.row::<8>()?;
                let area: Rect = self.row()?;
                (Recipe::Box([area[0] + area[2], area[1] + area[3]]), area)
            }
            18 => {
                let steps = self.list(Self::step)?;
                let count = steps.len();
                (Recipe::Build(steps, count), self.row()?)
            }
            20 => {
                let (name, area) = (self.text()?, self.row()?);
                for _ in 0..2 {
                    self.list(|r| Some([r.text()?, r.text()?]))?;
                }
                let speed = self.real()?;
                (
                    Recipe::Flat {
                        name,
                        frame: 0,
                        stopped: false,
                        speed,
                        changed: Vec::new(),
                    },
                    area,
                )
            }
            _ => return None,
        };
        Some(Look { recipe, area })
    }
    fn trim(&mut self, trim: &mut Trim, on: &mut bool, button: Option<&mut bool>) -> Option<()> {
        trim.size = self.row()?;
        *on = self.flag()?;
        trim.color = self.row()?;
        let [face, size] = self.row()?;
        let turned = |[b, g, r]: [u8; 3]| [r, g, b];
        let style = &mut trim.style;
        (style.face, style.size, style.color) = (face, size as f32, turned(self.color()?));
        (style.bold, style.edge, style.edge_color) =
            (self.real()?, self.real()?, turned(self.color()?));
        (trim.cg, trim.flat, trim.text) = (self.text()?, self.text()?, self.text()?);
        trim.align = self.int()?;
        if let Some(button) = button {
            *button = self.flag()?;
        }
        let [spacing, line_space] = self.row()?;
        (trim.style.spacing, trim.line_space) = (spacing as f32, line_space);
        Some(())
    }
    fn motions(&mut self) -> Option<()> {
        fn entries(r: &mut Reader<'_>) -> Option<()> {
            r.list(|r| Some((r.text()?, r.text()?, r.row::<4>()?)))
                .map(|_| ())
        }
        entries(self)?;
        self.list(entries).map(|_| ())
    }
    /// What all parts have.
    fn common(&mut self, part: &mut Part) -> Option<()> {
        part.delegate = self.int()?;
        (part.want_save, part.locked) = (self.flag()?, self.flag()?);
        let own = &mut part.own;
        own.at = [self.real()? as i32, self.real()? as i32];
        (own.z, part.origin) = (self.int()?, self.int()?);
        (own.show, part.window) = (self.flag()?, self.flag()?);
        own.alpha = self.int()? as u8;
        (own.add, own.multiply) = (self.color()?, self.color()?);
        part.filter = self.int()?;
        own.scale = [self.real()?, self.real()?];
        own.turn = [self.real()?, self.real()?, self.real()?];
        part.margin = self.row()?;
        // Links by number, for games in memory only; then filters and speed.
        self.row::<7>()?;
        self.flag()?;
        self.row::<2>()?;
        self.list(Self::int)?;
        for _ in 0..2 {
            self.row::<2>()?;
            for _ in 0..11 {
                self.motions()?;
            }
        }
        for _ in 0..2 {
            self.list(Self::int)?;
        }
        (part.clickable, part.pass_cursor, part.draggable) =
            (self.flag()?, self.flag()?, self.flag()?);
        [self.flag()?, self.flag()?];
        self.text()?;
        for name in &mut part.sound_names {
            *name = self.text()?;
        }
        self.row::<4>()?;
        Some(())
    }
    fn piece(&mut self) -> Option<Piece> {
        let (name, children) = (self.text()?, self.words()?);
        let mut links: [Option<Name>; LINKS] = Default::default();
        for link in &mut links {
            if self.flag()? {
                *link = Some(self.text()?);
            }
        }
        let mut part = Scene::blank(0);
        self.common(&mut part)?;
        let (mut looks, mut radio) = (<[Look; LOOKS]>::default(), Vec::new());
        let kind = match self.int()? {
            0 => {
                let mut button = Button::default();
                self.trim(&mut button.trim, &mut button.enabled, None)?;
                Kind::Button(Box::new(button))
            }
            1 => {
                let mut check = Check::default();
                self.trim(&mut check.trim, &mut check.on, Some(&mut check.button))?;
                Kind::Check(Box::new(check))
            }
            code @ (2 | 3) => {
                let mut bar = Scroll::new(code == 3);
                [bar.length, bar.thick] = self.row()?;
                bar.ends = self.row()?;
                [bar.total, bar.view, bar.at] = self.row()?;
                (bar.rate, bar.step, bar.cg) = (self.real()?, self.int()?, self.text()?);
                self.text()?;
                Kind::Scroll(Box::new(bar))
            }
            // A field for several lines of text, of which only the place is kept.
            7 => {
                self.row::<7>()?;
                [self.real()?, self.real()?];
                self.row::<3>()?;
                self.flag()?;
                self.text()?;
                self.row::<15>()?;
                self.text()?;
                self.row::<2>()?;
                Kind::Picture
            }
            8 => {
                let mut layout = Layout {
                    way: self.int()?,
                    ..Default::default()
                };
                let wraps = self.flag()?;
                layout.wrap_size = self.real()? as i32;
                layout.wrap = wraps.then_some(layout.wrap_size);
                self.flag()?;
                (layout.align, layout.padding) = (self.int()?, self.row()?);
                Kind::Layout(layout)
            }
            9 => {
                self.list(Self::int)?;
                radio = self.words()?;
                Kind::Radio(Vec::new())
            }
            10 => {
                self.flag()?;
                for n in 0..self.items(4)? {
                    let mut deform = part.deform;
                    let look = self.look(&mut deform)?;
                    // The first is for something that parts here do not have.
                    if let Some(to) = n.checked_sub(1).and_then(|n| looks.get_mut(n)) {
                        (*to, part.deform) = (look, deform);
                    }
                }
                Kind::Picture
            }
            _ => return None,
        };
        Some(Piece {
            name,
            children,
            links,
            part,
            kind,
            looks,
            radio,
        })
    }
}
impl File {
    fn read(bytes: &[u8]) -> Option<Self> {
        let size = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
        let bytes = inflate(&bytes[4..], size)?;
        let r = &mut Reader::new(&bytes);
        if !matches!(r.int()?, 6 | 7) {
            return None;
        }
        r.int()?;
        let pieces = r.list(Reader::piece)?;
        r.words()?;
        let intents = r.list(|r| Some((r.text()?, r.words()?, r.int()?)))?;
        let functions = r.list(|r| {
            let name = r.text()?;
            r.list(|r| {
                Some((
                    name.clone(),
                    r.int()?,
                    r.list(|r| Some((r.text()?, r.text()?)))?,
                ))
            })
        })?;
        let rest = Rest {
            intents,
            functions: functions.concat(),
            end_keys: r.list(Reader::int)?,
        };
        // Every name must be there.
        let known = |name: &Name| pieces.iter().any(|p| p.name == *name);
        let names = pieces.iter().flat_map(|p| {
            p.children
                .iter()
                .chain(p.links.iter().flatten())
                .chain(&p.radio)
        });
        names.into_iter().all(known).then_some(())?;
        Some(Self {
            pieces,
            rest: Arc::new(rest),
        })
    }
}

impl Parts {
    /// Reads a file and puts its parts on the screen.
    pub(super) fn open_activity(
        &mut self,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
        name: Name,
        file: &[u8],
    ) -> Outcome<bool> {
        if self.activities.contains_key(&name) {
            return Ok(false);
        }
        let Some(number) = find(desk, Class::Pact, file)? else {
            return Ok(false);
        };
        let read = self.shelf.once(desk, Want::Activity(number), |_, desk| {
            let Some(bytes) = desk.numbered(Class::Pact, number)? else {
                return Ok(None);
            };
            Ok(desk
                .work(move |_| {
                    Ok(File::read(&bytes).map(|f| Arc::new(std::sync::Mutex::new(Some(f)))))
                })?
                .as_ref()
                .clone())
        })?;
        let Some(file) = read.as_ref() else {
            log::warn!("System4 parts: activity file {number} cannot be read");
            return Ok(false);
        };
        let mut file = file
            .lock()
            .map_err(|_| anyhow::anyhow!("an activity file was left open"))?;
        let looks = file
            .iter()
            .flat_map(|f| &f.pieces)
            .flat_map(|p| p.looks.clone())
            .collect::<Vec<_>>();
        let faces = self.cook(desk, fonts, &looks)?;
        let Some(File { pieces, rest }) = file.take() else {
            return Ok(false);
        };
        let parts = pieces
            .iter()
            .map(|p| (p.name.clone(), self.scene.free_number()))
            .collect::<Vec<_>>();
        let activity = Activity { parts, rest };
        let mut faces = faces.into_iter();
        for (piece, (_, number)) in pieces.into_iter().zip(&activity.parts) {
            let radio = piece.radio.iter().map(|n| activity.number(n)).collect();
            let link = |i: usize| piece.links[i].as_ref().map(|n| activity.number(n));
            let mut part = piece.part;
            part.controller = self.scene.controllers.active;
            part.kind = if matches!(piece.kind, Kind::Radio(_)) {
                Kind::Radio(radio)
            } else {
                piece.kind
            };
            for face in &mut part.faces {
                *face = faces.next().unwrap_or_default();
            }
            if let Kind::Scroll(bar) = &part.kind {
                part.faces[0].size = bar.size();
            }
            part.own.clipper = link(0).unwrap_or(0);
            part.linked_to = link(1);
            part.check_link = link(5).unwrap_or(0);
            if matches!(
                part.kind,
                Kind::Button(_) | Kind::Check(_) | Kind::Scroll(_)
            ) {
                self.stale.push(*number);
            }
            self.scene.restore(*number, part);
            self.kinships.push((
                *number,
                piece.children.iter().map(|n| activity.number(n)).collect(),
            ));
        }
        for (parent, children) in std::mem::take(&mut self.kinships) {
            for child in children {
                self.scene.adopt(child, parent);
                self.scene.touch(child);
            }
            if let Some(to) = self.scene.get(parent).and_then(|p| p.linked_to) {
                self.scene.part(to).linked_from = Some(parent);
            }
        }
        self.activities.insert(name, activity);
        Ok(true)
    }
    pub(super) fn close_activity(&mut self, desk: &mut Desk<'_>) -> Answer {
        let Some(activity) = self.activities.remove(&desk.text(0)?) else {
            return truth(false);
        };
        let mut delegates = Vec::new();
        for (_, number) in &activity.parts {
            let part = self.scene.get(*number).map(|p| (p.delegate, p.controller));
            delegates.push(part.map_or(-1, |p| p.0));
            if part.is_some_and(|p| p.1 != OVERLAY || !self.scene.stacked) {
                self.scene.release(*number);
            }
        }
        if !delegates.is_empty() {
            desk.set_numbers(1, delegates)?;
        }
        truth(true)
    }
    /// The questions about activities: `texts` are the names, and `at` a number that
    /// goes with them. The first answer is a number, the second a text.
    pub(super) fn ask_activity(&self, question: i32, texts: &[Name], at: i32) -> (i32, Name) {
        let none = (0, Name::new());
        let Some(activity) = texts.first().and_then(|name| self.activities.get(name)) else {
            return none;
        };
        let rest = &activity.rest;
        let part = texts.get(1).map_or(&[][..], |n| n);
        let intent = rest.intents.iter().find(|i| i.0 == part);
        let index = usize::try_from(at).unwrap_or(usize::MAX);
        let yes = |is: bool| (i32::from(is), Name::new());
        match question {
            10 => yes(true),
            15 => (activity.parts.len() as i32, Name::new()),
            16 => activity
                .parts
                .get(index)
                .map_or(none, |p| (p.1, p.0.clone())),
            17 => yes(activity.number(part) != 0),
            18 => yes(activity.parts.iter().any(|p| p.1 == at)),
            19 => (activity.number(part), Name::new()),
            20 => activity
                .parts
                .iter()
                .find(|p| p.1 == at)
                .map_or(none, |p| (1, p.0.clone())),
            26 => yes(intent.is_some()),
            27 => (intent.map_or(0, |i| i.1.len() as i32), Name::new()),
            28 => intent
                .and_then(|i| i.1.get(index))
                .map_or(none, |n| (1, n.clone())),
            29 => (intent.map_or(0, |i| i.2), Name::new()),
            31 => {
                let map = texts.get(2);
                let mut found = rest
                    .functions
                    .iter()
                    .filter(|f| f.0 == part && f.1 == at)
                    .flat_map(|f| &f.2);
                found
                    .find(|f| Some(&f.0) == map)
                    .map_or(none, |f| (1, f.1.clone()))
            }
            41 => (rest.end_keys.len() as i32, Name::new()),
            42 => (rest.end_keys.get(index).copied().unwrap_or(0), Name::new()),
            _ => none,
        }
    }
}
