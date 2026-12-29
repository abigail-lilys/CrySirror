//! Flat files: pictures on time lines, within each other, and clouds of particles.
//!
//! Format and behaviour: libsys4 `flat.c` and xsystem4 `parts/flat.c`.
use super::super::{Answer, Desk, Outcome, Reader, inflate, int, truth};
use super::{
    Parts,
    faces::look,
    shelf::{Shown, Want, find},
    space::{Matrix, NORMAL, Sheet},
};
use crate::assets::Class;
use crysirror_resource::legacy_stream::Mt19937_1998;
use std::{collections::BTreeMap, ops::Range, sync::Arc};

/// How deep time lines may lie within each other.
const DEPTH: usize = 32;
/// How many pictures one flat may show.
const MOST: usize = 8192;

#[derive(Clone, Debug, Default, PartialEq)]
struct Key {
    at: [f32; 2],
    scale: [f32; 2],
    turn: [f32; 3],
    add: [i32; 3],
    multiply: [i32; 3],
    alpha: i32,
    area: [i32; 4],
    filter: i32,
    origin: [i32; 2],
    align: i32,
    /// Turned over left to right, and top to bottom.
    over: [bool; 2],
}
#[derive(Debug, Default)]
struct ScriptKey {
    frame: i32,
    jump: Option<i32>,
    stop: bool,
}
#[derive(Debug)]
enum Track {
    /// The keys of all frames, and where those of each frame begin.
    Pictures {
        keys: Vec<Key>,
        starts: Vec<usize>,
    },
    Script(Vec<ScriptKey>),
}
#[derive(Debug)]
struct Line {
    library: Vec<u8>,
    /// Which library that is.
    index: Option<usize>,
    begin: i32,
    frames: i32,
    track: Track,
}
impl Line {
    /// The frame of its own at a frame of what it is in.
    fn local(&self, frame: i32) -> Option<usize> {
        let local = frame.checked_sub(self.begin)?;
        (local < self.frames)
            .then(|| usize::try_from(local).ok())
            .flatten()
    }
    fn keys(&self, frame: usize) -> &[Key] {
        match &self.track {
            Track::Pictures { keys, starts } => match (starts.get(frame), starts.get(frame + 1)) {
                (Some(from), Some(to)) => &keys[*from..*to],
                _ => &[],
            },
            Track::Script(_) => &[],
        }
    }
}
fn last_frame(lines: &[Line]) -> i32 {
    lines
        .iter()
        .map(|l| l.begin.saturating_add(l.frames))
        .max()
        .unwrap_or(0)
        .max(0)
        - 1
}
#[derive(Debug)]
enum Library {
    /// Where in the file its image is.
    Picture(Range<usize>),
    Lines(Vec<Line>),
    /// Pictures that follow each other: the first, how long each lasts, and what
    /// comes after the last one.
    Loop {
        name: Vec<u8>,
        span: i32,
        how: i32,
        pictures: Vec<usize>,
    },
    Cloud(Box<Cloud>),
    Other,
}
#[derive(Debug)]
pub(super) struct File {
    fps: i32,
    view_width: i32,
    meter: f32,
    size: [i32; 2],
    lines: Vec<Line>,
    names: Vec<Vec<u8>>,
    libraries: Vec<Library>,
}
/// A file with the pictures of its libraries.
#[derive(Debug)]
pub(super) struct Open {
    file: Arc<File>,
    pictures: Vec<Option<Arc<Shown>>>,
}
impl Open {
    fn size(&self) -> [i32; 2] {
        if self.file.size.iter().all(|n| *n > 0) {
            return self.file.size;
        }
        let most = |axis: usize| {
            self.pictures
                .iter()
                .flatten()
                .map(|p| p.size[axis] as i32)
                .max()
                .unwrap_or(0)
        };
        [most(0), most(1)]
    }
}

