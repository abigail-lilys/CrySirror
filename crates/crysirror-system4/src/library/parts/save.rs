//! Parts as a row of numbers that a script keeps in its saved games.
//!
//! The row is this player's own: what the original writes is not known.
use super::super::{
    Desk, Outcome,
    fonts::{Fonts, Setting, Style},
};
use super::{
    Parts,
    build::{Fill, Filter, Step},
    faces::{Body, Number, Source},
    motion::{Motion, WHAT, What},
    recipe::{Look, Recipe},
    scene::{Controllers, LOOKS, OVERLAY, Params, Part, Scene},
    widgets::{Kind, Scroll, Trim},
};
use crate::vm::numbers::{Numbers, named, put_text};

const NAME: &str = "CPE";
const VERSION: i32 = 1;
/// More than any screen has.
const MOST: usize = 65_536;

/// A row that is written or read. Every function below does both, so that they
/// cannot differ. `None` is a row that breaks off or makes no sense.
trait Row {
    const READS: bool;
    fn int(&mut self, value: &mut i32) -> Option<()>;
    fn text(&mut self, value: &mut Vec<u8>) -> Option<()>;
    fn count(&mut self, count: usize) -> Option<usize>;

    fn ints(&mut self, values: &mut [i32]) -> Option<()> {
        values.iter_mut().try_for_each(|v| self.int(v))
    }
    fn flag(&mut self, value: &mut bool) -> Option<()> {
        let mut n = (*value).into();
        self.int(&mut n)?;
        *value = n != 0;
        Some(())
    }
    fn byte(&mut self, value: &mut u8) -> Option<()> {
        let mut n = (*value).into();
        self.int(&mut n)?;
        *value = u8::try_from(n).ok()?;
        Some(())
    }
    fn bytes(&mut self, values: &mut [u8]) -> Option<()> {
        values.iter_mut().try_for_each(|v| self.byte(v))
    }
    fn float(&mut self, value: &mut f32) -> Option<()> {
        let mut n = value.to_bits() as i32;
        self.int(&mut n)?;
        *value = f32::from_bits(n as u32);
        value.is_finite().then_some(())
    }
    fn floats(&mut self, values: &mut [f32]) -> Option<()> {
        values.iter_mut().try_for_each(|v| self.float(v))
    }
    fn long(&mut self, value: &mut f64) -> Option<()> {
        let bits = value.to_bits();
        let mut halves = [bits as i32, (bits >> 32) as i32];
        self.ints(&mut halves)?;
        *value = f64::from_bits(u64::from(halves[0] as u32) | u64::from(halves[1] as u32) << 32);
        value.is_finite().then_some(())
    }
    fn maybe<T: Default>(
        &mut self,
        value: &mut Option<T>,
        each: fn(&mut Self, &mut T) -> Option<()>,
    ) -> Option<()> {
        let mut is = value.is_some();
        self.flag(&mut is)?;
        if Self::READS {
            *value = is.then(T::default);
        }
        value.as_mut().map_or(Some(()), |v| each(self, v))
    }
    fn list<T: Default>(
        &mut self,
        values: &mut Vec<T>,
        each: fn(&mut Self, &mut T) -> Option<()>,
    ) -> Option<()> {
        let count = self.count(values.len()).filter(|n| *n <= MOST)?;
        if Self::READS {
            values.clear();
            values.resize_with(count, T::default);
        }
        values.iter_mut().try_for_each(|v| each(self, v))
    }
    /// One of a list of values, by its place there.
    fn one_of<T: Copy + PartialEq>(&mut self, value: &mut T, all: &[T]) -> Option<()> {
        let mut at = all.iter().position(|v| v == value)? as i32;
        self.int(&mut at)?;
        *value = *all.get(usize::try_from(at).ok()?)?;
        Some(())
    }
}
impl Row for Vec<i32> {
    const READS: bool = false;
    fn int(&mut self, value: &mut i32) -> Option<()> {
        self.push(*value);
        Some(())
    }
    fn text(&mut self, value: &mut Vec<u8>) -> Option<()> {
        put_text(self, value);
        Some(())
    }
    fn count(&mut self, count: usize) -> Option<usize> {
        self.push(i32::try_from(count).ok()?);
        Some(count)
    }
}
impl Row for Numbers<'_> {
    const READS: bool = true;
    fn int(&mut self, value: &mut i32) -> Option<()> {
        *value = Numbers::int(self)?;
        Some(())
    }
    fn text(&mut self, value: &mut Vec<u8>) -> Option<()> {
        *value = Numbers::text(self)?;
        Some(())
    }
    fn count(&mut self, _: usize) -> Option<usize> {
        Numbers::count(self)
    }
}

