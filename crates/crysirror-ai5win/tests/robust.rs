//! Broken scripts end with a report, never with a panic.

mod common;

use common::*;
use crysirror_ai5win::profile::Code;
use crysirror_ai5win::title::TITLES;
use crysirror_system35::Stop;
use crysirror_system35::io::vk;

struct Chance(u32);
impl Chance {
    fn below(&mut self, n: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 % n
    }
    /// A small number, a place on the screen, or anything.
    fn value(&mut self) -> u32 {
        match self.below(8) {
            0..=4 => self.below(12),
            5 => self.below(800),
            6 => self.below(0x1_0000),
            _ => self.below(u32::MAX),
        }
    }
}

/// Calls with any number of values. Most of them are system calls and
/// utilities, which do the most.
fn script(code: Code, c: &mut Chance) -> Vec<u8> {
    let mut out = Vec::new();
    let number = |out: &mut Vec<u8>, n: u32| {
        match n {
            0..=0x7f => out.push(n as u8),
            0x80..=0xffff => {
                out.push(0xf1);
                out.extend((n as u16).to_le_bytes());
            }
            _ => {
                out.push(0xf2);
                out.extend(n.to_le_bytes());
            }
        }
        out.push(0xff);
    };
    let aiwin = code == Code::Aiwin;
    let classic = matches!(code, Code::Classic | Code::Subroutines | Code::Remake);
    for _ in 0..60 {
        let util = c.below(3) == 0;
        if aiwin {
            out.push(if util { 2 } else { 0x15 + c.below(0x20) as u8 });
        } else {
            let first = if classic { 0x0d } else { 0x0b };
            out.push(if util { first + 5 } else { first });
        }
        if !util && !aiwin {
            number(&mut out, c.below(36));
        }
        for i in 0..c.below(9) {
            let text = c.below(12) == 0;
            let n = if util && i == 0 {
                c.below(120)
            } else {
                c.value()
            };
            match (aiwin, text) {
                (true, true) => out.extend(b"\xf5A.DAT\xff"),
                (false, true) => out.extend(b"\x01A.DAT\0"),
                (true, false) => number(&mut out, n),
                (false, false) => {
                    out.push(2);
                    number(&mut out, n);
                }
            }
        }
        out.push(if aiwin { 0xff } else { 0 });
    }
    out
}

#[test]
fn calls_by_chance() {
    let runs = 6;
    let run = |game| {
        std::thread::spawn(move || {
            let mut c = Chance(0x1234_5678);
            for _ in 0..runs {
                let s = Setup::new(game);
                let code = script(s.profile.code, &mut c);
                let table = [1u32.to_le_bytes(), 0u32.to_le_bytes()].concat();
                let code = if s.profile.tables {
                    [table, code].concat()
                } else {
                    code
                };
                let bytes: Vec<u8> = (0..4000).map(|_| c.value() as u8).collect();
                let mut h = s.file("START.MES", code).file("A.DAT", bytes).run();
                for _ in 0..12 {
                    h.steps(4);
                    h.press([vk::RETURN, vk::DOWN, vk::ESCAPE][c.below(3) as usize]);
                    if matches!(h.end, Some(Stop::Fault(_) | Stop::Quit)) {
                        break;
                    }
                }
            }
        })
    };
    let failed: Vec<&str> = TITLES
        .chunks(4)
        .flat_map(|all| {
            let all: Vec<_> = all.iter().map(|t| (t.0, run(t.1))).collect();
            all.into_iter()
                .filter_map(|(id, t)| t.join().is_err().then_some(id))
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(failed, [""; 0]);
}
