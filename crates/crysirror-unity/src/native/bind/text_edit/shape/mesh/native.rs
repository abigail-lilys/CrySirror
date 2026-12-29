// SPDX-License-Identifier: MPL-2.0
use crysirror_guest_x64::{Files, Machine, Out, Stat};
use std::sync::Arc;
struct Empty;
impl Files for Empty {
    fn read(&self, _: &str) -> Option<Arc<Vec<u8>>> {
        None
    }
    fn stat(&self, _: &str) -> Option<Stat> {
        None
    }
}
#[test]
#[ignore = "requires Linux x64 UnityPlayer.so 6000.7.0f1"]
fn original_textcore_mesh() -> Result<(), Box<dyn std::error::Error>> {
    let mut m = Machine::new(Box::new(Empty), false)?;
    let base = 0x100000000;
    let player = std::fs::read(std::env::var("UNITY_TEXT_LINUX")?)?;
    assert!(player.starts_with(b"\x7fELF") && player.len() >= 0x1a44000);
    // Use the cached single-run path, arena-backed temp vectors, and a
    // synthetic font extent provider. Unity executes the line layout,
    // mesh builder and exported queries on this shared set of inputs.
    m.map(0, 4096)?;
    m.map(base + 0x1b0000, 0x30000)?;
    m.write(base + 0x1b0000, &player[0x1b0000..0x1e0000])?;
    m.map(base + 0x1a05000, 0x40000)?;
    m.write(base + 0x1a05000, &player[0x1a04000..0x1a44000])?;
    m.executable(base + 0x1a05000, 0x40000)?;
    m.map(base + 0x3064000, 4096)?;
    for off in [0x30641d0, 0x3064850] {
        m.write(
            base + off,
            &[0x48, 0x89, 0xf8, 0x48, 0x89, 0xd1, 0xf3, 0xa4, 0xc3],
        )?;
    }
    m.executable(base + 0x3064000, 4096)?;
    m.map(base + 0xde2000, 0x6000)?;
    let vec = m.provide(
        "grow",
        Arc::new(|m| {
            let v = m.reg(7);
            assert!(m.r64(v + 16)? == 0);
            let at = m.alloc(512)?;
            m.w64(v, at)?;
            m.w64(v + 24, 256)?;
            Ok(Out::Ret(at))
        }),
    );
    m.map(base + 0x199c000, 4096)?;
    for off in [0xde2230, 0xde7ce0, 0x199c6c0] {
        let mut jmp = vec![0x48, 0xb8];
        jmp.extend(vec.to_le_bytes());
        jmp.extend([0xff, 0xe0]);
        m.write(base + off, &jmp)?;
    }
    m.write(base + 0xde3f70, &[0xc3])?;
    m.executable(base + 0xde2000, 0x6000)?;
    m.map(base + 0xfc0000, 4096)?;
    m.write(base + 0xfc0000, &player[0xfbf000..0xfc0000])?;
    m.executable(base + 0xfc0000, 4096)?;
    m.map(base + 0x324e000, 4096)?;
    m.map(base + 0x3016000, 4096)?;
    m.write(base + 0x3016f80, &[0xb0, 1, 0xc3])?;
    m.executable(base + 0x3016000, 4096)?;
    m.write(
        base + 0x1a269f0,
        &[0xc6, 2, 0, 0xc6, 1, 0, 0x48, 0x89, 0xf0, 0xc3],
    )?;
    m.map(base + 0x301b000, 8192)?;
    for (off, reg) in [(0x301b5e0, 6usize), (0x301c290, 2usize)] {
        let new = m.provide(
            &format!("alloc{off}"),
            Arc::new(move |m| {
                let size = m.reg(reg);
                assert!(size < 0x10000);
                let dst = m.alloc(size.max(16))?;
                Ok(Out::Ret(dst))
            }),
        );
        let mut jmp = vec![0x48, 0xb8];
        jmp.extend(new.to_le_bytes());
        jmp.extend([0xff, 0xe0]);
        m.write(base + off, &jmp)?;
    }
    m.executable(base + 0x301b000, 8192)?;
    m.map(base + 0x47d000, 4096)?;
    m.write(base + 0x47d000, &player[0x47d000..0x47e000])?;
    m.map(base + 0x5000000, 4096)?;
    for (idx, a) in [
        0x1a3dbf0, 0x1a3dc20, 0x1a3e010, 0x1a3e3c0, 0x1a3e7c0, 0x1a3ebb0, 0x1a40080,
    ]
    .into_iter()
    .enumerate()
    {
        let mut v = vec![0x48, 0x83, 0xec, 0x08, 0x48, 0xb8];
        v.extend((base + a).to_le_bytes());
        v.extend([
            0xff, 0xd0, 0x66, 0x0f, 0x7e, 0xc0, 0x48, 0x83, 0xc4, 0x08, 0xc3,
        ]);
        m.write(base + 0x5000000 + 32 * idx as u64, &v)?;
    }
    m.executable(base + 0x199c000, 4096)?;
    // movd xmm0,esi; jmp rdx (page height)
    m.write(base + 0x5000800, &[0x66, 0x0f, 0x6e, 0xc6, 0xff, 0xe2])?;
    m.executable(base + 0x5000000, 4096)?;
    let mut metrics = vec![0x48, 0xb8];
    metrics.extend((64u64 | (768u64 << 32)).to_le_bytes());
    metrics.extend([0x48, 0xba]);
    metrics.extend((512u64 | ((-896i64 as u64) << 32)).to_le_bytes());
    metrics.push(0xc3);
    m.write(base + 0x1a1d850, &metrics)?;
    m.map(base + 0x1fad000, 0x2000)?;
    m.write(base + 0x1fad000, &player[0x1fac000..0x1fae000])?;
    m.executable(base + 0x1fad000, 0x2000)?;
    m.map(base + 0x3c5000, 4096)?;
    m.write(base + 0x3c5000, &player[0x3c5000..0x3c6000])?;
    m.map(base + 0x41b000, 0x20000)?;
    m.write(base + 0x41b000, &player[0x41b000..0x43b000])?;
    let round = m.provide(
        "lroundf",
        Arc::new(|m| {
            Ok(Out::Ret(
                f32::from_bits(m.reg(7) as u32).round() as i64 as u64
            ))
        }),
    );
    let mut thunk = vec![0x66, 0x0f, 0x7e, 0xc7, 0x48, 0xb8];
    thunk.extend(round.to_le_bytes());
    thunk.extend([0xff, 0xe0]);
    m.write(base + 0x3064b20, &thunk)?;
    m.start()?;
    let mut layouts = 0;
    let mut motions = 0;
    let mut pointer_checks = 0;
    let mut link_hits = 0;
    let (mut highlights, mut vertical, mut drags) = (0, 0, 0);
    let p = m.alloc(0x10000)?;
    for (text, brk) in [
        ("ab defg", &[0, 3, 7][..]),
        ("abcd e fghi jkl", &[0, 5, 7, 12, 15]),
        ("abcdef", &[0, 6]),
        ("a  b c", &[0, 3, 5, 6]),
    ] {
        for (width, dx, dy) in [
            (40, 1, 1),
            (50, 1, 1),
            (100, 1, 1),
            (50, 3, 0),
            (100, 4, 2),
            (50, 2, 3),
            (50, 0, 4),
            (50, 2, 5),
        ] {
            if text.len() > 7 && (width != 50 || dx != 1) {
                continue;
            }
            layouts += 1;
            let n = text.len() as u64;
            m.write(p, &[0; 0x10000])?;
            let par = p + 0x500;
            m.w64(par + 0x108, p + 0x7800)?;
            m.w64(par + 0x118, n + 1)?;
            for i in 0..=n {
                m.w32(p + 0x7800 + 4 * i, i as u32)?;
            }
            let glyphs = p + 0x1000;
            let font = p + 0x3000;
            let lines = p + 0x4000;
            let run = p + 0x6000;
            m.w32(p + 0x220, n as u32)?;
            m.w32(p + 0x274, 0xafffcbaa)?;
            m.w64(p + 0xf8, base + 0x47df28)?;
            m.w64(p + 0x78, par)?;
            m.w64(p + 0x88, 1)?;
            m.w32(p + 0xa0, (n as u32) << 5)?;
            m.w64(p + 0xb0, p + 0x9000)?;
            m.write(
                p + 0x9000,
                &text
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes)
                    .collect::<Vec<_>>(),
            )?;
            m.w64(p + 0x208, font)?;
            m.w32(
                p + 0x224,
                if width < 0 {
                    u32::MAX
                } else {
                    width as u32 * 64
                },
            )?;
            m.w32(p + 0x228, 100 * 64)?;
            m.w32(p + 0x23c, dx)?;
            m.w32(p + 0x240, dy)?;
            m.w32(p + 0x238, 64)?;
            m.w32(p + 0x285, 0)?;
            m.w32(p + 0x244, 128)?;
            m.w32(p + 0x22c, (width >= 0) as u32)?;
            m.w32(p + 0x24c, 20 * 64)?;
            for (offset, val) in [
                (0x60, 20f32),
                (0x64, 1.),
                (0x6c, 23.),
                (0x70, 15.),
                (0x74, 12.),
                (0x80, -5.),
            ] {
                m.w32(font + offset, val.to_bits())?;
                m.w64(font + 0x130, 0x1234567887654321)?;
            }
            m.w32(par + 8, (n as u32) << 5)?;
            m.w64(par + 0x18, p + 0x9000)?;
            m.w64(par + 0x40, lines)?;
            m.w64(par + 0x58, 64)?;
            m.w64(par + 0x60, run)?;
            m.w64(par + 0x70, 1)?;
            m.w64(par + 0x80, glyphs)?;
            m.w64(par + 0x90, n)?;
            m.w64(par + 0xa0, p + 0x7000)?;
            m.w64(par + 0xb0, n)?;
            m.w64(par + 0xc0, p + 0x8000)?;
            m.w64(par + 0xd0, n + 1)?;
            m.w32(par + 0xec, n as u32)?;
            m.w32(run + 4, n as u32)?;
            m.w64(run + 8, font)?;
            m.w32(run + 0x10, 20 * 64)?;
            m.w32(run + 0x2c, n as u32)?;
            m.w32(run + 0x30, n as u32 - 1)?;
            for i in 0..=n {
                m.w32(p + 0x7000 + i * 4, i as u32)?;
                m.w32(p + 0x8000 + i * 4, if brk.contains(&i) { 7 } else { 1 })?;
                if i == n {
                    break;
                }
                let g = glyphs + i * 0x68;
                m.w64(g, run)?;
                m.w32(g + 9, (text.as_bytes()[i as usize] == 32) as u32)?;
                m.w32(g + 0x10, i as u32)?;
                m.w32(g + 0x14, i as u32)?;
                m.w32(g + 0x18, i as u32)?;
                m.w32(g + 0x1c, i as u32)?;
                m.w32(
                    g + 8,
                    1 | if text.as_bytes()[i as usize] == 32 {
                        256
                    } else {
                        0
                    },
                )?;
                m.w32(g + 0x24, 64)?;
                m.w32(g + 0x4c, u32::MAX)?;
                m.w32(g + 0x50, u32::MAX)?;
                m.w32(g + 0x5c, 10 * 64)?;
            }
            let out = p + 0xb000;
            m.set(7, 0);
            m.set(6, p + 0x208);
            m.set(2, p);
            m.set(1, p + 0xaf00);
            m.set(8, out);
            m.call(base + 0x1a38060, &[])?;
            let mesh = m.r64(out)?;
            let elem = m.r64(mesh)?;
            let d = super::tests::sample(text, width);
            let style = super::Style {
                dx: dx as i32,
                dy: dy as i32,
                cap: 12 * 64,
                ..super::tests::style(width)
            };
            let (expected, bytes) =
                super::compose(&d, &style, 0x1234567887654321, super::tests::metrics)?;
            assert_eq!(m.r32(out + 8)?, 1);
            assert_eq!(m.r32(out + 12)? as i32, expected.size[0]);
            assert_eq!(m.r32(out + 16)? as i32, expected.size[1]);
            assert_eq!(m.r32(mesh + 8)? as usize, bytes.len() / super::STRIDE);
            assert_eq!(m.r64(mesh + 16)?, expected.asset);
            for (j, v) in bytes.chunks_exact(4).enumerate() {
                assert_eq!(
                    m.r32(elem + j as u64 * 4)?,
                    u32::from_le_bytes(v.try_into().unwrap()),
                    "{text} w={width} align={dx}/{dy} mesh word {j}"
                );
            }
            m.set(7, p);
            m.set(6, p + 0xc000);
            m.call(base + 0x1a3da60, &[])?;
            for off in (0..20).step_by(4) {
                assert_eq!(m.r32(p + 0xc000 + off)?, m.r32(out + off)?);
            }
            for i in 0..=n {
                for (name, a) in [
                    ("GetLineNumber", 0x1a40330),
                    ("GetFirstCharacterIndexOnLine", 0x1a402d0),
                    ("GetLastCharacterIndexOnLine", 0x1a40300),
                ] {
                    m.set(7, p);
                    m.set(6, i);
                    assert_eq!(
                        m.call(base + a, &[])? as i32,
                        d.row_index(name, i as i32),
                        "{text} {name} at {i}"
                    );
                }
            }
            for i in [0, 1, 2, 3, u32::MAX as u64] {
                for (idx, name) in [
                    "GetLineHeight",
                    "GetLineAscender",
                    "GetLineStartIndex",
                    "GetLineBaselineY",
                    "GetLineXOrigin",
                    "GetLineWidth",
                ]
                .into_iter()
                .enumerate()
                {
                    m.set(7, p);
                    m.set(6, i);
                    let ret = m.call(
                        if idx == 2 {
                            base + 0x1a3e010
                        } else {
                            base + 0x5000000 + idx as u64 * 32
                        },
                        &[],
                    )?;
                    let value = if idx == 2 {
                        super::Value::I32(ret as i32)
                    } else {
                        super::Value::F32(f32::from_bits(ret as u32))
                    };
                    assert_eq!(
                        value,
                        expected.number(name, i as i32, n as i32),
                        "{text} {width} {name} at {i}"
                    );
                }
            }
            for i in 0..n {
                m.set(7, p);
                m.set(6, i);
                m.set(2, p + 0xc000);
                m.call(base + 0x1a3cce0, &[])?;
                for (j, (key, value)) in
                    expected.glyphs[i as usize].fields().into_iter().enumerate()
                {
                    let bits = m.r32(p + 0xc000 + j as u64 * 4)?;
                    assert_eq!(
                        if j == 7 {
                            (bits & 255) as i32
                        } else {
                            bits as i32
                        },
                        value.as_i32()?,
                        "{text} {width} glyph {i} {key}"
                    );
                }
            }
            let mut pick = super::Editor::default();
            for i in 0..=n {
                let point = expected.position(i as i32, false);
                for entry in [0x1a3ff30, 0x1a3ff80] {
                    m.w32(p + 0x110, i as u32)?;
                    m.set(7, p);
                    m.set(6, if entry == 0x1a3ff30 { i } else { p + 0xc000 });
                    m.set(2, p + 0xc000);
                    m.call(base + entry, &[])?;
                    let xy = [
                        f32::from_bits(m.r32(p + 0xc000)?),
                        f32::from_bits(m.r32(p + 0xc004)?),
                    ];
                    assert_eq!(
                        xy,
                        point.to_array(),
                        "{text} w={width} align={dx}/{dy} cursor {i} {entry:x}"
                    );
                }
                m.set(7, p);
                m.set(6, i);
                let h = f32::from_bits(m.call(base + 0x5000000 + 6 * 32, &[])? as u32);
                assert_eq!(h, 20.);
            }
            for x in [-10., 5., 10., 15., 20., 20.01, 23., 30., 45., 100.] {
                for y in [0., 50.5, 50.51, 60., 100.] {
                    let point = glam::Vec2::new(x, y);
                    m.w32(p + 0xc000, x.to_bits())?;
                    m.w32(p + 0xc004, y.to_bits())?;
                    let index = expected.hit(point, false);
                    for (name, entry, shift) in [
                        (
                            "GetCursorLogicalIndexFromPosition_Injected",
                            0x1a3fef0,
                            false,
                        ),
                        ("IsOverSelection_Injected", 0x1a436d0, false),
                        ("MoveCursorToPosition_Injected", 0x1a43530, false),
                        ("MoveCursorToPosition_Injected", 0x1a43530, true),
                        ("MoveAltCursorToPosition_Injected", 0x1a43610, false),
                    ] {
                        pick.cursor = 1;
                        pick.anchor = 5;
                        pick.alternate = Some(2);
                        m.w32(p + 0x110, 1)?;
                        m.w32(p + 0x114, 5)?;
                        m.w32(p + 0x118, 2)?;
                        m.set(7, p);
                        m.set(6, p + 0xc000);
                        m.set(2, u64::from(shift));
                        let ret = m.call(base + entry, &[])?;
                        if let Some(v) = pick.point_action(name, index, shift) {
                            let actual = if entry == 0x1a436d0 {
                                ret as u8 as i32
                            } else {
                                ret as i32
                            };
                            assert_eq!(
                                actual, v,
                                "{text} w={width} align={dx}/{dy} {name} {point:?}"
                            );
                        }
                        assert_eq!(
                            (
                                m.r32(p + 0x110)? as i32,
                                m.r32(p + 0x114)? as i32,
                                m.r32(p + 0x118)? as i32
                            ),
                            (pick.cursor, pick.anchor, pick.alternate.unwrap())
                        );
                        pointer_checks += 1;
                    }
                }
            }
            // 6000.7 returns a vector of physical rectangles, in line order.
            for a in 0..=n {
                for b in 0..=n {
                    let r = p + 0xc000;
                    m.write(r, &[0; 64])?;
                    m.set(7, r);
                    m.set(6, p);
                    m.set(2, a);
                    m.set(1, b);
                    m.call(base + 0x1a2f190, &[])?;
                    let ptr = m.r64(r)?;
                    let len = m.r64(r + 16)?;
                    let words = expected.highlights(a as i32, b as i32);
                    assert_eq!(
                        len as usize * 4,
                        words.len(),
                        "{text} highlight {a}/{b} {width} {dx}"
                    );
                    for (k, word) in words.into_iter().enumerate() {
                        assert_eq!(
                            f32::from_bits(m.r32(ptr + 4 * k as u64)?),
                            f32::from_bits(word as u32),
                            "{text} rect {a}/{b} {width} {dx} {k}"
                        );
                    }
                    highlights += 1;
                }
            }
            let mut ed = super::Editor {
                display: d,
                ..Default::default()
            };
            ed.display.generated = Some(expected);
            let table = p + 0xc100;
            m.w64(p + 0x198, table)?;
            m.w64(p + 0x1a8, 2)?;
            for (k, start, end, id) in [(0, 1, 3, 8), (1, 4, n as i32, 3)] {
                let r = table + k * 0x108;
                m.w32(r, start as u32)?;
                m.w32(r + 4, (end - start) as u32)?;
                m.w32(r + 0x3c, id)?;
                ed.display.links.push(super::Link {
                    range: start..end,
                    id: id as i32,
                    tint: None,
                });
            }
            for row in &ed.display.generated.as_ref().unwrap().lines {
                for g in &row.stops {
                    let bottom = row.baseline - row.ascent + row.height;
                    for x in [g.left, g.left + 0.01, g.right, g.right + 0.01] {
                        for y in [bottom - row.height, bottom, bottom + 0.01] {
                            let pt = p + 0xb800;
                            m.w32(pt, x.to_bits())?;
                            m.w32(pt + 4, y.to_bits())?;
                            m.set(7, pt);
                            m.set(6, p);
                            let expected = m.call(base + 0x1a3bfc0, &[])? as i32;
                            assert_eq!(
                                expected,
                                ed.display.link_at(glam::Vec2::new(x, y)),
                                "{text} {width} {dx} {x} {y}"
                            );
                            link_hits += 1;
                        }
                    }
                }
            }
            for (method, entry) in [
                ("MoveUp", 0x1a423d0),
                ("MoveDown", 0x1a424b0),
                ("SelectUp", 0x1a40fb0),
                ("SelectDown", 0x1a41050),
                ("MovePageUp", 0x1a425a0),
                ("MovePageDown", 0x1a42660),
                ("SelectPageUp", 0x1a410f0),
                ("SelectPageDown", 0x1a41190),
            ] {
                for h in [0f32, 23.5, 46., 100.] {
                    for (c, b) in (0..=n as i32).map(|i| (i, i)).chain([(1, 5), (5, 1)]) {
                        ed.cursor = c;
                        ed.anchor = b;
                        ed.horizontal = true;
                        ed.alternate = Some(2);
                        m.w32(p + 0x110, c as u32)?;
                        m.w32(p + 0x114, b as u32)?;
                        m.w32(p + 0x118, 2)?;
                        m.w32(p + 0x11c, 256)?;
                        m.set(7, p);
                        m.set(6, h.to_bits() as u64);
                        m.set(2, base + entry);
                        let mask = m.call(base + 0x5000800, &[])? as i32;
                        let code = ed.vertical(method, 0, h);
                        assert_eq!(
                            (
                                mask,
                                m.r32(p + 0x110)? as i32,
                                m.r32(p + 0x114)? as i32,
                                m.r32(p + 0x118)? as i32,
                                m.r32(p + 0x11c)? & 256 != 0
                            ),
                            (
                                code,
                                ed.cursor,
                                ed.anchor,
                                ed.alternate.unwrap_or(-1),
                                ed.horizontal
                            ),
                            "{text} {width} {dx} {method} {h} {c}/{b}"
                        );
                        vertical += 1;
                    }
                    if !method.contains("Page") {
                        break;
                    }
                }
            }
            // Supply identical break flags to both paths. The player computes
            // word membership and filters punctuation independently.
            let breaks = crysirror_text::font_face::utf16_word_boundaries(&ed.display.text);
            for (i, &br) in breaks.iter().enumerate() {
                m.w32(p + 0x8000 + 4 * i as u64, 1 | if br { 2 } else { 0 })?;
            }
            m.w64(p + 0x1d8, p + 0xd000)?;
            m.w64(p + 0x1f0, 256)?;
            m.set(7, p);
            m.set(6, p + 0xc000);
            let ptr = m.call(base + 0x1a3efa0, &[])?;
            let ranges = ed.display.ranges();
            assert_eq!(m.r32(p + 0xc000)? as usize, ranges.len());
            for (k, range) in ranges.iter().enumerate() {
                let r = ptr + 8 * k as u64;
                assert_eq!([m.r32(r)? as i32, m.r32(r + 4)? as i32], *range);
            }
            for (snap, enabled) in [(0, false), (0, true), (1, true)] {
                for (c, b) in [(1, 5), (5, 1), (0, 0)] {
                    ed.cursor = c;
                    ed.anchor = b;
                    ed.snap = snap;
                    ed.begin_drag(enabled);
                    m.w32(p + 0x110, c as u32)?;
                    m.w32(p + 0x114, b as u32)?;
                    m.w32(p + 0x128, snap as u32)?;
                    m.set(7, p);
                    m.set(6, enabled as u64);
                    m.call(base + 0x1a43390, &[])?;
                    for i in (0..=n).chain((0..n).rev()) {
                        let data = ed.display.generated.as_ref().unwrap();
                        let point = data.position(i as i32, false);
                        let index = data.hit(point, false);
                        m.w32(p + 0xc000, point.x.to_bits())?;
                        m.w32(p + 0xc004, point.y.to_bits())?;
                        m.set(7, p);
                        m.set(6, p + 0xc000);
                        let mask = m.call(base + 0x1a43790, &[])? as i32;
                        let code = ed.drag_to(index);
                        assert_eq!(
                            (mask, m.r32(p + 0x110)? as i32, m.r32(p + 0x114)? as i32),
                            (code, ed.cursor, ed.anchor),
                            "{text} {width} {dx} drag {enabled} {snap} {c}/{b} at {i} index {index}"
                        );
                        drags += 1;
                    }
                }
            }
            if dx != 1 {
                continue;
            }
            for (method, entry) in [
                ("MoveGraphicalLineStart", 0x1a42910),
                ("MoveGraphicalLineEnd", 0x1a429d0),
                ("SelectGraphicalLineStart", 0x1a415f0),
                ("SelectGraphicalLineEnd", 0x1a416a0),
                ("ExpandSelectGraphicalLineStart", 0x1a43250),
                ("ExpandSelectGraphicalLineEnd", 0x1a432f0),
                ("DeleteLineBack", 0x1a37010),
            ] {
                for (c, b) in (0..=n as i32).map(|i| (i, i)).chain([(1, 5), (5, 1)]) {
                    ed.text = text.encode_utf16().collect();
                    ed.cursor = c;
                    ed.anchor = b;
                    ed.alternate = Some(3);
                    ed.horizontal = true;
                    m.w32(p + 0x110, c as u32)?;
                    m.w32(p + 0x114, b as u32)?;
                    m.w32(p + 0x118, 3)?;
                    m.w32(p + 0x11c, 256)?;
                    m.w32(p + 0x12c, u32::MAX)?;
                    m.w32(p + 0x140, (n as u32) << 5 | 2)?;
                    m.write(
                        p + 0x142,
                        &text
                            .encode_utf16()
                            .flat_map(u16::to_le_bytes)
                            .collect::<Vec<_>>(),
                    )?;
                    m.set(7, p);
                    let mask = m.call(base + entry, &[])? as i32;
                    let code = if method == "DeleteLineBack" {
                        ed.erase_line_back()?
                    } else {
                        ed.graphical(method)
                    };
                    assert_eq!(
                        (
                            mask,
                            m.r32(p + 0x110)? as i32,
                            m.r32(p + 0x114)? as i32,
                            m.r32(p + 0x118)? as i32,
                            m.r32(p + 0x11c)? & 256 != 0
                        ),
                        (
                            code,
                            ed.cursor,
                            ed.anchor,
                            ed.alternate.unwrap_or(-1),
                            ed.horizontal
                        ),
                        "{text} width={width} {method} {c}/{b}"
                    );
                    let size = (m.r32(p + 0x140)? & 0x7fff) >> 5;
                    let units = (0..size)
                        .map(|i| m.r32(p + 0x142 + 2 * u64::from(i)).unwrap() as u16)
                        .collect::<Vec<_>>();
                    assert_eq!(units, ed.text);
                    motions += 1;
                }
            }
        }
    }
    eprintln!(
        "TextCore native mesh: {layouts} layouts, {motions} wrapped edits, {pointer_checks} pointer actions, {highlights} highlights, {vertical} vertical actions, {drags} drag steps, {link_hits} link hits"
    );
    Ok(())
}
