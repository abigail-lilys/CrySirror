//! A small assembler for scripts, archives, and a host of plain memory.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use crysirror_ai5win::files::{Files, Folder, Packing};
use crysirror_ai5win::formats::archive::Source;
use crysirror_ai5win::games::profile;
use crysirror_ai5win::ini::Ini;
use crysirror_ai5win::profile::{Code, Game, Profile};
use crysirror_ai5win::{Engine, Options};
use crysirror_system35::io::*;
use crysirror_system35::{Running, Stop};

/// Statements by their meaning. The numbers differ between the titles.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Wide,
    FlagAt,
    Word,
    Unless,
    Jump,
    System,
    Go,
    Call,
    Choice,
    Procedure,
    Util,
    Define,
    Choose,
    Long,
}

/// Builds one script. Addresses are known by names.
#[derive(Clone)]
pub struct Page {
    pub code: Vec<u8>,
    labels: HashMap<&'static str, usize>,
    holes: Vec<(usize, &'static str)>,
    kind: Code,
}

/// A value: a number, a string, a word, a long, or a flag.
#[derive(Clone, Copy)]
pub enum V {
    N(u32),
    S(&'static str),
    W(u8),
    L(u8),
    F(u16),
}
use V::*;

impl V {
    fn put(self, code: Code, out: &mut Vec<u8>) {
        match self {
            N(n @ 0..=0x7f) => out.push(n as u8),
            N(n @ 0..=0xffff) => {
                out.push(0xf1);
                out.extend((n as u16).to_le_bytes());
            }
            N(n) => {
                out.push(0xf2);
                out.extend(n.to_le_bytes());
            }
            W(i) => out.extend([0x80, i]),
            L(i) => {
                let short = !matches!(code, Code::Classic | Code::Subroutines | Code::Remake);
                out.extend([if short { 0xf6 } else { 0xf8 }, i]);
            }
            F(i) => {
                out.push(0xf3);
                out.extend(i.to_le_bytes());
            }
            S(_) => panic!("a string is no number"),
        }
    }
}

impl Page {
    pub fn new(p: &Profile) -> Self {
        Self {
            code: Vec::new(),
            labels: HashMap::new(),
            holes: Vec::new(),
            kind: p.code,
        }
    }
    fn byte(&self, op: Op) -> u8 {
        let first = match op {
            Op::Wide => return 1,
            Op::FlagAt => return 3,
            Op::Word => return 4,
            op => op as u8 - Op::Unless as u8,
        };
        let from = match self.kind {
            Code::Classic | Code::Subroutines | Code::Remake => 0x0b,
            _ => 9,
        };
        // Lines have their number between utilities and definitions.
        from + first + u8::from(op as u8 >= Op::Define as u8)
    }
    pub fn raw(mut self, b: &[u8]) -> Self {
        self.code.extend_from_slice(b);
        self
    }
    pub fn op(mut self, op: Op) -> Self {
        let b = self.byte(op);
        self.code.push(b);
        self
    }
    pub fn v(mut self, v: V) -> Self {
        v.put(self.kind, &mut self.code);
        self.code.push(0xff);
        self
    }
    /// Two values and an operator.
    pub fn two(mut self, a: V, b: V, op: u8) -> Self {
        a.put(self.kind, &mut self.code);
        b.put(self.kind, &mut self.code);
        self.code.extend([op, 0xff]);
        self
    }
    pub fn params(mut self, list: &[V]) -> Self {
        for v in list {
            match v {
                S(s) => {
                    self.code.push(1);
                    self.code.extend(s.as_bytes());
                    self.code.push(0);
                }
                v => {
                    self.code.push(2);
                    self = self.v(*v);
                }
            }
        }
        self.raw(&[0])
    }
    pub fn sys(self, no: u32, list: &[V]) -> Self {
        self.op(Op::System).v(N(no)).params(list)
    }
    pub fn util(self, list: &[V]) -> Self {
        self.op(Op::Util).params(list)
    }
    pub fn word(self, i: u8, v: V) -> Self {
        self.op(Op::Word).raw(&[i]).v(v).raw(&[0])
    }
    pub fn long(self, i: u8, v: V) -> Self {
        self.op(Op::Long).raw(&[i]).v(v).raw(&[0])
    }
    pub fn flag(self, i: u16, v: V) -> Self {
        self.op(Op::FlagAt).raw(&i.to_le_bytes()).v(v).raw(&[0])
    }
    /// A system word.
    pub fn set(self, i: usize, v: u32) -> Self {
        self.raw(&[7]).v(N(i as u32)).raw(&[0]).v(N(v)).raw(&[0])
    }
    /// A system long.
    pub fn set_long(self, i: usize, v: u32) -> Self {
        self.raw(&[8]).v(N(i as u32)).raw(&[0]).v(N(v)).raw(&[0])
    }
    pub fn label(mut self, name: &'static str) -> Self {
        self.labels.insert(name, self.code.len());
        self
    }
    pub fn to(mut self, name: &'static str) -> Self {
        self.holes.push((self.code.len(), name));
        self.raw(&[0; 4])
    }
    pub fn jump(self, name: &'static str) -> Self {
        self.op(Op::Jump).to(name)
    }
    /// Text of full width letters, as a statement.
    pub fn text(self, t: &str) -> Self {
        self.op(Op::Wide).raw(t.as_bytes()).raw(&[0])
    }
    /// A procedure with its code.
    pub fn define(self, no: u32, end: &'static str, body: impl FnOnce(Self) -> Self) -> Self {
        let p = self.op(Op::Define).v(N(no)).to(end);
        body(p).raw(&[0]).label(end)
    }
    pub fn call(self, no: u32) -> Self {
        self.op(Op::Procedure).params(&[N(no)])
    }
    /// Go round for ever.
    pub fn stop(self) -> Self {
        self.label("stop").jump("stop")
    }
    pub fn done(mut self) -> Vec<u8> {
        for (at, name) in &self.holes {
            let to = self.labels[name] as u32;
            self.code[*at..at + 4].copy_from_slice(&to.to_le_bytes());
        }
        self.code
    }
}

/// An archive with constant keys and names of 12 letters.
pub fn arc(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = (files.len() as u32).to_le_bytes().to_vec();
    let mut at = 4 + files.len() * 20;
    for (name, d) in files {
        let mut n = [0; 12];
        n[..name.len()].copy_from_slice(name.as_bytes());
        out.extend(n.map(|b| b ^ 0x55));
        out.extend((d.len() as u32 ^ 0xaa55_aa55).to_le_bytes());
        out.extend((at as u32 ^ 0x55aa_55aa).to_le_bytes());
        at += d.len();
    }
    files.iter().for_each(|(_, d)| out.extend_from_slice(d));
    out
}
/// The dictionary code with literals only.
pub fn pack(d: &[u8]) -> Vec<u8> {
    d.chunks(8).flat_map(|c| [&[0xff], c].concat()).collect()
}

struct Data(Vec<u8>);
impl Source for Data {
    #[cfg(feature = "runtime")]
    fn asset(&self) -> Option<Arc<dyn crysirror_core::service::AssetReader>> {
        Some(Arc::new(crysirror_core::service::MemoryAssetReader(
            self.0.as_slice().into(),
        )))
    }
    fn len(&self) -> u64 {
        self.0.len() as u64
    }
    fn read_at(&self, at: u64, out: &mut [u8]) -> bool {
        self.0.as_slice().read_at(at, out)
    }
}
#[derive(Default)]
pub struct Disk(BTreeMap<String, Rc<Data>>);
impl Disk {
    pub fn with(mut self, name: &str, data: Vec<u8>) -> Self {
        self.0
            .insert(name.to_ascii_uppercase(), Rc::new(Data(data)));
        self
    }
}
impl Folder for Disk {
    fn open(&self, name: &str) -> Option<Rc<dyn Source>> {
        Some(self.0.get(&name.to_ascii_uppercase())?.clone())
    }
    fn names(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
    fn decode(&self, text: &[u8]) -> String {
        String::from_utf8_lossy(text).into_owned()
    }
}

pub type Saves = Rc<RefCell<BTreeMap<String, Vec<u8>>>>;
struct Store(Saves);
impl SaveStore for Store {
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
        self.0.borrow().contains_key(name).then(Civil::default)
    }
}
pub struct Plain;
impl Codecs for Plain {
    fn picture(&self, _: &[u8]) -> Result<Picture, String> {
        Err("no pictures here".into())
    }
    fn decode_text(&self, _: Encoding, b: &[u8]) -> String {
        String::from_utf8_lossy(b).into_owned()
    }
    fn encode_text(&self, _: Encoding, t: &str) -> Vec<u8> {
        t.as_bytes().to_vec()
    }
    fn inflate(&self, _: &[u8], _: usize) -> Option<Vec<u8>> {
        None
    }
    fn deflate(&self, d: &[u8]) -> Vec<u8> {
        d.to_vec()
    }
}

pub struct Setup {
    pub profile: Profile,
    disk: Disk,
    ini: Vec<u8>,
    packing: Packing,
    pub encoding: Encoding,
    pub saves: Saves,
}

impl Setup {
    pub fn new(game: Game) -> Self {
        Self {
            profile: profile(game),
            disk: Disk::default(),
            ini: Vec::new(),
            packing: Packing::default(),
            encoding: Encoding::Utf8,
            saves: Saves::default(),
        }
    }
    pub fn page(&self) -> Page {
        Page::new(&self.profile)
    }
    pub fn file(mut self, name: &str, data: Vec<u8>) -> Self {
        self.disk = self.disk.with(name, data);
        self
    }
    pub fn ini(mut self, text: &str) -> Self {
        self.ini.extend(text.as_bytes());
        self
    }
    pub fn packed(mut self, packing: Packing) -> Self {
        self.packing = packing;
        self
    }
    pub fn run(self) -> Host {
        self.run_with_program("AI5WIN.EXE")
    }
    pub fn run_with_program(self, program: &str) -> Host {
        let io = SharedIo::default();
        let ini = Ini::read(&self.ini);
        let mut files = Files::open(Rc::new(self.disk), &ini);
        files.packing = self.packing;
        let options = Options {
            profile: self.profile,
            encoding: self.encoding,
            title: "A game".into(),
            start: b"START.MES".to_vec(),
            resident: None,
            ini,
            program: Some(program.into()),
            seed: 7,
        };
        let store = Rc::new(Store(self.saves.clone()));
        let engine = Engine::new(io.clone(), files, store, Rc::new(Plain), options);
        Host {
            running: engine.start(),
            io,
            saves: self.saves,
            sounds: Vec::new(),
            end: None,
        }
    }
}

/// A game that runs in plain memory. Letters are full blocks, one pixel
/// smaller than their cells on each side.
pub struct Host {
    pub io: SharedIo,
    pub saves: Saves,
    pub sounds: Vec<SoundCommand>,
    pub end: Option<Stop>,
    running: Running,
}

impl Host {
    /// Steps of 16 milliseconds.
    pub fn steps(&mut self, count: usize) -> &mut Self {
        for _ in 0..count {
            while self.end.is_none() {
                self.end = self.running.step();
                let mut io = self.io.borrow_mut();
                let wants = std::mem::take(&mut io.glyph_wants);
                for &(font, c) in &wants {
                    let size = u32::from(font.size);
                    let half = crysirror_system35::text::is_half(c);
                    let w = if half { size / 2 } else { size } - 2;
                    let shape = GlyphBitmap {
                        left: 1,
                        top: (size as i32 * 43 + 25) / 50 - 1,
                        width: w,
                        height: size - 2,
                        coverage: vec![255; (w * (size - 2)) as usize],
                    };
                    io.glyphs.insert((font, c), Some(Rc::new(shape)));
                }
                self.sounds.extend(io.sound.drain(..));
                if wants.is_empty() {
                    io.now_ms += 16;
                    break;
                }
            }
        }
        self
    }
    pub fn press(&mut self, key: usize) -> &mut Self {
        self.io.borrow_mut().keys.0[key] = true;
        self.steps(3);
        self.io.borrow_mut().keys.0[key] = false;
        self.steps(3)
    }
    pub fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        let io = self.io.borrow();
        let f = io.frame.as_ref().expect("no picture yet");
        let at = (y * f.width as usize + x) * 4;
        [f.rgba[at], f.rgba[at + 1], f.rgba[at + 2]]
    }
    pub fn log(&self) -> Vec<String> {
        self.io.borrow().log.clone()
    }
    pub fn save(&self, name: &str) -> Vec<u8> {
        assert!(
            self.saves.borrow().contains_key(name),
            "{name} is missing: {:?} {:?}",
            self.log(),
            self.end
        );
        self.saves.borrow()[name].clone()
    }
    pub fn played(&self) -> Vec<Arc<[u8]>> {
        let data = self.sounds.iter().filter_map(|c| match c {
            SoundCommand::Play(p) => match &p.source {
                SoundSource::Encoded(d) | SoundSource::Music(d) => Some(d.clone()),
                SoundSource::File(_) => None,
            },
            _ => None,
        });
        data.collect()
    }
}

/// Word variable `i` in a save.
pub fn word(p: &Profile, save: &[u8], i: usize) -> u16 {
    let at = p.layout.words + i * 2;
    u16::from_le_bytes([save[at], save[at + 1]])
}
pub fn long(p: &Profile, save: &[u8], i: usize) -> u32 {
    let at = p.layout.longs + i * 4;
    u32::from_le_bytes(save[at..at + 4].try_into().unwrap())
}
/// A GP8 picture whose pixels come from a function.
pub fn gp8(place: [u16; 4], colors: &[(u8, [u8; 3])], px: impl Fn(u16, u16) -> u8) -> Vec<u8> {
    let mut out: Vec<u8> = place.iter().flat_map(|v| v.to_le_bytes()).collect();
    let mut palette = [0; 1024];
    for &(i, [r, g, b]) in colors {
        palette[usize::from(i) * 4..][..3].copy_from_slice(&[b, g, r]);
    }
    out.extend(palette);
    let [_, _, w, h] = place;
    let mut rows = Vec::new();
    for y in (0..h).rev() {
        rows.extend((0..w).map(|x| px(x, y)));
        rows.resize(rows.len().next_multiple_of(4), 0);
    }
    out.extend(pack(&rows));
    out
}
/// A GPX picture with literals only. Its colours begin at entry 10.
pub fn gpx(place: [u16; 4], colors: &[(u8, [u8; 3])], px: impl Fn(u16, u16) -> u8) -> Vec<u8> {
    let mut out: Vec<u8> = place
        .iter()
        .chain(&[0])
        .flat_map(|v| v.to_le_bytes())
        .collect();
    out.resize(0x2ce, 0);
    for &(i, c) in colors {
        out[10 + (usize::from(i) - 10) * 3..][..3].copy_from_slice(&c);
    }
    let [_, _, w, h] = place;
    let mut bits = Vec::new();
    for y in 0..h {
        for x in 0..w {
            bits.push(1);
            bits.extend((0..8).rev().map(|i| px(x, y) >> i & 1));
        }
    }
    bits.resize(bits.len().next_multiple_of(8), 0);
    out.extend(bits.chunks(8).map(|b| b.iter().fold(0, |n, b| n << 1 | b)));
    out
}
/// A G16 picture of one colour of five bits per part.
pub fn g16(place: [u16; 4], c: impl Fn(u16, u16) -> u16) -> Vec<u8> {
    let mut out: Vec<u8> = place.iter().flat_map(|v| v.to_le_bytes()).collect();
    let [_, _, w, h] = place;
    let mut rows = Vec::new();
    for y in (0..h).rev() {
        rows.extend((0..w).flat_map(|x| c(x, y).to_le_bytes()));
        rows.resize(rows.len().next_multiple_of(4), 0);
    }
    out.extend(pack(&rows));
    out
}
