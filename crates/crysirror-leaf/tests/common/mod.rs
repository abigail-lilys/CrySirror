// SPDX-License-Identifier: MPL-2.0
//! Builds the engine's files; no commercial game data is involved.
#![allow(dead_code)]

pub mod older;

use crysirror_leaf::{files::Files, lzss};
use std::collections::BTreeMap;

fn word(out: &mut Vec<u8>, value: u32) {
    out.extend(value.to_le_bytes());
}

/// An archive; entries marked true are packed. Like those of the Chinese edition it
/// gives a packed size that is eight too small.
pub fn kcap(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
    let mut out = b"KCAP".to_vec();
    word(&mut out, 0);
    word(&mut out, 0);
    word(&mut out, files.len() as u32 + 1);
    let mut body = Vec::new();
    let start = 16 + (files.len() + 1) * 44;
    // A folder that the developers left behind.
    word(&mut out, 0xcccc_cccc);
    out.extend([0xcc; 40]);
    for (name, data, packed) in files {
        let mut stored = Vec::new();
        if *packed {
            let data_packed = lzss::pack(data);
            word(&mut stored, data_packed.len() as u32);
            word(&mut stored, data.len() as u32);
            stored.extend(data_packed);
        } else {
            stored.extend(*data);
        }
        word(&mut out, (*packed).into());
        let mut field = [0xcc; 24];
        let (raw, ..) = encoding_rs::SHIFT_JIS.encode(name);
        field[..raw.len()].copy_from_slice(&raw);
        field[raw.len()] = 0;
        out.extend(field);
        out.extend([0; 8]);
        word(&mut out, (start + body.len()) as u32);
        word(&mut out, stored.len() as u32);
        body.extend(stored);
    }
    out.extend(body);
    out
}

pub fn lac(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = b"LAC\0".to_vec();
    word(&mut out, files.len() as u32);
    let mut body: Vec<u8> = Vec::new();
    for (name, data) in files {
        let mut field = [0; 32];
        for (to, from) in field.iter_mut().zip(name.bytes()) {
            *to = !from;
        }
        out.extend(field);
        word(&mut out, data.len() as u32);
        word(&mut out, (8 + files.len() * 40 + body.len()) as u32);
        body.extend(*data);
    }
    out.extend(body);
    out
}

/// A picture of one colour. `bits` is what the file says about its pixels.
pub fn tga(size: [u16; 2], bits: u8, [r, g, b, a]: [u8; 4]) -> Vec<u8> {
    let mut out = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    out.extend(size[0].to_le_bytes());
    out.extend(size[1].to_le_bytes());
    out.extend([bits, 0x28]);
    for _ in 0..usize::from(size[0]) * usize::from(size[1]) {
        out.extend(&[b, g, r, a][..if bits == 24 { 3 } else { 4 }]);
    }
    out
}

/// A pattern that gets brighter from left to right.
pub fn ramp(width: u32, height: u32) -> Vec<u8> {
    let mut out = b"BM".to_vec();
    for value in [
        0,
        0,
        54 + 1024,
        40,
        width,
        height,
        1 | 8 << 16,
        0,
        0,
        0,
        0,
        256,
        0,
    ] {
        word(&mut out, value);
    }
    for value in 0..=255 {
        out.extend([value, value, value, 0]);
    }
    for _ in 0..height {
        out.extend((0..width).map(|x| (x * 255 / (width - 1)) as u8));
        out.extend(vec![0; (width.next_multiple_of(4) - width) as usize]);
    }
    out
}

/// A name, argument types, and defaults where there are any.
pub type Signature<'a> = (&'a str, &'a [u8], &'a [Option<i32>]);

pub fn fnc(first: u32, functions: &[Signature]) -> Vec<u8> {
    let mut out = Vec::new();
    word(&mut out, first);
    for (name, types, defaults) in functions {
        let mut field = [0xcc; 32];
        field[..name.len()].copy_from_slice(name.as_bytes());
        field[name.len()] = 0;
        out.extend(field);
        out.extend([types.len() as u8, u8::from(!defaults.is_empty()), 0, 0]);
        word(&mut out, 3);
        let mut kinds = [0; 16];
        kinds[..types.len()].copy_from_slice(types);
        out.extend(kinds);
        for i in 0..16 {
            let default = defaults.get(i).copied().flatten();
            word(&mut out, default.map_or(0x8000_0000, |value| value as u32));
        }
    }
    out
}