fn params(r: &mut impl Row, p: &mut Params) -> Option<()> {
    r.int(&mut p.z)?;
    r.ints(&mut p.at)?;
    r.flag(&mut p.show)?;
    r.byte(&mut p.alpha)?;
    r.floats(&mut p.scale)?;
    r.floats(&mut p.turn)?;
    r.bytes(&mut p.add)?;
    r.bytes(&mut p.multiply)?;
    r.int(&mut p.clipper)
}
fn style(r: &mut impl Row, s: &mut Style) -> Option<()> {
    r.int(&mut s.face)?;
    r.float(&mut s.size)?;
    r.int(&mut s.weight)?;
    r.float(&mut s.bold)?;
    r.float(&mut s.edge)?;
    r.bytes(&mut s.color)?;
    r.bytes(&mut s.edge_color)?;
    r.float(&mut s.scale_x)?;
    r.float(&mut s.space_scale_x)?;
    r.float(&mut s.spacing)?;
    r.flag(&mut s.underline)?;
    r.flag(&mut s.strikeout)
}
fn setting(r: &mut impl Row, s: &mut Setting) -> Option<()> {
    r.text(&mut s.text)?;
    style(r, &mut s.style)?;
    r.int(&mut s.line_space)?;
    r.maybe(&mut s.line_height, Row::int)?;
    r.float(&mut s.x_offset)?;
    r.flag(&mut s.room)?;
    r.flag(&mut s.tight)
}
fn plain_text() -> Setting {
    Setting::new(Style::default(), Vec::new())
}
#[derive(Default)]
struct Steps(Vec<Option<Step>>);
fn step(r: &mut impl Row, slot: &mut Option<Step>) -> Option<()> {
    const FILLS: [Fill; 5] = [
        Fill::Color,
        Fill::Mixed,
        Fill::Alpha,
        Fill::Both,
        Fill::Frame,
    ];
    const FILTERS: [Filter; 3] = [Filter::Gray, Filter::Add, Filter::Multiply];
    let blank = |kind: i32| {
        Some(match kind {
            0 => Step::Create([0; 2]),
            1 => Step::Picture(Vec::new()),
            2 => Step::Fill {
                how: Fill::Color,
                rect: [0; 4],
                color: [0; 4],
            },
            3 => Step::Shades {
                rect: [0; 4],
                top: [0; 3],
                bottom: [0; 3],
            },
            4 => Step::Line {
                from: [0; 2],
                to: [0; 2],
                color: [0; 4],
            },
            5 => Step::Cut {
                name: Vec::new(),
                to: [0; 4],
                from: [0; 4],
                scaled: false,
                copy: false,
            },
            6 => Step::Text {
                at: [0; 2],
                setting: plain_text(),
                copy: false,
            },
            7 => Step::Filter {
                how: Filter::Gray,
                rect: None,
                color: [0; 3],
            },
            _ => return None,
        })
    };
    let mut kind = match slot {
        None | Some(Step::Create(_)) => 0,
        Some(Step::Picture(_)) => 1,
        Some(Step::Fill { .. }) => 2,
        Some(Step::Shades { .. }) => 3,
        Some(Step::Line { .. }) => 4,
        Some(Step::Cut { .. }) => 5,
        Some(Step::Text { .. }) => 6,
        Some(Step::Filter { .. }) => 7,
    };
    r.int(&mut kind)?;
    if slot.is_none() {
        *slot = Some(blank(kind)?);
    }
    match slot.as_mut()? {
        Step::Create(size) => r.ints(size),
        Step::Picture(name) => r.text(name),
        Step::Fill { how, rect, color } => {
            r.one_of(how, &FILLS)?;
            r.ints(rect)?;
            r.bytes(color)
        }
        Step::Shades { rect, top, bottom } => {
            r.ints(rect)?;
            r.bytes(top)?;
            r.bytes(bottom)
        }
        Step::Line { from, to, color } => {
            r.ints(from)?;
            r.ints(to)?;
            r.bytes(color)
        }
        Step::Cut {
            name,
            to,
            from,
            scaled,
            copy,
        } => {
            r.text(name)?;
            r.ints(to)?;
            r.ints(from)?;
            r.flag(scaled)?;
            r.flag(copy)
        }
        Step::Text {
            at,
            setting: text,
            copy,
        } => {
            r.ints(at)?;
            setting(r, text)?;
            r.flag(copy)
        }
        Step::Filter { how, rect, color } => {
            r.one_of(how, &FILTERS)?;
            r.maybe(rect, |r, rect| r.ints(rect))?;
            r.bytes(color)
        }
    }
}
fn source(r: &mut impl Row, slot: &mut Option<Source>) -> Option<()> {
    let mut kind = match slot {
        None => 0,
        Some(Source::Pictures(_)) => 1,
        Some(Source::Strip(..)) => 2,
        Some(Source::Font(..)) => 3,
    };
    r.int(&mut kind)?;
    if slot.is_none() {
        *slot = match kind {
            0 => None,
            1 => Some(Source::Pictures([0; 12])),
            2 => Some(Source::Strip(0, [0; 12])),
            3 => Some(Source::Font(Style::default(), false)),
            _ => return None,
        };
    }
    match slot {
        None => Some(()),
        Some(Source::Pictures(numbers)) => r.ints(numbers),
        Some(Source::Strip(number, widths)) => {
            r.int(number)?;
            r.ints(widths)
        }
        Some(Source::Font(font, wide)) => {
            style(r, font)?;
            r.flag(wide)
        }
    }
}
fn look<R: Row>(r: &mut R, look: &mut Look) -> Option<()> {
    r.ints(&mut look.area)?;
    let mut kind = match &look.recipe {
        Recipe::None => 0,
        Recipe::Cg { .. } => 1,
        Recipe::Text(_) => 2,
        Recipe::Row { .. } => 3,
        Recipe::Number(..) => 4,
        Recipe::Gauge { .. } => 5,
        Recipe::Build(..) => 6,
        Recipe::Flash { .. } => 7,
        Recipe::Flat { .. } => 8,
        Recipe::Movie(_) => 9,
        Recipe::Box(_) => 10,
        Recipe::Solid(_) => 11,
    };
    r.int(&mut kind)?;
    if R::READS {
        let name = Vec::new();
        look.recipe = match kind {
            0 => Recipe::None,
            1 => Recipe::Cg { number: 0, name },
            2 => Recipe::Text(plain_text()),
            3 => Recipe::Row {
                name,
                first: 0,
                count: 0,
                span: 0,
                at: 0,
            },
            4 => Recipe::Number(Number::default(), None),
            5 => Recipe::Gauge {
                vertical: false,
                number: 0,
                rate: None,
            },
            6 => Recipe::Build(Vec::new(), 0),
            7 => Recipe::Flash {
                name,
                frame: 0,
                stopped: false,
            },
            8 => Recipe::Flat {
                name,
                frame: 0,
                stopped: false,
                speed: 1.0,
                changed: Vec::new(),
            },
            9 => Recipe::Movie(-1),
            10 => Recipe::Box([0; 2]),
            11 => Recipe::Solid(name),
            _ => return None,
        };
    }
    match &mut look.recipe {
        Recipe::None => Some(()),
        Recipe::Cg { number, name } => {
            r.int(number)?;
            r.text(name)
        }
        Recipe::Text(text) => setting(r, text),
        Recipe::Row {
            name,
            first,
            count,
            span,
            at,
        } => {
            r.text(name)?;
            [first, count, span, at]
                .into_iter()
                .try_for_each(|n| r.int(n))
        }
        Recipe::Number(number, from) => {
            r.maybe(&mut number.value, Row::int)?;
            r.int(&mut number.space)?;
            r.flag(&mut number.comma)?;
            r.int(&mut number.length)?;
            r.flag(&mut number.wide)?;
            source(r, from)
        }
        Recipe::Gauge {
            vertical,
            number,
            rate,
        } => {
            r.flag(vertical)?;
            r.int(number)?;
            r.maybe(rate, Row::float)
        }
        Recipe::Build(steps, built) => {
            let mut slots = Steps(std::mem::take(steps).into_iter().map(Some).collect());
            r.list(&mut slots.0, step)?;
            *steps = slots.0.into_iter().collect::<Option<_>>()?;
            let mut n = i32::try_from(*built).ok()?;
            r.int(&mut n)?;
            *built = usize::try_from(n).ok()?;
            Some(())
        }
        Recipe::Flash {
            name,
            frame,
            stopped,
        } => {
            r.text(name)?;
            r.int(frame)?;
            r.flag(stopped)
        }
        Recipe::Flat {
            name,
            frame,
            stopped,
            speed,
            changed,
        } => {
            r.text(name)?;
            r.int(frame)?;
            r.flag(stopped)?;
            r.float(speed)?;
            r.list(changed, |r, (library, name)| {
                r.int(library)?;
                r.text(name)
            })
        }
        Recipe::Movie(sprite) => r.int(sprite),
        Recipe::Box(size) => r.ints(size),
        Recipe::Solid(saved) => r.text(saved),
    }
}
fn trim(r: &mut impl Row, t: &mut Trim) -> Option<()> {
    r.ints(&mut t.size)?;
    r.ints(&mut t.color)?;
    style(r, &mut t.style)?;
    r.text(&mut t.cg)?;
    r.text(&mut t.flat)?;
    r.text(&mut t.text)?;
    r.int(&mut t.align)?;
    r.int(&mut t.line_space)
}
fn scroll(r: &mut impl Row, s: &mut Scroll) -> Option<()> {
    r.int(&mut s.length)?;
    r.int(&mut s.thick)?;
    r.ints(&mut s.ends)?;
    [&mut s.total, &mut s.view, &mut s.at, &mut s.step]
        .into_iter()
        .try_for_each(|n| r.int(n))?;
    r.float(&mut s.rate)?;
    r.text(&mut s.cg)
}
fn kind<R: Row>(r: &mut R, kind: &mut Kind) -> Option<()> {
    let mut code = kind.code().unwrap_or(-1);
    r.int(&mut code)?;
    if R::READS {
        *kind = if code < 0 {
            Kind::Picture
        } else {
            Kind::of_code(code)?
        };
    }
    match kind {
        Kind::Picture => Some(()),
        Kind::Button(button) => {
            trim(r, &mut button.trim)?;
            r.flag(&mut button.enabled)
        }
        Kind::Check(check) => {
            trim(r, &mut check.trim)?;
            r.flag(&mut check.on)?;
            r.flag(&mut check.button)
        }
        Kind::Scroll(bar) => scroll(r, bar),
        Kind::Layout(layout) => {
            r.int(&mut layout.way)?;
            r.maybe(&mut layout.wrap, Row::int)?;
            r.int(&mut layout.wrap_size)?;
            r.int(&mut layout.align)?;
            r.ints(&mut layout.padding)
        }
        Kind::Radio(members) => r.list(members, Row::int),
    }
}