impl<'a> Reader<'a> {
    fn float(&mut self) -> Option<f32> {
        Some(f32::from_bits(self.int()? as u32))
    }
    fn floats<const N: usize>(&mut self) -> Option<[f32; N]> {
        let mut out = [0.0; N];
        for v in &mut out {
            *v = self.float()?;
        }
        Some(out)
    }
    fn numbers<const N: usize>(&mut self) -> Option<[i32; N]> {
        let mut out = [0; N];
        for v in &mut out {
            *v = self.int()?;
        }
        Some(out)
    }
    fn align(&mut self) {
        self.at = self.at.next_multiple_of(4).min(self.bytes.len());
    }
    /// A text with its length before it.
    fn name(&mut self) -> Option<Vec<u8>> {
        let size = usize::try_from(self.int()?).ok()?;
        let name = self.take(size)?.to_vec();
        self.align();
        Some(name)
    }
    fn section(&mut self, magic: &[u8; 4]) -> Option<&'a [u8]> {
        let rest = &self.bytes[self.at..];
        if rest.get(..4)? != magic {
            return None;
        }
        let size = u32::from_le_bytes(rest.get(4..8)?.try_into().ok()?) as usize;
        let body = &rest[8..rest.len().min(size.saturating_add(8))];
        self.at += 8 + body.len();
        Some(body)
    }
}
fn key(r: &mut Reader<'_>, version: i32) -> Option<Key> {
    let at = if version <= 4 {
        r.numbers::<2>()?.map(|n| n as f32)
    } else {
        r.floats()?
    };
    let (scale, turn) = (r.floats()?, r.floats()?);
    let (add, multiply, alpha, area, filter) =
        (r.numbers()?, r.numbers()?, r.int()?, r.numbers()?, r.int()?);
    if version > 8 {
        r.int()?;
    }
    let origin = r.numbers()?;
    let align = if version > 7 { r.int()? } else { 1 };
    let [upside_down, mirrored] = r.numbers()?.map(|n| n != 0);
    Some(Key {
        at,
        scale,
        turn,
        add,
        multiply,
        alpha,
        area,
        filter,
        origin,
        align,
        over: [mirrored, upside_down],
    })
}
fn line(r: &mut Reader<'_>, version: i32) -> Option<Line> {
    r.name()?;
    let library = r.name()?;
    let [kind, begin, frames] = r.numbers()?;
    let track = match kind {
        3 => {
            let (mut keys, mut starts) = (Vec::new(), vec![0]);
            // Later versions have any number of keys for a frame.
            for _ in 0..frames.max(0) {
                let count = if version < 15 { 1 } else { r.items(1)? };
                for _ in 0..count {
                    keys.push(key(r, version)?);
                }
                starts.push(keys.len());
            }
            Track::Pictures { keys, starts }
        }
        5 => {
            let mut keys = Vec::new();
            for _ in 0..r.items(8)? {
                let mut key = ScriptKey {
                    frame: r.int()?,
                    ..Default::default()
                };
                loop {
                    match r.int()? {
                        0 => break,
                        1 => key.jump = Some(r.int()?),
                        2 => key.stop = true,
                        3 => _ = r.name()?,
                        _ => return None,
                    }
                }
                keys.push(key);
            }
            Track::Script(keys)
        }
        _ => return None,
    };
    Some(Line {
        library,
        index: None,
        begin,
        frames,
        track,
    })
}
/// Reads time lines, as many as can be understood.
fn lines(bytes: &[u8], version: i32) -> Option<Vec<Line>> {
    let unpacked;
    let mut r = Reader::new(bytes);
    if version >= 4 {
        let size = usize::try_from(r.int()?).ok()?;
        unpacked = inflate(&bytes[4..], size)?;
        r = Reader::new(&unpacked);
    }
    let count = r.items(20)?;
    let mut out = Vec::new();
    for n in 0..count {
        let Some(line) = line(&mut r, version) else {
            log::warn!("System4 flat: time line {n} of {count} cannot be read");
            break;
        };
        out.push(line);
    }
    Some(out)
}
impl File {
    pub(super) fn read(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader::new(bytes);
        // Names and small libraries of a file that begins so are covered.
        let covered = r.section(b"ELNA").is_some();
        let head = r.section(b"FLAT")?;
        r.section(b"TMNL");
        let main = r.section(b"MTLC")?;
        let shelf = r.section(b"LIBL")?;
        let mut h = Reader::new(head);
        let mut version = 0;
        if head.len() == 64 {
            version = h.int()?;
        }
        let (fps, [view_width, _]) = (h.int()?, h.numbers()?);
        let ([_, meter], size) = (h.floats()?, h.numbers()?);
        if head.len() == 32 {
            version = h.int()?;
        }
        let mut file = Self {
            fps,
            view_width,
            meter,
            size,
            lines: lines(main, version).unwrap_or_default(),
            names: Vec::new(),
            libraries: Vec::new(),
        };
        let uncover = |bytes: &[u8]| {
            bytes
                .iter()
                .map(|b| if covered { b ^ 0x55 } else { *b })
                .collect::<Vec<_>>()
        };
        let mut r = Reader::new(shelf);
        for _ in 0..r.items(12)? {
            let Some((name, kind, body)) = (|| {
                let name = uncover(&r.name()?);
                let (kind, size) = (r.int()?, usize::try_from(r.int()?).ok()?);
                let body = r.take(size)?;
                r.align();
                Some((name, kind, body))
            })() else {
                log::warn!("System4 flat: the libraries end early");
                break;
            };
            let library = match kind {
                // A word before the image says whether smaller copies are wanted.
                2 => {
                    let begin = body.as_ptr().addr() - bytes.as_ptr().addr();
                    let skip = if version > 0 { 4 } else { 0 };
                    (body.len() >= skip).then(|| Library::Picture(begin + skip..begin + body.len()))
                }
                5 => lines(body, version).map(Library::Lines),
                6 => (|| {
                    let body = uncover(body);
                    let mut r = Reader::new(&body);
                    Some(Library::Loop {
                        name: r.name()?,
                        span: r.int()?,
                        how: r.int()?,
                        pictures: Vec::new(),
                    })
                })(),
                7 => Cloud::read(&uncover(body), version).map(|c| Library::Cloud(Box::new(c))),
                _ => None,
            };
            if library.is_none() {
                log::warn!("System4 flat: a library of kind {kind} cannot be read");
            }
            file.names.push(name);
            file.libraries.push(library.unwrap_or(Library::Other));
        }
        file.link();
        Some(file)
    }
    /// Finds what names mean.
    fn link(&mut self) {
        let mut index = BTreeMap::new();
        for (i, name) in self.names.iter().enumerate() {
            index.entry(name.clone()).or_insert(i);
        }
        let set = |lines: &mut Vec<Line>| {
            lines
                .iter_mut()
                .for_each(|l| l.index = index.get(&l.library).copied())
        };
        set(&mut self.lines);
        for library in &mut self.libraries {
            match library {
                Library::Lines(lines) => set(lines),
                Library::Cloud(cloud) => cloud.index = index.get(&cloud.library).copied(),
                Library::Loop { name, pictures, .. } => {
                    pictures.extend(index.get(name).copied());
                    let Some(dot) = name
                        .iter()
                        .rposition(|b| *b == b'.')
                        .filter(|_| !pictures.is_empty())
                    else {
                        continue;
                    };
                    for n in 1.. {
                        let next =
                            [&name[..dot], format!("_{n:02}").as_bytes(), &name[dot..]].concat();
                        let Some(i) = index.get(&next) else {
                            break;
                        };
                        pictures.push(*i);
                    }
                }
                Library::Picture(_) | Library::Other => {}
            }
        }
    }
    /// The picture that a library shows after a number of frames.
    fn picture(&self, library: usize, frame: i32) -> Option<usize> {
        match self.libraries.get(library)? {
            Library::Picture(_) => Some(library),
            Library::Loop {
                span,
                how,
                pictures,
                ..
            } => {
                let total = pictures.len() as i32;
                let at = if *span > 0 { frame / span } else { 0 };
                let at = match how {
                    _ if total <= 1 => 0,
                    0 => at.min(total - 1),
                    1 => at % total,
                    2 => {
                        let at = at % (total * 2 - 2);
                        if at < total { at } else { total * 2 - 2 - at }
                    }
                    _ => 0,
                };
                pictures.get(at as usize).copied()
            }
            _ => None,
        }
    }
    fn end(&self) -> i32 {
        last_frame(&self.lines)
    }
}

