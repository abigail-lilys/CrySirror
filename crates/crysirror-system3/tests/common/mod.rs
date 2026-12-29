//! A small assembler for scenario pages, volumes, and a host of plain memory.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use crysirror_system3::title::Title;
use crysirror_system3::{Engine, Files, Options};
use crysirror_system35::io::*;
use crysirror_system35::{Running, Stop};

/// Builds one page. Addresses are known by names.
#[derive(Clone, Default)]
pub struct Page {
    code: Vec<u8>,
    labels: HashMap<&'static str, usize>,
    holes: Vec<(usize, &'static str)>,
}

pub fn value(n: u16) -> Vec<u8> {
    let mut v = if n <= 0x33 {
        vec![0x40 | n as u8]
    } else {
        assert!(n < 0x4000, "write larger numbers as a sum");
        n.to_be_bytes().to_vec()
    };
    v.push(0x7f);
    v
}

impl Page {
    pub fn new() -> Self {
        Self {
            code: vec![2, 0],
            ..Self::default()
        }
    }
    pub fn raw(mut self, b: &[u8]) -> Self {
        self.code.extend_from_slice(b);
        self
    }
    /// A command whose operands are expressions.
    pub fn op(mut self, letter: u8, numbers: &[u16]) -> Self {
        self.code.push(letter);
        numbers.iter().for_each(|&n| self.code.extend(value(n)));
        self
    }
    pub fn n(mut self, numbers: &[u16]) -> Self {
        numbers.iter().for_each(|&n| self.code.extend(value(n)));
        self
    }
    /// The name of a variable.
    fn var(self, var: u8) -> Self {
        match var {
            0..0x40 => self.raw(&[0x80 | var]),
            _ => self.raw(&[0xc0, var]),
        }
    }
    /// The value of a variable.
    pub fn v(self, var: u8) -> Self {
        self.var(var).raw(&[0x7f])
    }
    pub fn set(self, var: u8, n: u16) -> Self {
        self.raw(b"!").var(var).n(&[n])
    }
    pub fn copy(self, var: u8, from: u8) -> Self {
        self.raw(b"!").var(var).v(from)
    }
    pub fn label(mut self, name: &'static str) -> Self {
        self.labels.insert(name, self.code.len());
        self
    }
    pub fn to(mut self, name: &'static str) -> Self {
        self.holes.push((self.code.len(), name));
        self.raw(&[0, 0])
    }
    /// Where an unanswered menu goes.
    pub fn default_to(mut self, name: &'static str) -> Self {
        self.holes.push((0, name));
        self
    }
    /// Wait for ever.
    pub fn stop(self) -> Self {
        self.label("stop").raw(b"@").to("stop")
    }
    pub fn done(mut self) -> Vec<u8> {
        for (at, name) in &self.holes {
            let to = self.labels[name] as u16;
            self.code[*at..at + 2].copy_from_slice(&to.to_le_bytes());
        }
        self.code
    }
}

/// Volume A with its pages, or a later volume without a link table.
pub fn volume(links: &[(u8, u8)], pages: &[&[u8]]) -> Vec<u8> {
    let sectors = |d: &[u8]| d.len().div_ceil(256).max(1);
    // One sector of places, one of links, then the pages.
    let mut out = vec![0; 512];
    out[..4].copy_from_slice(&[2, 0, 3, 0]);
    let mut at = 3u16;
    for (i, p) in pages.iter().enumerate() {
        out[2 + i * 2 + 2..][..2].copy_from_slice(&at.to_le_bytes());
        at += sectors(p) as u16;
    }
    out[4 + pages.len() * 2..][..2].copy_from_slice(&at.to_le_bytes());
    for (i, &(volume, entry)) in links.iter().enumerate() {
        out[256 + i * 2] = volume;
        out[257 + i * 2] = entry + 1;
    }
    for p in pages {
        out.extend_from_slice(p);
        out.resize(out.len().next_multiple_of(256).max(512), 0);
    }
    out
}
/// Volume A that holds all pages itself.
pub fn dat(pages: &[&[u8]]) -> Vec<u8> {
    let links: Vec<_> = (1..=pages.len() as u8).map(|n| (1, n)).collect();
    volume(&links, pages)
}

/// A VSP of whole columns in one colour, 0 to 15.
pub fn vsp(x: u16, y: u16, w: u16, h: u16, color: u8, palette: [[u8; 3]; 16]) -> Vec<u8> {
    let mut d: Vec<u8> = [x, y, x + w, y + h]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    d.extend([0, 0]);
    palette.iter().for_each(|c| d.extend([c[2], c[0], c[1]]));
    for _ in 0..w {
        for plane in 0..4 {
            let bits = if color >> plane & 1 != 0 { 0xff } else { 0 };
            let mut left = h;
            while left > 0 {
                let n = left.min(256);
                d.extend([1, (n - 1) as u8, bits]);
                left -= n;
            }
        }
    }
    d
}

#[derive(Default)]
pub struct Game {
    pub pages: HashMap<(String, usize), Arc<[u8]>>,
    pub loose: HashMap<String, Arc<[u8]>>,
}

impl Files for Game {
    fn page(&self, name: &str, no: usize) -> Option<Arc<[u8]>> {
        self.pages.get(&(name.to_owned(), no)).cloned()
    }
    fn loose(&self, name: &str) -> Option<Arc<[u8]>> {
        self.loose.get(name).cloned()
    }
}

#[derive(Default)]
pub struct Saves(pub RefCell<BTreeMap<String, Vec<u8>>>);

impl SaveStore for Saves {
    fn load(&self, name: &str) -> Option<Vec<u8>> {
        self.0.borrow().get(name).cloned()
    }
    fn save(&self, name: &str, data: &[u8]) -> bool {
        self.0.borrow_mut().insert(name.into(), data.to_vec());
        true
    }
    fn remove(&self, name: &str) -> bool {
        self.0.borrow_mut().remove(name).is_some()
    }
    fn modified(&self, name: &str) -> Option<Civil> {
        self.0.borrow().contains_key(name).then_some(Civil {
            year: 1995,
            month: 12,
            day: 15,
            ..Civil::default()
        })
    }
}

/// Two bytes stand for one character.
struct TestCodecs;

impl Codecs for TestCodecs {
    fn picture(&self, _: &[u8]) -> Result<Picture, String> {
        Err("not used".into())
    }
    fn decode_text(&self, _: Encoding, b: &[u8]) -> String {
        match b {
            [high @ 0x80..=0xff, low] => {
                let c = u32::from(*high) << 8 | u32::from(*low);
                char::from_u32(c).unwrap_or('?').to_string()
            }
            _ => b.iter().map(|&c| c as char).collect(),
        }
    }
    fn encode_text(&self, _: Encoding, s: &str) -> Vec<u8> {
        s.bytes().collect()
    }
    fn inflate(&self, _: &[u8], _: usize) -> Option<Vec<u8>> {
        None
    }
    fn deflate(&self, d: &[u8]) -> Vec<u8> {
        d.to_vec()
    }
}

pub struct Rig {
    pub io: SharedIo,
    pub saves: Rc<Saves>,
    running: Running,
    pub ended: Option<Stop>,
    pub frame: Frame,
    pub sounds: Vec<SoundCommand>,
    /// Characters whose shapes were asked for, in order.
    pub letters: String,
}

pub struct Setup {
    pub game: Game,
    pub saves: Rc<Saves>,
    pub options: Options,
}

impl Setup {
    /// A title and its scenario pages, from page zero.
    pub fn new(title: &str, pages: Vec<Page>) -> Self {
        let title = Title::by_id(title).expect("a listed title");
        let mut s = Self {
            game: Game::default(),
            saves: Rc::default(),
            options: Options::new(title),
        };
        for (i, p) in pages.into_iter().enumerate() {
            s = s.with(title.scenario(), i + 1, p.done());
        }
        s
    }
    pub fn with(mut self, file: &str, page: usize, data: Vec<u8>) -> Self {
        self.game.pages.insert((file.into(), page), data.into());
        self
    }
    pub fn file(mut self, name: &str, data: &[u8]) -> Self {
        self.game.loose.insert(name.into(), data.into());
        self
    }
    pub fn start(self) -> Rig {
        let io = SharedIo::default();
        let engine = Engine::new(
            io.clone(),
            Rc::new(self.game),
            self.saves.clone(),
            Rc::new(TestCodecs),
            self.options,
        );
        Rig {
            io,
            saves: self.saves,
            running: engine.start(),
            ended: None,
            frame: Frame::default(),
            sounds: Vec::new(),
            letters: String::new(),
        }
    }
}

impl Rig {
    /// Run host steps of 16 ms.
    pub fn steps(&mut self, n: usize) {
        for _ in 0..n {
            if self.ended.is_some() {
                return;
            }
            self.ended = self.running.step();
            while self.ended.is_none() && !self.io.borrow().glyph_wants.is_empty() {
                let wants = std::mem::take(&mut self.io.borrow_mut().glyph_wants);
                for key in wants {
                    self.letters.push(key.1);
                    // Every shape is a filled box on the base line.
                    let size = u32::from(key.0.size);
                    let w = if (key.1 as u32) < 0x80 {
                        size / 2
                    } else {
                        size
                    };
                    let g = GlyphBitmap {
                        left: 0,
                        top: size as i32 * 3 / 4,
                        width: w,
                        height: size * 3 / 4,
                        coverage: vec![255; (w * (size * 3 / 4)) as usize],
                    };
                    self.io.borrow_mut().glyphs.insert(key, Some(Rc::new(g)));
                }
                self.ended = self.running.step();
            }
            let mut io = self.io.borrow_mut();
            io.now_ms += 16;
            if let Some(f) = io.frame.take() {
                self.frame = f;
            }
            self.sounds.extend(io.sound.drain(..));
        }
    }
    pub fn key(&mut self, code: usize, down: bool) {
        self.io.borrow_mut().keys.0[code] = down;
    }
    pub fn press(&mut self, code: usize) {
        self.key(code, true);
        self.steps(4);
        self.key(code, false);
        self.steps(12);
    }
    pub fn point(&mut self, x: i32, y: i32) {
        self.io.borrow_mut().pointer = (x, y);
    }
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * self.frame.width + x) * 4) as usize;
        [0, 1, 2].map(|k| self.frame.rgba[i + k])
    }
    /// The first variables, from the save the script made with `Q 1`.
    pub fn vars(&self) -> Vec<u16> {
        if let Some(Stop::Fault(e)) = &self.ended {
            panic!("the script failed: {e}");
        }
        let all = self.saves.0.borrow();
        let d = all.get("ASLEEP_A.DAT").unwrap_or_else(|| {
            let io = self.io.borrow();
            panic!(
                "no save yet, the script is at {:?}, log {:?}",
                io.place, io.log
            )
        });
        d[128..128 + 1024]
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect()
    }
    pub fn has_saved(&self) -> bool {
        self.saves.0.borrow().contains_key("ASLEEP_A.DAT")
    }
    pub fn log(&self) -> String {
        self.io.borrow().log.join("\n")
    }
}