/// A motion, and how many pictures it changes through.
#[derive(Debug, Default)]
struct Move(Option<Motion>, i32);
fn motion(r: &mut impl Row, Move(slot, pictures): &mut Move) -> Option<()> {
    let m = slot.get_or_insert_with(|| Motion {
        what: What::Place,
        from: [0.0; 3],
        to: [0.0; 3],
        begin: 0,
        end: 0,
        name: Vec::new(),
        pictures: Vec::new(),
    });
    r.one_of(&mut m.what, &WHAT)?;
    m.from
        .iter_mut()
        .chain(&mut m.to)
        .try_for_each(|v| r.long(v))?;
    r.int(&mut m.begin)?;
    r.int(&mut m.end)?;
    r.text(&mut m.name)?;
    r.int(pictures)
}
/// A part in a row. The part itself has neither looks nor motions here.
#[derive(Debug)]
struct Saved {
    number: i32,
    part: Part,
    looks: [Look; LOOKS],
    motions: Vec<Move>,
}
impl Default for Saved {
    fn default() -> Self {
        Self {
            number: 0,
            part: Scene::blank(0),
            looks: Default::default(),
            motions: Vec::new(),
        }
    }
}
fn part(
    r: &mut impl Row,
    part: &mut Part,
    looks: &mut [Look; LOOKS],
    motions: &mut Vec<Move>,
) -> Option<()> {
    let mut at = i32::try_from(part.look).ok()?;
    r.int(&mut at)?;
    part.look = usize::try_from(at).ok().filter(|n| *n < LOOKS)?;
    looks.iter_mut().try_for_each(|l| look(r, l))?;
    params(r, &mut part.own)?;
    params(r, &mut part.all)?;
    r.list(&mut part.children, Row::int)?;
    [
        &mut part.controller,
        &mut part.delegate,
        &mut part.deform,
        &mut part.origin,
    ]
    .into_iter()
    .try_for_each(|n| r.int(n))?;
    [
        &mut part.clickable,
        &mut part.pass_cursor,
        &mut part.locked,
        &mut part.want_save,
        &mut part.draggable,
        &mut part.window,
    ]
    .into_iter()
    .try_for_each(|n| r.flag(n))?;
    r.ints(&mut part.sounds)?;
    part.sound_names.iter_mut().try_for_each(|n| r.text(n))?;
    r.maybe(&mut part.linked_to, Row::int)?;
    r.maybe(&mut part.linked_from, Row::int)?;
    r.int(&mut part.check_link)?;
    r.int(&mut part.filter)?;
    r.ints(&mut part.margin)?;
    r.list(motions, motion)?;
    kind(r, &mut part.kind)
}
fn controllers(r: &mut impl Row, c: &mut Controllers) -> Option<()> {
    r.list(&mut c.hidden, Row::flag)?;
    r.int(&mut c.active)
}
/// Who is saved.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Who {
    /// All parts, wanted or not.
    All,
    Wanted,
    /// Those that are wanted and can be seen.
    Seen,
}

