//! A tiny scenario assembler and a host made of plain memory.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use crysirror_system35::io::*;
use crysirror_system35::{Engine, Options, Running, Stop};

/// Builds one scenario page.
#[derive(Clone)]
pub struct Page(pub Vec<u8>);

pub fn number(n: u16) -> Vec<u8> {
    if n <= 0x33 {
        vec![0x40 | n as u8]
    } else {
        assert!(n < 0x4000, "write larger numbers as a sum");
        n.to_be_bytes().to_vec()
    }
}
pub fn variable(v: u8) -> Vec<u8> {
    assert!(v < 0x40);
    vec![0x80 | v]
}

impl Page {
    pub fn new(tag: &[u8; 4]) -> Self {
        let mut p = tag.to_vec();
        p.extend(32u32.to_le_bytes());
        p.resize(32, 0);
        Self(p)
    }
    pub fn raw(mut self, b: &[u8]) -> Self {
        self.0.extend_from_slice(b);
        self
    }
    /// Numeric arguments.
    pub fn n(mut self, values: &[u16]) -> Self {
        for &v in values {
            self.0.extend(number(v));
            self.0.push(0x7f);
        }
        self
    }
    /// Variable arguments.
    pub fn v(mut self, vars: &[u8]) -> Self {
        for &v in vars {
            self.0.extend(variable(v));
            self.0.push(0x7f);
        }
        self
    }
    /// Call of a module function. Its arguments follow.
    pub fn call(self, symbols: Symbols, module: &str, function: &str) -> Self {
        let m = symbols
            .iter()
            .position(|m| m.0 == module)
            .expect("a listed module");
        let f = symbols[m]
            .1
            .iter()
            .position(|f| f.0 == function)
            .unwrap_or_else(|| panic!("{function} is not listed"));
        self.raw(&[0x2f, 0x60])
            .raw(&(m as u32).to_le_bytes())
            .raw(&(f as u32).to_le_bytes())
    }
    pub fn set(mut self, v: u8, value: u16) -> Self {
        self.0.push(b'!');
        self.0.extend(variable(v));
        self.n(&[value])
    }
    /// Remember a place for an address that is known later.
    pub fn hole(mut self, at: &mut usize) -> Self {
        *at = self.0.len();
        self.0.extend([0; 4]);
        self
    }
    pub fn fill(mut self, at: usize) -> Self {
        let here = self.0.len() as u32;
        self.0[at..at + 4].copy_from_slice(&here.to_le_bytes());
        self
    }
    /// Keep variables 0 to 20 in a file, then wait for ever.
    pub fn dump(self) -> Self {
        self.raw(b"QE\0vars:").v(&[0]).n(&[21]).raw(b"ZZ\0").n(&[1])
    }
}

#[derive(Default)]
pub struct Files {
    pub entries: HashMap<(Kind, usize), Arc<[u8]>>,
    pub loose: HashMap<String, Arc<[u8]>>,
    pub demos: HashMap<String, Rc<Demo>>,
}

pub struct Demo(pub Vec<Vec<u8>>);
impl DemoFrames for Demo {
    fn slot_count(&self) -> usize {
        self.0.len()
    }
    fn frame(&self, no: usize) -> Option<Vec<u8>> {
        self.0.get(no).filter(|f| !f.is_empty()).cloned()
    }
}

impl GameFiles for Files {
    fn read(&self, kind: Kind, no: usize) -> Option<Arc<[u8]>> {
        self.entries.get(&(kind, no)).cloned()
    }
    fn linked(&self, kind: Kind, no: usize) -> bool {
        self.entries.contains_key(&(kind, no))
    }
    fn exists(&self, kind: Kind, no: usize) -> bool {
        self.linked(kind, no)
    }
    fn count(&self, kind: Kind) -> usize {
        self.entries
            .keys()
            .filter(|k| k.0 == kind)
            .map(|k| k.1 + 1)
            .max()
            .unwrap_or(0)
    }
    fn loose(&self, name: &str) -> Option<Arc<[u8]>> {
        self.loose.get(name).cloned()
    }
    fn demo_frames(&self, name: &str) -> Result<Rc<dyn DemoFrames>, String> {
        Ok(self.demos.get(name).ok_or("missing demo")?.clone())
    }
    fn names(&self) -> Vec<String> {
        self.loose
            .keys()
            .chain(self.demos.keys())
            .cloned()
            .collect()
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
            year: 1997,
            month: 12,
            day: 19,
            ..Default::default()
        })
    }
}

/// Test pictures: "TP", x, y, w, h as bytes, 768 palette bytes, indices. An
/// upper case "TA" adds an alpha plane.
struct TestCodecs;