/// Where a set of time lines is.
#[derive(Clone, Debug)]
struct State {
    frame: i32,
    jump: Option<i32>,
    stopped: bool,
    /// The next step stays at this frame, to look at its scripts.
    hold: bool,
    /// For each script the key that was done last.
    done: Vec<Option<Option<usize>>>,
    children: Vec<Option<Box<State>>>,
}
impl State {
    fn new(lines: usize) -> Self {
        Self {
            frame: 0,
            jump: None,
            stopped: false,
            hold: true,
            done: vec![None; lines],
            children: vec![None; lines],
        }
    }
    /// Goes on by a frame. Says whether anything changed.
    fn step(&mut self, file: &File, lines: &[Line], depth: usize) -> bool {
        let before = self.frame;
        // Scripts may send each other in circles.
        for _ in 0..1000 {
            let next = self
                .jump
                .take()
                .unwrap_or(self.frame + i32::from(!self.stopped && !self.hold));
            self.hold = false;
            self.frame = next.max(0).min(last_frame(lines));
            self.scripts(lines);
            if self.jump.is_none() {
                break;
            }
        }
        let mut changed = self.frame != before;
        for (line, child) in lines.iter().zip(&mut self.children) {
            if !matches!(line.track, Track::Pictures { .. }) {
                continue;
            }
            if line.local(self.frame).is_none() {
                *child = None;
                continue;
            }
            if let Some(Library::Lines(inner)) = line.index.map(|i| &file.libraries[i])
                && depth < DEPTH
            {
                let child = child.get_or_insert_with(|| Box::new(Self::new(inner.len())));
                changed |= child.step(file, inner, depth + 1);
            }
        }
        changed
    }
    fn scripts(&mut self, lines: &[Line]) {
        if self.stopped {
            return;
        }
        for (line, done) in lines.iter().zip(&mut self.done) {
            let Track::Script(keys) = &line.track else {
                continue;
            };
            let now = keys
                .iter()
                .take_while(|k| k.frame <= self.frame)
                .count()
                .checked_sub(1);
            if done.replace(now) == Some(now) {
                continue;
            }
            if let Some(key) = now.map(|n| &keys[n]) {
                if key.jump.is_some() {
                    self.jump = key.jump;
                } else {
                    self.stopped |= key.stop;
                }
            }
        }
    }
}
/// A flat file that a part shows.
#[derive(Clone, Debug)]
pub(super) struct Flat {
    pub(super) name: Vec<u8>,
    open: Option<Arc<Open>>,
    pub(super) stopped: bool,
    /// Has to look at the frame it was put on.
    fresh: bool,
    elapsed: i32,
    pub(super) speed: f32,
    skip: i32,
    state: State,
    /// Pictures that a script put in the place of others, by their libraries.
    pub(super) changed: BTreeMap<usize, (Vec<u8>, Arc<Shown>)>,
}
impl Default for Flat {
    fn default() -> Self {
        Self {
            name: Vec::new(),
            open: None,
            stopped: false,
            fresh: false,
            elapsed: 0,
            speed: 1.0,
            skip: 0,
            state: State::new(0),
            changed: BTreeMap::new(),
        }
    }
}
impl Flat {
    fn new(name: Vec<u8>, open: Arc<Open>) -> Self {
        let state = State::new(open.file.lines.len());
        Self {
            name,
            open: Some(open),
            state,
            ..Default::default()
        }
    }
    pub(super) fn is_open(&self) -> bool {
        self.open.is_some()
    }
    pub(super) fn size(&self) -> [i32; 2] {
        self.open.as_ref().map_or([0, 0], |o| o.size())
    }
    pub(super) fn frame(&self) -> i32 {
        self.state.frame + self.skip
    }
    fn end(&self) -> i32 {
        self.open.as_ref().map_or(-1, |o| o.file.end())
    }
    /// Puts it on a frame, whose scripts are done at the next update.
    fn put_on(&mut self, frame: i32) {
        self.state.frame = frame.max(0).min(self.end());
        (self.state.stopped, self.state.hold) = (false, true);
        (self.skip, self.fresh, self.elapsed) = (0, true, 0);
    }
    pub(super) fn go(&mut self, frame: i32) {
        if frame < self.state.frame {
            self.put_on(frame);
        } else {
            self.skip = frame - self.state.frame;
            self.elapsed = 0;
        }
    }
    pub(super) fn begin(&mut self) {
        self.state = State::new(self.open.as_ref().map_or(0, |o| o.file.lines.len()));
        (self.skip, self.fresh, self.elapsed) = (0, true, 0);
    }
    /// Lets time pass. Says whether it looks different.
    pub(super) fn step(&mut self, passed: i32) -> bool {
        let Some(file) = self
            .open
            .as_ref()
            .map(|o| o.file.clone())
            .filter(|f| f.fps > 0)
        else {
            return false;
        };
        let mut steps = 0;
        if self.skip > 0 {
            // More than all frames twice shows nothing new.
            steps = std::mem::take(&mut self.skip).min(file.end().saturating_mul(2).max(1));
            self.elapsed = 0;
        } else if std::mem::take(&mut self.fresh) {
            (steps, self.elapsed) = (1, 0);
        } else if !self.stopped {
            self.elapsed = self
                .elapsed
                .saturating_add((passed as f32 * self.speed) as i32);
            let due = i64::from(self.elapsed) * i64::from(file.fps) / 1000;
            self.elapsed -= (due * 1000 / i64::from(file.fps)) as i32;
            steps = due.clamp(0, 10_000) as i32;
        }
        let mut changed = false;
        for _ in 0..steps {
            changed |= self.state.step(&file, &file.lines, 0);
        }
        changed
    }
    /// What shows, from the lowest to the highest.
    pub(super) fn sheets(&self, root: Matrix, alpha: f32) -> Vec<Sheet> {
        let mut out = Vec::new();
        if let Some(open) = &self.open {
            let file = open.file.as_ref();
            let paint = Paint {
                matrix: root,
                alpha,
                add: [0.0; 3],
                multiply: [1.0; 3],
                filter: NORMAL,
            };
            let cx = Showing {
                flat: self,
                pictures: &open.pictures,
                file,
                root,
                alpha,
            };
            cx.lines(&self.state, &file.lines, &paint, &mut Vec::new(), &mut out);
        }
        out
    }
}
#[derive(Clone, Debug)]
struct Paint {
    matrix: Matrix,
    alpha: f32,
    add: [f32; 3],
    multiply: [f32; 3],
    filter: i32,
}
fn share(color: [i32; 3]) -> [f32; 3] {
    color.map(|c| c as f32 / 255.0)
}
/// The matrix of a key, of which some parts may be left out.
fn key_matrix(key: &Key, turned: bool, scaled: bool, origin: bool, over: [bool; 2]) -> Matrix {
    let mut m = Matrix::ONE.moved(key.at[0], key.at[1]);
    if turned {
        m = m
            .turned(2, key.turn[2])
            .turned(0, -key.turn[0])
            .turned(1, key.turn[1]);
    }
    if scaled {
        m = m.scaled(key.scale[0], key.scale[1]);
    }
    if origin {
        m = m.moved(-key.origin[0] as f32, -key.origin[1] as f32);
    }
    if over != [false, false] {
        let [x, y] = over.map(|o| if o { -1.0 } else { 1.0 });
        m = m.scaled(x, y);
    }
    m
}
fn shift(align: i32, [w, h]: [i32; 2]) -> [f32; 2] {
    if !(1..=9).contains(&align) {
        return [0.0; 2];
    }
    [
        -(w * ((align - 1) % 3)) as f32 / 2.0,
        -(h * ((align - 1) / 3)) as f32 / 2.0,
    ]
}
struct Showing<'a> {
    flat: &'a Flat,
    pictures: &'a [Option<Arc<Shown>>],
    file: &'a File,
    root: Matrix,
    alpha: f32,
}
impl<'a> Showing<'a> {
    fn picture(&self, library: usize) -> Option<&Arc<Shown>> {
        self.flat
            .changed
            .get(&library)
            .map(|c| &c.1)
            .or(self.pictures.get(library)?.as_ref())
    }
    fn lines(
        &self,
        state: &State,
        lines: &'a [Line],
        paint: &Paint,
        above: &mut Vec<&'a Key>,
        out: &mut Vec<Sheet>,
    ) {
        // The first line is the uppermost.
        for (line, child) in lines.iter().zip(&state.children).rev() {
            let (Some(local), Some(index)) = (line.local(state.frame), line.index) else {
                continue;
            };
            if out.len() >= MOST {
                return;
            }
            if let Library::Cloud(cloud) = &self.file.libraries[index] {
                self.cloud(cloud, line, local, paint.alpha, above, out);
                continue;
            }
            for key in line.keys(local) {
                let inner = Paint {
                    matrix: paint
                        .matrix
                        .then(key_matrix(key, true, true, true, key.over)),
                    alpha: paint.alpha * key.alpha as f32 / 255.0,
                    add: [0, 1, 2].map(|i| paint.add[i] + share(key.add)[i]),
                    multiply: [0, 1, 2].map(|i| paint.multiply[i] * share(key.multiply)[i]),
                    filter: if key.filter == NORMAL {
                        paint.filter
                    } else {
                        key.filter
                    },
                };
                if let (Library::Lines(lines), Some(child)) = (&self.file.libraries[index], child) {
                    above.push(key);
                    self.lines(child, lines, &inner, above, out);
                    above.pop();
                } else if let Some(picture) = self
                    .file
                    .picture(index, local as i32)
                    .and_then(|i| self.picture(i))
                {
                    let size = picture.size.map(|n| n as i32);
                    let [x, y, w, h] = key.area;
                    let crop = if w != 0 && h != 0 {
                        key.area
                    } else {
                        [0, 0, size[0], size[1]]
                    };
                    let [dx, dy] = shift(key.align, [crop[2], crop[3]]);
                    out.push(Sheet {
                        picture: picture.clone(),
                        crop,
                        place: inner.matrix.moved(dx - x as f32, dy - y as f32).flat(),
                        alpha: inner.alpha,
                        add: inner.add,
                        multiply: inner.multiply,
                        filter: inner.filter,
                    });
                }
            }
        }
    }
    fn cloud(
        &self,
        cloud: &Cloud,
        line: &Line,
        local: usize,
        alpha: f32,
        above: &[&Key],
        out: &mut Vec<Sheet>,
    ) {
        let (Some(index), Some(now)) = (cloud.index, line.keys(local).first()) else {
            return;
        };
        let Some(first) = self.file.picture(index, 0).and_then(|i| self.picture(i)) else {
            return;
        };
        if cloud.life <= 0 || self.file.fps <= 0 {
            return;
        }
        let align = if (1..=9).contains(&cloud.align) {
            cloud.align
        } else {
            5
        };
        let align = shift(align, first.size.map(|n| n as i32));
        let whole = cloud.follows != 0;
        let mut base = self.root;
        for key in above {
            let over = [0, 1].map(|i| key.over[i] && (whole || cloud.keeps[6 + i] != 0));
            base = base.then(key_matrix(
                key,
                whole || cloud.keeps[1] != 0,
                whole || cloud.keeps[2] != 0,
                whole,
                over,
            ));
        }
        let local = local as i32;
        let births = (line.frames - cloud.life + 1).max(1);
        for birth in (local - cloud.life + 1).max(0)..=local.min(births - 1) {
            let Some(born) = line.keys(birth as usize).first() else {
                continue;
            };
            let age = local - birth;
            let key = cloud.key(born, now);
            let over = [0, 1].map(|i| key.over[i] && (whole || cloud.keeps[6 + i] != 0));
            let kept = |i: usize| whole || cloud.keeps[i] != 0;
            let matrix = base.then(key_matrix(&key, kept(1), kept(2), whole, over));
            let alpha = if kept(0) {
                alpha * key.alpha as f32 / 255.0
            } else {
                self.alpha
            };
            let filter = if cloud.filter != NORMAL {
                cloud.filter
            } else if kept(5) {
                key.filter
            } else {
                NORMAL
            };
            let Some(picture) = self.file.picture(index, age).and_then(|i| self.picture(i)) else {
                continue;
            };
            let speed = cloud.parent_speed(line, birth as usize);
            for bit in cloud.particles(self.file, birth, age, line.frames, speed) {
                if out.len() >= MOST {
                    return;
                }
                let place = matrix
                    .moved(bit.at[0], bit.at[1])
                    .turned(2, bit.turn[2])
                    .turned(0, -bit.turn[0])
                    .turned(1, bit.turn[1])
                    .scaled(bit.scale[0], bit.scale[1])
                    .moved(align[0], align[1]);
                out.push(Sheet {
                    picture: picture.clone(),
                    crop: [0, 0, picture.size[0] as i32, picture.size[1] as i32],
                    place: place.flat(),
                    alpha: alpha * bit.alpha,
                    add: if kept(3) { share(key.add) } else { [0.0; 3] },
                    multiply: if kept(4) {
                        share(key.multiply)
                    } else {
                        [1.0; 3]
                    },
                    filter,
                });
            }
        }
    }
}