impl Parts {
    pub(super) fn save(&mut self, who: Who) -> Option<Vec<i32>> {
        self.back.update();
        self.scene.update();
        let mut out = named(NAME);
        out.push(VERSION);
        controllers(&mut out, &mut self.scene.controllers)?;
        let saves = |n: &i32| {
            who == Who::All
                || self.scene.get(*n).is_some_and(|p| p.want_save)
                    && (who == Who::Wanted || self.scene.visible(*n, true))
        };
        let numbers = self
            .scene
            .order
            .iter()
            .copied()
            .filter(saves)
            .collect::<Vec<_>>();
        out.push(i32::try_from(numbers.len()).ok()?);
        for number in numbers {
            let one = self.scene.get_mut(number)?;
            out.push(number);
            let mut looks = [0, 1, 2].map(|i| Look::of(&one.faces[i]));
            let moves = one.motions.iter().map(|m| {
                let bare = Motion {
                    pictures: Vec::new(),
                    ..m.clone()
                };
                Move(Some(bare), m.pictures.len() as i32)
            });
            let mut moves = moves.collect();
            part(&mut out, one, &mut looks, &mut moves)?;
        }
        Some(out)
    }
    /// Puts parts there as they were saved, in place of all that are there.
    pub(super) fn load(
        &mut self,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
        row: &[i32],
        back: bool,
    ) -> Outcome<bool> {
        let read = || {
            let mut r = Numbers::named(row, NAME)?;
            (r.int()? == VERSION).then_some(())?;
            let mut stacks = Controllers::default();
            controllers(&mut r, &mut stacks)?;
            let stacked = stacks.active == OVERLAY
                || usize::try_from(stacks.active).is_ok_and(|n| n < stacks.hidden.len());
            (stacked || stacks.hidden.is_empty()).then_some(())?;
            let mut all: Vec<Saved> = Vec::new();
            r.list(&mut all, |r, s| {
                Row::int(r, &mut s.number)?;
                part(r, &mut s.part, &mut s.looks, &mut s.motions)
            })?;
            r.is_end().then_some((stacks, all))
        };
        let Some((stacks, all)) = read() else {
            log::warn!("System4 parts: the saved parts cannot be read");
            return Ok(false);
        };
        let pictures = |m: &Move| match m {
            Move(Some(m), count) if *count > 0 => {
                let recipe = Recipe::Row {
                    name: m.name.clone(),
                    first: m.from[0] as i32,
                    count: *count,
                    span: 0,
                    at: 0,
                };
                Some(Look {
                    recipe,
                    area: [0; 4],
                })
            }
            _ => None,
        };
        // Looks first, and then the pictures of motions, in the order of the parts.
        let mut looks = all
            .iter()
            .flat_map(|s| s.looks.iter().cloned())
            .collect::<Vec<_>>();
        looks.extend(all.iter().flat_map(|s| &s.motions).filter_map(pictures));
        let mut faces = self.cook(desk, fonts, &looks)?;
        let mut rows = faces.split_off(all.len() * LOOKS).into_iter();
        let mut faces = faces.into_iter();
        if !back {
            self.let_all_go();
        } else {
            self.back.release_all();
            self.back.gone.clear();
        }
        let scene = if back {
            &mut self.back
        } else {
            &mut self.scene
        };
        scene.controllers = stacks;
        let mut kinships = Vec::new();
        for Saved {
            number,
            mut part,
            looks: _,
            motions,
        } in all
        {
            for face in &mut part.faces {
                *face = faces.next().unwrap_or_default();
            }
            part.motions = motions
                .into_iter()
                .filter_map(|Move(motion, count)| {
                    let mut motion = motion?;
                    if count > 0
                        && let Some(Body::Loop(row)) = rows.next().map(|f| f.body)
                    {
                        motion.pictures = row.frames;
                    }
                    Some(motion)
                })
                .collect();
            if let Kind::Scroll(bar) = &part.kind {
                part.faces[0].size = bar.size();
            }
            kinships.push((number, std::mem::take(&mut part.children)));
            if matches!(
                part.kind,
                Kind::Button(_) | Kind::Check(_) | Kind::Scroll(_)
            ) {
                if back {
                    &mut self.stale_behind
                } else {
                    &mut self.stale
                }
                .push(number);
            }
            scene.restore(number, part);
        }
        for (parent, children) in kinships {
            for child in children {
                scene.adopt(child, parent);
            }
        }
        scene.update();
        Ok(true)
    }
}