impl Codecs for TestCodecs {
    fn picture(&self, d: &[u8]) -> Result<Picture, String> {
        if d.len() < 6 || d[0] != b'T' {
            return Err("not a test picture".into());
        }
        let [x, y, w, h] = [d[2], d[3], d[4], d[5]].map(i32::from);
        let mut palette = Box::new([[0; 3]; 256]);
        for (p, c) in palette.iter_mut().zip(d[6..774].chunks_exact(3)) {
            *p = [c[0], c[1], c[2]];
        }
        let n = (w * h) as usize;
        Ok(Picture {
            kind: PictureKind::Pms8,
            x,
            y,
            width: w,
            height: h,
            pixels: Pixels::Indexed(d[774..774 + n].to_vec()),
            palette: Some(palette),
            bank: 0xffff,
            alpha: (d[1] == b'A').then(|| d[774 + n..774 + 2 * n].to_vec()),
        })
    }
    fn decode_text(&self, _: Encoding, b: &[u8]) -> String {
        let mut out = String::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] < 0x80 {
                out.push(b[i] as char);
                i += 1;
            } else {
                // Two bytes stand for one full-width character.
                let v = u32::from(b[i]) << 8 | u32::from(b.get(i + 1).copied().unwrap_or(0));
                out.push(match v {
                    0x8140 => '\u{3000}',
                    0x824f..=0x8258 => char::from_u32(v - 0x824f + 0xff10).unwrap_or('?'),
                    _ => char::from_u32(v).unwrap_or('?'),
                });
                i += 2;
            }
        }
        out
    }
    fn encode_text(&self, _: Encoding, s: &str) -> Vec<u8> {
        s.chars()
            .flat_map(|c| match c as u32 {
                v @ 0..=0x7f => vec![v as u8],
                0x3000 => vec![0x81, 0x40],
                0xff10..=0xff19 => vec![0x82, (0x4f + (c as u32 - 0xff10)) as u8],
                v => (v as u16).to_be_bytes().to_vec(),
            })
            .collect()
    }
    fn inflate(&self, d: &[u8], _: usize) -> Option<Vec<u8>> {
        d.strip_prefix(b"Z").map(<[u8]>::to_vec)
    }
    fn deflate(&self, d: &[u8]) -> Vec<u8> {
        [b"Z", d].concat()
    }
}

pub fn picture(
    x: u8,
    y: u8,
    w: u8,
    h: u8,
    colors: &[(u8, [u8; 3])],
    pixels: &[u8],
    alpha: Option<&[u8]>,
) -> Vec<u8> {
    let mut d = vec![b'T', if alpha.is_some() { b'A' } else { b'P' }, x, y, w, h];
    let mut palette = [0u8; 768];
    for &(i, c) in colors {
        palette[usize::from(i) * 3..][..3].copy_from_slice(&c);
    }
    d.extend(palette);
    d.extend_from_slice(pixels);
    d.extend_from_slice(alpha.unwrap_or(&[]));
    d
}

/// Modules with their functions and argument types, as a symbol file lists them.
pub type Symbols<'a> = &'a [(&'a str, &'a [(&'a str, &'a [u32])])];

pub fn symbol_file(modules: Symbols) -> Vec<u8> {
    let word = |d: &mut Vec<u8>, n: usize| d.extend((n as u32).to_le_bytes());
    let mut d = b"HEL0\0\0\0\0".to_vec();
    word(&mut d, modules.len());
    for (name, functions) in modules {
        d.extend(name.bytes().chain([0]));
        word(&mut d, functions.len());
        for (name, args) in *functions {
            d.extend(name.bytes().chain([0]));
            word(&mut d, args.len());
            args.iter().for_each(|&a| word(&mut d, a as usize));
        }
    }
    let mut out = b"AIN\0".to_vec();
    out.extend([0u8; 4].into_iter().chain(d).map(|b| b.rotate_right(2)));
    out
}

pub struct Rig {
    pub io: SharedIo,
    pub saves: Rc<Saves>,
    running: Running,
    pub ended: Option<Stop>,
    pub frame: Frame,
    pub sounds: Vec<SoundCommand>,
}

#[derive(Default)]
pub struct Setup {
    pub files: Files,
    pub saves: Rc<Saves>,
    pub ain: Option<Vec<u8>>,
    pub options: Options,
}

impl Setup {
    pub fn pages(pages: Vec<Page>) -> Self {
        let mut s = Self::default();
        for (i, p) in pages.into_iter().enumerate() {
            s.files.entries.insert((Kind::Scenario, i), p.0.into());
        }
        s
    }
    pub fn with(mut self, kind: Kind, no: usize, data: Vec<u8>) -> Self {
        self.files.entries.insert((kind, no), data.into());
        self
    }
    pub fn symbols(mut self, symbols: Symbols) -> Self {
        self.ain = Some(symbol_file(symbols));
        self
    }
    pub fn start(self) -> Rig {
        let io = SharedIo::default();
        io.borrow_mut().desktop = (1920, 1080);
        let engine = Engine::new(
            io.clone(),
            Rc::new(self.files),
            self.saves.clone(),
            Rc::new(TestCodecs),
            self.ain.as_deref(),
            self.options,
        )
        .expect("engine starts");
        Rig {
            io,
            saves: self.saves,
            running: engine.start(),
            ended: None,
            frame: Frame::default(),
            sounds: Vec::new(),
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
            let mut io = self.io.borrow_mut();
            io.now_ms += 16;
            for key in std::mem::take(&mut io.glyph_wants) {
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
                io.glyphs.insert(key, Some(Rc::new(g)));
            }
            if let Some(f) = io.frame.take() {
                self.frame = f;
            }
            self.sounds.extend(io.sound.drain(..));
        }
    }
    pub fn press(&mut self, code: usize) {
        self.key(code, true);
        self.steps(8);
        self.key(code, false);
        self.steps(8);
    }
    pub fn key(&mut self, code: usize, down: bool) {
        let mut io = self.io.borrow_mut();
        io.keys.0[code] = down;
        io.input_changed = true;
    }
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * self.frame.width + x) * 4) as usize;
        [
            self.frame.rgba[i],
            self.frame.rgba[i + 1],
            self.frame.rgba[i + 2],
        ]
    }
    /// Variables the script kept with `dump`.
    pub fn vars(&self) -> Vec<u16> {
        if let Some(Stop::Fault(e)) = &self.ended {
            panic!("the script failed: {e}");
        }
        let d = self
            .saves
            .0
            .borrow()
            .get("vars")
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "the script kept nothing, it is at {:?}, log {:?}",
                    self.io.borrow().place,
                    self.io.borrow().log
                )
            });
        d.chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect()
    }
}