/// A value at birth and at death, each with a range around it.
type Span = [f32; 4];
/// Particles that are born, fly and vanish.
#[derive(Debug, Default)]
struct Cloud {
    library: Vec<u8>,
    index: Option<usize>,
    align: i32,
    /// Where they are born: at one place, on a ball, a ring or a rectangle.
    shape: i32,
    reach: [f32; 2],
    count: i32,
    life: i32,
    /// Of the whole, of x and of y.
    scales: [Span; 3],
    /// Death takes the same place in its range as birth.
    same_scale: bool,
    aim: i32,
    direction: [f32; 3],
    cone: f32,
    /// 1 stays with what the cloud is in, 2 with where that was at birth, and 0
    /// picks by the next ones.
    follows: i32,
    /// The same for the place alone.
    place: i32,
    /// Alpha, turn, scale, added and multiplied colour, filter, and the two ways to
    /// be turned over: 1 as it is now, 2 as it was at birth.
    keeps: [i32; 8],
    speed: f32,
    acceleration: f32,
    way: f32,
    curve: f32,
    jitter: f32,
    falls: bool,
    weight: f32,
    air: f32,
    points_ahead: bool,
    turns: [Span; 3],
    same_turn: bool,
    fade: [i32; 2],
    filter: i32,
    seed: i32,
}
struct Bit {
    at: [f32; 2],
    scale: [f32; 2],
    turn: [f32; 3],
    alpha: f32,
}
struct Dice(Mt19937_1998);
impl Dice {
    fn next(&mut self) -> f32 {
        self.0.next_u32() as f32 / 4_294_967_296.0
    }
    fn signed(&mut self) -> f32 {
        self.next() - 0.5
    }
    fn direction(&mut self) -> [f32; 3] {
        let v = [self.signed(), self.signed(), self.signed()];
        unit(v)
    }
    fn between(&mut self, [begin, begin_range, end, end_range]: Span, same: bool, t: f32) -> f32 {
        let (first, second) = (self.signed() * begin_range, self.signed() * end_range);
        let (begin, end) = (begin + first, end + if same { first } else { second });
        begin + (end - begin) * t
    }
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn unit(v: [f32; 3]) -> [f32; 3] {
    let length = dot(v, v).sqrt();
    if length < f32::EPSILON {
        [0.0; 3]
    } else {
        v.map(|n| n / length)
    }
}
impl Cloud {
    fn read(bytes: &[u8], version: i32) -> Option<Self> {
        let r = &mut Reader::new(bytes);
        let new = version >= 1;
        let spans = |r: &mut Reader<'_>| -> Option<([Span; 3], bool)> {
            let mut spans = [[0.0; 4]; 3];
            for span in &mut spans {
                *span = if new {
                    r.floats()?
                } else {
                    let [begin, end] = r.floats()?;
                    [begin, 0.0, end, 0.0]
                };
            }
            Some((spans, version > 5 && r.int()? != 0))
        };
        let mut c = Self {
            library: r.name()?,
            align: if new { r.int()? } else { 5 },
            ..Default::default()
        };
        (c.shape, c.reach) = (r.int()?, r.floats()?);
        [c.count, c.life] = r.numbers()?;
        (c.scales, c.same_scale) = spans(r)?;
        (c.aim, c.direction, c.cone) = (r.int()?, r.floats()?, r.float()?);
        c.follows = r.int()?;
        c.place = if version > 2 { r.int()? } else { 2 };
        if version > 9 {
            r.int()?;
        }
        if version > 1 {
            c.keeps = r.numbers()?;
        }
        [c.speed, c.acceleration, c.way, c.curve] = r.floats()?;
        if version > 1 {
            c.jitter = r.float()?;
        }
        (c.falls, [c.weight, c.air]) = (r.int()? != 0, r.floats()?);
        c.points_ahead = version > 1 && r.int()? != 0;
        (c.turns, c.same_turn) = spans(r)?;
        (c.fade, c.filter, c.seed) = (r.numbers()?, r.int()?, r.int()?);
        Some(c)
    }
    /// The key that counts for particles of one birth.
    fn key(&self, born: &Key, now: &Key) -> Key {
        if self.follows == 1 {
            return now.clone();
        }
        let mut key = born.clone();
        if self.follows != 0 {
            return key;
        }
        let now_for = |i: usize| self.keeps[i] == 1;
        if self.place == 1 {
            key.at = now.at;
        }
        if now_for(0) {
            key.alpha = now.alpha;
        }
        if now_for(1) {
            key.turn = now.turn;
        }
        if now_for(2) {
            key.scale = now.scale;
        }
        if now_for(3) {
            key.add = now.add;
        }
        if now_for(4) {
            key.multiply = now.multiply;
        }
        if now_for(5) {
            key.filter = now.filter;
        }
        for i in 0..2 {
            if now_for(6 + i) {
                key.over[i] = now.over[i];
            }
        }
        key
    }
    /// How many are born in a frame, so that all are born while the last can still
    /// live to its end.
    fn born(&self, birth: i32, frames: i32) -> i32 {
        let births = frames - self.life + 1;
        let up_to = |n: i32, rate: f32| (n as f32 * rate) as i32;
        if births <= 1 {
            self.count
        } else if self.count <= 1 {
            i32::from(birth == 0)
        } else if self.count >= births {
            let rate = self.count as f32 / births as f32;
            up_to(birth + 1, rate) - up_to(birth, rate)
        } else if birth == 0 {
            1
        } else {
            let rate = (self.count - 1) as f32 / (births - 1) as f32;
            up_to(birth, rate) - up_to(birth - 1, rate)
        }
    }
    fn parent_speed(&self, line: &Line, birth: usize) -> [f32; 2] {
        let at = |n: usize| line.keys(n).first().map(|k| k.at);
        let pair = if birth > 0 {
            (at(birth - 1), at(birth))
        } else {
            (at(birth), at(birth + 1))
        };
        match pair {
            (Some(a), Some(b)) if matches!(self.aim, 2 | 3) => [b[0] - a[0], b[1] - a[1]],
            _ => [0.0; 2],
        }
    }
    fn particles(
        &self,
        file: &File,
        birth: i32,
        age: i32,
        frames: i32,
        parent: [f32; 2],
    ) -> Vec<Bit> {
        let [fade_in, fade_out] = self.fade;
        let alpha = if fade_in > 0 && age < fade_in {
            age as f32 / fade_in as f32
        } else if fade_out > 0 && age > self.life - fade_out {
            (self.life - age) as f32 / fade_out as f32
        } else {
            1.0
        };
        if alpha <= 0.0 {
            return Vec::new();
        }
        let mut dice = Dice(Mt19937_1998::new(self.seed.wrapping_mul(birth + 1) as u32));
        let pixels = file.view_width as f32 / file.meter;
        let (t, time) = (age as f32 / self.life as f32, age as f32 / file.fps as f32);
        let fall = self.fall(time);
        let mut bits = Vec::new();
        for _ in 0..self.born(birth, frames).clamp(0, MOST as i32) {
            let [all, x, y] = self.scales.map(|s| dice.between(s, self.same_scale, t));
            let place = self.birthplace(&mut dice);
            let mut turn = self.turns.map(|s| dice.between(s, self.same_turn, t));
            let ahead = self.ahead(&mut dice, parent);
            let factor = 1.0 - dice.signed() * self.jitter * 0.01;
            let flown = self.flown(age, time, factor);
            if self.points_ahead && ahead != [0.0; 2] {
                turn[2] += ahead[1].atan2(ahead[0]).to_degrees() + 90.0;
            }
            let at = [
                place[0] + ahead[0] * flown,
                place[1] + ahead[1] * flown + fall,
            ]
            .map(|v| v * pixels);
            bits.push(Bit {
                at,
                scale: [x * all, y * all],
                turn,
                alpha,
            });
        }
        bits
    }
    fn fall(&self, t: f32) -> f32 {
        const G: f32 = 9.8;
        if !self.falls {
            0.0
        } else if self.weight != 0.0 && self.air != 0.0 {
            let k = self.air / self.weight;
            (t - (1.0 - (-k * t).exp()) / k) * self.weight * G / self.air
        } else {
            0.5 * G * t * t
        }
    }
    fn birthplace(&self, dice: &mut Dice) -> [f32; 2] {
        let [far, near] = self.reach;
        let way = match self.shape {
            3 => return [dice.signed() * far, dice.signed() * near],
            1 => {
                let [x, y, _] = dice.direction();
                [x, y]
            }
            2 => {
                let [x, y, _] = unit([dice.signed(), dice.signed(), 0.0]);
                [x, y]
            }
            _ => [0.0; 2],
        };
        let distance = dice.next() * (far - near) + near;
        way.map(|v| v * distance)
    }
    fn ahead(&self, dice: &mut Dice, parent: [f32; 2]) -> [f32; 2] {
        let way = match self.aim {
            0 => dice.direction(),
            2 => [parent[0], parent[1], 0.0],
            3 => [-parent[0], -parent[1], 0.0],
            4 => {
                // Any way at right angles to the direction.
                let d = self.direction;
                let axis = if dot(d, d) < 1e-12 {
                    [0.0, 0.0, 1.0]
                } else {
                    d
                };
                let f = (axis[0].abs() + 0.5).fract();
                let v = [-axis[1], axis[0] - f * axis[2], f * axis[1]];
                let (sin, cos) = (dice.next() * std::f32::consts::TAU).sin_cos();
                let k = unit(axis);
                let cross = [
                    k[1] * v[2] - k[2] * v[1],
                    k[2] * v[0] - k[0] * v[2],
                    k[0] * v[1] - k[1] * v[0],
                ];
                let along = dot(k, v) * (1.0 - cos);
                [0, 1, 2].map(|i| v[i] * cos + cross[i] * sin + k[i] * along)
            }
            _ => self.direction,
        };
        let mut way = unit(way);
        let angle = dice.next() * self.cone.to_radians() * 0.5;
        if angle > 0.0 {
            for _ in 0..1000 {
                let other = dice.direction();
                if dot(way, other) > angle.cos() {
                    way = other;
                    break;
                }
            }
        }
        let [x, y, _] = unit(way);
        [x, y]
    }
    fn flown(&self, age: i32, mut time: f32, factor: f32) -> f32 {
        let [acceleration, speed, way, curve] =
            [self.acceleration, self.speed, self.way, self.curve].map(|v| v * factor);
        if acceleration < 0.0 && speed != 0.0 {
            // It comes to a stop and does not go back.
            time = time.min((speed / acceleration).abs());
        }
        let t = age as f32 / self.life as f32;
        let part = if curve > 1.0 {
            t.powf(curve)
        } else if curve < -1.0 {
            1.0 - (1.0 - t).powf(-curve)
        } else {
            t
        };
        0.5 * acceleration * time * time + speed * time + if way != 0.0 { part * way } else { 0.0 }
    }
}