/// Words of a program. Jumps name labels, which [`program`] turns into places.
#[derive(Clone, Copy, Debug)]
pub enum W {
    /// A word as it is.
    N(i32),
    /// The place of a mark.
    To(&'static str),
    Mark(&'static str),
}

use W::{Mark, N, To};

pub fn int(value: i32) -> Vec<W> {
    vec![N(5), N(3), N(value)]
}

pub fn float(value: f32) -> Vec<W> {
    vec![N(5), N(4), N(value.to_bits() as i32)]
}

pub fn text(index: i32) -> Vec<W> {
    vec![N(3), N(index)]
}

pub fn global(index: i32) -> Vec<W> {
    vec![N(1), N(index)]
}

/// An element of a local array.
pub fn local(array: i32, index: i32) -> Vec<W> {
    [vec![N(2), N(array)], int(index), op(27)].concat()
}

pub fn op(operator: i32) -> Vec<W> {
    vec![N(6), N(operator)]
}

pub fn end() -> Vec<W> {
    op(30)
}

pub fn control(words: &[W]) -> Vec<W> {
    [&[N(0)], words].concat()
}

pub fn mark(name: &'static str) -> Vec<W> {
    vec![Mark(name)]
}

pub fn goto(name: &'static str) -> Vec<W> {
    control(&[N(12), To(name)])
}

/// `variable = value;`
pub fn set(variable: Vec<W>, value: Vec<W>) -> Vec<W> {
    [variable, value, op(0), end()].concat()
}

/// Calls a function of [`FUNCTIONS`] with these arguments, as a statement.
pub fn call(name: &str, arguments: &[Vec<W>]) -> Vec<W> {
    [value(name, arguments), end()].concat()
}

/// Calls a function inside of an expression.
pub fn value(name: &str, arguments: &[Vec<W>]) -> Vec<W> {
    let id = |table: &[Signature], first: usize| {
        let at = table.iter().position(|(other, ..)| *other == name);
        at.map(|at| (at + first) as i32)
    };
    let id = id(BASE, 0).or_else(|| id(FUNCTIONS, 128));
    let id = id.unwrap_or_else(|| panic!("no function {name}"));
    [arguments.concat(), vec![N(4), N(id)]].concat()
}

/// Blocks are marks with their number.
pub fn program(blocks: &[(i32, &'static str)], code: &[Vec<W>]) -> Vec<u8> {
    let code = code.concat();
    let head = 3 + blocks.len() * 2;
    let mut marks = BTreeMap::new();
    let mut at = head;
    for word in &code {
        match word {
            Mark(name) => assert!(marks.insert(*name, at * 4).is_none(), "{name} twice"),
            _ => at += 1,
        }
    }
    let mut out = b"LSCR".to_vec();
    word(&mut out, 12 + blocks.len() as u32 * 8);
    word(&mut out, blocks.len() as u32);
    for (id, name) in blocks {
        word(&mut out, *id as u32);
        word(&mut out, marks[name] as u32);
    }
    for part in code {
        match part {
            N(value) => word(&mut out, value as u32),
            To("") => word(&mut out, 0),
            To(name) => word(&mut out, marks[name] as u32),
            Mark(_) => {}
        }
    }
    out
}

/// A script of one block.
pub fn script(code: &[Vec<W>]) -> Vec<u8> {
    let start = [mark("start"), control(&[N(0)])].concat();
    let stop = control(&[N(1)]);
    program(&[(0, "start")], &[&[start], code, &[stop]].concat())
}

const NONE: &[Option<i32>] = &[];
const I: u8 = 3;
const F: u8 = 4;
const T: u8 = 5;

pub const BASE: &[Signature] = &[
    ("SLoad", &[T, I], &[None, Some(0)]),
    ("SCall", &[T, I], &[None, Some(0)]),
    ("call", &[I], NONE),
    ("run", &[], NONE),
    ("print", &[6], NONE),
    ("ret", &[], NONE),
    ("int", &[6], NONE),
    ("float", &[6], NONE),
    ("rand", &[I], NONE),
    ("sin", &[F], NONE),
];

/// Numbered from 128 on, in an order of their own.
pub const FUNCTIONS: &[Signature] = &[
    ("SetMessageE", &[T, 7, I], NONE),
    ("EndMessage", &[I], &[Some(1)]),
    ("WN", &[6], NONE),
    ("WR", &[I, I], &[Some(-1), Some(0)]),
    ("VI", &[7, I], &[None, Some(-1)]),
    ("VV", &[I, I, I, I, 7], NONE),
    (
        "B",
        &[I, I, I, I, I, I, I, F, F],
        &[
            Some(1),
            Some(-2),
            Some(0),
            Some(30),
            Some(0),
            Some(0),
            Some(0),
            Some(0x44a0_0000),
            Some(0x4434_0000),
        ],
    ),
    ("BC", &[I, I, I, I], &[Some(1), Some(-2), Some(0), Some(30)]),
    ("V", &[I, I, I, I], &[Some(1), Some(-2), Some(0), Some(30)]),
    (
        "C",
        &[I; 8],
        &[
            None,
            None,
            None,
            Some(0),
            Some(0),
            Some(15),
            Some(256),
            Some(128),
        ],
    ),
    (
        "CW",
        &[I; 6],
        &[None, None, None, Some(0), Some(256), Some(128)],
    ),
    ("CR", &[I; 3], &[None, Some(0), Some(15)]),
    ("FB", &[I; 4], &[Some(-1), Some(128), Some(128), Some(128)]),
    ("F", &[I; 5], NONE),
    ("SetShake", &[I; 5], NONE),
    ("SetTimeMode", &[I], &[Some(0)]),
    ("SetEffctMode", &[T, I], &[None, Some(0)]),
    ("SetWeather", &[I; 5], NONE),
    ("ResetWeather", &[], NONE),
    (
        "LoadBmp",
        &[I, T, I, I, T, I, T, I],
        &[
            None,
            None,
            Some(0),
            Some(-1),
            Some(0),
            Some(256),
            Some(0),
            Some(0),
        ],
    ),
    ("SetBmpParam", &[I; 3], &[None, None, Some(-1)]),
    ("SetBmpMove", &[I; 3], NONE),
    ("ReleaseBmp", &[I], NONE),
    ("M", &[I; 4], &[None, Some(-2), Some(1), Some(255)]),
    ("MS", &[I], &[Some(0)]),
    (
        "SEP",
        &[I; 6],
        &[None, None, Some(0), Some(1), Some(255), Some(0)],
    ),
    ("SES", &[I; 2], &[None, Some(0)]),
    ("SEW", &[I; 2], &[None, Some(0)]),
    ("SetMovie", &[T, I], &[None, Some(0)]),
    ("Wait", &[I; 3], &[None, Some(0), Some(0)]),
    ("runEX", &[], NONE),
    ("StartTimer", &[], NONE),
    ("GetTimer", &[], NONE),
    ("GoTitle", &[], NONE),
    ("GetGameFlag", &[I], NONE),
    ("SetGameFlag", &[I; 2], NONE),
    (
        "SetSelectMess",
        &[T, I, I, I],
        &[None, Some(99), Some(0), Some(0)],
    ),
    ("SetSelect", &[I], &[Some(3)]),
    ("NevelMode", &[I], NONE),
    ("GetReplayMode", &[], NONE),
    ("Calender", &[I; 5], &[None, None, None, Some(-1), Some(1)]),
    ("S", &[I; 4], NONE),
    ("NB", &[I; 2], &[Some(0), Some(1)]),
    ("Mystery", &[I], NONE),
    // Fractions for the places, as another table may have them.
    ("Z", &[F, F, F, F, I, I, I], NONE),
    ("WSZ", &[], NONE),
    ("ChangeWeather", &[I; 3], NONE),
    (
        "LoadBmpAnime",
        &[I, T, I, T, I, T],
        &[None, None, Some(0), Some(0), Some(256), Some(0)],
    ),
    (
        "SetBmpAnimePlay",
        &[I; 4],
        &[None, Some(0), Some(1), Some(1)],
    ),
    ("WaitBmpAnime", &[I], NONE),
    ("SetBmpAvi", &[I, T, I], &[None, None, Some(0)]),
    ("WaitBmpAvi", &[I], NONE),
    ("R", &[I; 4], &[None, None, None, Some(0)]),
    ("SetBmpRevParam", &[I; 2], NONE),
    ("SetBmpRoll", &[I; 4], NONE),
    ("VA", &[I, I, I, I, 7], NONE),
    ("VW", &[I], &[Some(0)]),
    ("VS", &[I; 2], &[Some(0), Some(0)]),
    ("MP", &[I], NONE),
    ("MV", &[I; 2], NONE),
    ("MW", &[], NONE),
    ("SEVW", &[I], NONE),
    ("K", &[], NONE),
    ("SetDemoMode", &[I; 2], &[None, Some(60)]),
    ("W", &[I], &[Some(0)]),
];

/// An animation of 30 frames per second: one image of 8 by 4 pixels, whose left half is
/// shown at 3, 5 for two frames, then the right half, mirrored, for three; both twice.
/// The second sprite shows the left half without end.
pub fn animation(image: &str) -> Vec<u8> {
    let mut out = b"INAS".to_vec();
    word(&mut out, 0);
    out.extend([0; 8]);
    for value in [1, 30, 2, 2, 1] {
        word(&mut out, value);
    }
    for (left, mirror) in [(0u16, 0), (4, 0x10)] {
        out.extend([1, 128, 128, 128, 0, 0, 0, 0]);
        for value in [0, 0, 0, 1] {
            word(&mut out, value);
        }
        // A part that is on, of image 0.
        out.extend([1, 128, 128, 128, 0, 0xcc, 0, 0, 0, 0, 0xcc, 0xcc]);
        word(&mut out, mirror);
        out.extend([0; 4]);
        word(&mut out, u32::MAX);
        for value in [left, 0, 4, 4, 3, 5] {
            out.extend(value.to_le_bytes());
        }
        word(&mut out, 0);
    }
    let sprites: [&[[u16; 4]]; 2] = [
        &[[2, 1, 0, 0], [1, 0, 2, 0], [1, 1, 3, 0], [3, 0, 0, 0]],
        &[[2, 0, 0, 0], [1, 0, 1, 0], [3, 0, 0, 0]],
    ];
    for steps in sprites {
        word(&mut out, 1);
        word(&mut out, steps.len() as u32);
        for step in steps.iter().chain([&[0; 4]]) {
            out.extend(step.iter().flat_map(|value| value.to_le_bytes()));
        }
    }
    out.extend(image.as_bytes());
    out.push(0);
    out
}

/// A folder in memory.
#[derive(Clone, Default)]
pub struct Folder {
    pub names: Vec<String>,
    pub data: BTreeMap<String, Vec<u8>>,
}

impl Folder {
    pub fn with(mut self, path: &str, data: Vec<u8>) -> Self {
        self.names.push(path.to_owned());
        self.data.insert(path.to_owned(), data);
        self
    }
}

impl Files for Folder {
    fn paths(&self) -> &[String] {
        &self.names
    }

    fn size(&self, path: &str) -> anyhow::Result<Option<u64>> {
        Ok(self.data.get(path).map(|data| data.len() as u64))
    }

    fn read(&self, path: &str, offset: u64, length: usize) -> anyhow::Result<Vec<u8>> {
        let part = self.data[path].get(offset as usize..offset as usize + length);
        Ok(part
            .ok_or_else(|| anyhow::anyhow!("{path} is cut off"))?
            .to_vec())
    }
}

/// Texts in Shift-JIS, joined the way scripts have them.
pub fn texts(parts: &[&str]) -> Vec<u8> {
    let parts = parts.join(",");
    let (raw, _, broken) = encoding_rs::SHIFT_JIS.encode(&parts);
    assert!(!broken);
    raw.into_owned()
}

/// An archive of scripts with the function tables.
pub fn scripts(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let (base, more) = (fnc(0, BASE), fnc(128, FUNCTIONS));
    let globals = b"0,first,5\r\n0,second,0\r\n".to_vec();
    let mut all: Vec<(&str, &[u8], bool)> = vec![
        ("LFScriptFunc.fnc", &base, true),
        ("LFScriptFuncEx.fnc", &more, true),
        ("Global.vrb", &globals, false),
    ];
    all.extend(files.iter().map(|(name, data)| (*name, &data[..], true)));
    kcap(&all)
}