impl Parts {
    /// Opens a flat file, with all its pictures.
    pub(super) fn flat_called(
        &mut self,
        desk: &mut Desk<'_>,
        name: &[u8],
    ) -> Outcome<Option<Flat>> {
        let Some(number) = find(desk, Class::Flat, name)? else {
            return Ok(None);
        };
        if let Some(open) = self
            .shelf
            .flats
            .get(&number)
            .and_then(std::sync::Weak::upgrade)
        {
            return Ok(Some(Flat::new(name.to_vec(), open)));
        }
        let read = self.shelf.once(desk, Want::Flat(number), |_, desk| {
            let Some(bytes) = desk.numbered(Class::Flat, number)? else {
                return Ok(None);
            };
            let whole = bytes.clone();
            let file = desk.work(move |_| Ok(File::read(&bytes).map(Arc::new)))?;
            Ok(file.as_ref().clone().map(|file| (whole, file)))
        })?;
        let Some((bytes, file)) = read.as_ref() else {
            log::warn!("System4 parts: flat file {number} cannot be read");
            return Ok(None);
        };
        let mut pictures = vec![None; file.libraries.len()];
        for (i, library) in file.libraries.iter().enumerate() {
            if let Library::Picture(place) = library {
                let got = self
                    .shelf
                    .once(desk, Want::FlatCg(number, i), |shelf, desk| {
                        Ok(desk
                            .decoded(&bytes[place.clone()])?
                            .map(|image| shelf.show(desk, image))
                            .transpose()?)
                    })?;
                pictures[i] = got.as_ref().clone();
            }
        }
        let open = Arc::new(Open {
            file: file.clone(),
            pictures,
        });
        self.shelf.flats.insert(number, Arc::downgrade(&open));
        Ok(Some(Flat::new(name.to_vec(), open)))
    }
    /// Has a flat show another picture wherever it shows this one.
    pub(super) fn change_flat(
        &mut self,
        desk: &mut Desk<'_>,
        flat: &mut Flat,
        old: &[u8],
        new: &[u8],
    ) -> Outcome<bool> {
        let Some(file) = flat.open.as_ref().map(|o| o.file.clone()) else {
            return Ok(false);
        };
        let same =
            |i: &usize| file.names[*i] == old && matches!(file.libraries[*i], Library::Picture(_));
        let places = (0..file.names.len()).filter(same).collect::<Vec<_>>();
        if places.is_empty() {
            return Ok(false);
        }
        let Some(picture) = self
            .cg_called(desk, new.to_vec())?
            .and_then(|cg| cg.picture)
        else {
            return Ok(false);
        };
        flat.changed.extend(
            places
                .into_iter()
                .map(|i| (i, (new.to_vec(), picture.clone()))),
        );
        Ok(true)
    }
    pub(super) fn flats(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        if name == "ExistsFlatFile" {
            return truth(find(desk, Class::Flat, &desk.text(0)?)?.is_some());
        }
        let what = match name {
            "ChangeFlatCG" => "Change",
            _ => match name.strip_prefix("SetPartsFlat") {
                Some("") => "Set",
                Some("AndStop") => "SetAndStop",
                _ => match name.split_once("PartsFlat") {
                    Some(("Is", "End")) => "IsEnd",
                    Some(("Get", "CurrentFrameNumber")) => "Frame",
                    Some(("Get", "EndFrame")) => "End",
                    Some(("Back", "BeginFrame")) => "Back",
                    Some(("Step", "FinalFrame")) => "Final",
                    Some((what @ ("Stop" | "Start" | "GoFrame"), "")) => what,
                    _ => return Ok(None),
                },
            },
        };
        let Some(look) = look(desk, desk.count().saturating_sub(1))? else {
            return truth(false);
        };
        let number = desk.int(0)?;
        match what {
            "Set" | "SetAndStop" => {
                let file = desk.text(1)?;
                let found = self.flat_called(desk, &file)?;
                let part = self.scene.part(number);
                let open = found.is_some();
                let mut flat = found.unwrap_or_default();
                (flat.fresh, flat.stopped) = (what == "Set", what == "SetAndStop");
                let size = flat.size();
                *part.flat(look) = flat;
                if size.iter().all(|n| *n > 0) {
                    part.resize(look, size);
                }
                return truth(open);
            }
            "Change" => {
                let mut flat = self.scene.part(number).flat(look).clone();
                let (old, new) = (desk.text(1)?, desk.text(2)?);
                let done = self.change_flat(desk, &mut flat, &old, &new)?;
                *self.scene.part(number).flat(look) = flat;
                return truth(done);
            }
            _ => {}
        }
        let flat = self.scene.part(number).flat(look);
        match what {
            "IsEnd" => return truth(!flat.is_open() || flat.state.frame == flat.end()),
            "Frame" => return int(flat.frame()),
            "End" => return int(flat.end()),
            _ if !flat.is_open() => return truth(false),
            "Back" => flat.begin(),
            "Final" => flat.put_on(flat.end()),
            "Stop" => flat.stopped = true,
            "Start" => flat.stopped = false,
            _ => flat.go(desk.int(1)?),
        }
        truth(true)
    }
}
