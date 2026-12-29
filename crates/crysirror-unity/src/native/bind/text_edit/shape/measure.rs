// SPDX-License-Identifier: MPL-2.0
//! Plain TextCore measurement. The layout pass consumes shaped glyphs in
//! logical cluster order. Only mesh generation publishes vertex positions.
use super::*;
use crysirror_text::font_face::{FaceMetrics, utf16_line_boundaries};
use glam::Vec2;

#[derive(Default, Debug, PartialEq)]
struct Extent {
    width: i64,
    height: i64,
    rows: i32,
}

#[derive(Debug, PartialEq)]
pub(super) struct Row {
    pub start: usize,
    pub width: i64,
    pub top: i64,
}

#[derive(Default)]
struct Options {
    width: Option<i64>,
    tracking: i64,
    word: i64,
    leading: i64,
    paragraph: i64,
    first: i64,
    stride: i64,
    tab: i64,
}

impl Options {
    fn read(
        vm: &mut Runtime,
        settings: &Value,
        metrics: &FaceMetrics,
        selection: asset::Selection,
    ) -> R<Self> {
        let supported_style = if selection.alternate { 3 } else { 0 };
        let int = |name: &str| get_field(vm, settings, name)?.as_i32();
        if get_field(vm, settings, "bestFit")
            .ok()
            .map(|v| v.as_i32())
            .transpose()?
            .unwrap_or(0)
            != 0
            || int("overflow")? != 0
            || int("fontStyle")? & !supported_style != 0
        {
            return Err(host(
                "TextCore auto-sizing, ellipsis or unsupported synthetic text style",
            ));
        }
        let width = int("screenWidth")?;
        let wrap = match get_field(vm, settings, "wordWrapEnabled") {
            Ok(v) => v.as_i32()? != 0,
            Err(_) => match int("wordWrap")? {
                0 | 3 => true,  // WhiteSpace.Normal / PreWrap
                1 | 2 => false, // NoWrap / Pre
                _ => return Err(host("invalid TextCore white space mode")),
            },
        };
        let size = int("fontSize")?;
        let scale = size as f32 / metrics.point_size as f32;
        let spacing = |value: i32| (size as f32 / 64. * value as f32 * 0.01) as i64;
        let gap = |value: i32| ((i64::from(size) * i64::from(value) / 64) as f32 * 0.01) as i64;
        Ok(Self {
            width: (wrap && width != -1).then_some(width.into()),
            // Linux 6000.7 0x1a063c6: normalSpacingOffset uses the same
            // fontSize / 64 * offset * 0.01 fixed-point conversion.
            tracking: spacing(int("characterSpacing")?) + spacing(selection.spacing),
            word: spacing(int("wordSpacing")?),
            paragraph: gap(int("paragraphSpacing")?),
            leading: gap(get_field(vm, settings, "lineSpacing")
                .ok()
                .map(|v| v.as_i32())
                .transpose()?
                .unwrap_or(0)),
            first: (metrics.ascent * scale) as i64 - (metrics.descent * scale) as i64,
            stride: (metrics.line_height * scale) as i64,
            // 0x1a10ad1..0x1a10afa: scale tabWidth by tabMultiple.
            tab: (metrics.tab_width * scale * f32::from(selection.tab.unwrap_or(1))) as i64,
        })
    }

    // Linux 6000.7.0f1, 1a05b10. Width and height are signed 26.6 values
    // until MeasureText converts them to pixels at 1a3bf5d. Whitespace
    // contributes to advance but does not itself cause a wrap. A soft
    // break excludes trailing whitespace, paragraph end includes it.
    #[cfg(test)]
    fn layout(&self, display: &Display) -> Extent {
        self.flow(display, &mut Vec::new(), &mut Vec::new())
    }

    fn flow(&self, display: &Display, wraps: &mut Vec<u32>, rows: &mut Vec<Row>) -> Extent {
        rows.clear();
        wraps.clear();
        let mut extent = Extent::default();
        if display.text.is_empty() {
            return extent;
        }
        let mut advance = vec![None; display.text.len()];
        for g in &display.glyphs {
            let total = advance[g.logical as usize].get_or_insert(0i64);
            *total += (g.advance[0] * 64.).round() as i64;
        }
        let breaks = self.width.map(|_| {
            display.breaks.as_ref().map_or_else(
                || utf16_line_boundaries(&display.text),
                |b| b.lines(&display.text),
            )
        });
        let mut start = 0;
        let mut i = 0;
        loop {
            let mut pen = 0;
            let mut ink = 0;
            let mut checkpoint = None;
            let mut content = false;
            while i < display.text.len() {
                let unit = display.text[i];
                if matches!(unit, 10..=13 | 0x85 | 0x2028 | 0x2029) {
                    break;
                }
                let Some(dx) = advance[i] else {
                    i += 1;
                    continue;
                };
                if i > start && breaks.as_ref().is_some_and(|b| b[i]) {
                    checkpoint = Some((i, ink));
                }
                let space = char::from_u32(unit.into()).is_some_and(char::is_whitespace);
                let tab = unit == 9 && self.tab > 0;
                let next = if tab {
                    pen + self.tab - pen.rem_euclid(self.tab)
                } else {
                    pen + dx + if space { self.word } else { 0 }
                };
                if !space && content && self.width.is_some_and(|w| next > w) {
                    let (end, width) = checkpoint.unwrap_or((i, ink));
                    rows.push(Row {
                        start,
                        width,
                        top: extent.height,
                    });
                    extent.width = extent.width.max(width);
                    extent.rows += 1;
                    extent.height += self.stride + self.leading;
                    wraps.push(end as u32);
                    start = end;
                    i = end;
                    pen = 0;
                    ink = 0;
                    checkpoint = None;
                    content = false;
                    continue;
                }
                if !space {
                    content = true;
                    ink = next;
                }
                pen = next + if tab { 0 } else { self.tracking };
                i += 1;
            }
            // The final row retains trailing spaces but drops tracking
            // once when there was a non-whitespace cluster on the row.
            let width = if self.width == Some(0) {
                ink
            } else if content {
                pen - self.tracking
            } else {
                pen
            };
            rows.push(Row {
                start,
                width,
                top: extent.height,
            });
            extent.width = extent.width.max(width);
            extent.rows += 1;
            if i == display.text.len() {
                break;
            }
            extent.height += self.stride + self.leading + self.paragraph;
            if display.text[i] == 13 && display.text.get(i + 1) == Some(&10) {
                i += 1;
            }
            i += 1;
            start = i;
        }
        extent.height += self.first;
        extent
    }
}

pub(super) fn measure(
    vm: &mut Runtime,
    settings: &Value,
    display: &mut Display,
    metrics: Option<&FaceMetrics>,
) -> R<Vec2> {
    let Some(metrics) = metrics else {
        return Ok(Vec2::ZERO);
    };
    let mut opts = Options::read(vm, settings, metrics, display.selection)?;
    let minimum = get_field(vm, settings, "minContentMeasure")
        .ok()
        .map(|v| v.as_i32())
        .transpose()?
        .unwrap_or(0)
        != 0;
    if minimum && opts.width.is_some() {
        opts.width = Some(0);
    }
    let mut wraps = Vec::new();
    let mut rows = Vec::new();
    let mut extent = opts.flow(display, &mut wraps, &mut rows);
    if minimum && opts.width.is_some() && extent.width > 0 {
        opts.width = Some(extent.width);
        let wrapped = opts.flow(display, &mut wraps, &mut rows);
        extent.rows = wrapped.rows;
        extent.height = wrapped.height;
    }
    display.line_count = extent.rows;
    display.soft_wraps = wraps;
    display.rows = rows;
    display.spacing = [opts.tracking, opts.word, opts.tab];
    Ok(Vec2::new(extent.width as f32, extent.height as f32) / 64.)
}

impl Display {
    // Linux 6000.7 1a3c290: visit the player's logical-to-visual
    // index vector, including repeated slots in a ligature. A new
    // visual line resets x, overflow abandons only this paragraph.
    pub(super) fn fitting_units(&self, width: i32) -> i32 {
        let mut count = 0;
        let mut x = 0f32;
        let mut overflow = false;
        let mut next = self.soft_wraps.iter().peekable();
        for (index, &unit) in self.text.iter().enumerate() {
            if next.next_if_eq(&&(index as u32)).is_some() {
                x = 0.;
            }
            if matches!(unit, 10..=13 | 0x85 | 0x2028 | 0x2029) {
                if !overflow && x <= width as f32 {
                    count += 1;
                }
                if !(unit == 13 && self.text.get(index + 1) == Some(&10)) {
                    x = 0.;
                    overflow = false;
                }
                continue;
            }
            if overflow {
                continue;
            }
            let Some(g) = self.glyphs.get(self.glyph_index(index as i32) as usize) else {
                continue;
            };
            let [tracking, word, tab] = self.spacing;
            let step = if unit == 9 && tab > 0 {
                tab - (x as i64).rem_euclid(tab)
            } else {
                (g.advance[0] * 64.).round() as i64
                    + tracking
                    + if char::from_u32(unit.into()).is_some_and(char::is_whitespace) {
                        word
                    } else {
                        0
                    }
            };
            x += step as f32;
            overflow = x > width as f32;
            if !overflow {
                count += 1;
            }
        }
        count
    }
}

pub(super) fn supported(vm: &mut Runtime, asm: usize, settings: &TypeHandle) -> Option<()> {
    use TypeSig::{ByRef, I, Void};
    let id = vm.find_method(asm, LIB, "MeasureText_Injected", 4).ok()?;
    let def = vm.assembly(asm).ok()?.method(id.token).ok()?;
    let input = def.signature.params.get(1)?.clone();
    let output = def.signature.params.get(3)?.clone();
    if !matches_static_icall(def, &[I, input.clone(), I, output.clone()], &Void) {
        return None;
    }
    let (ByRef(input), ByRef(output)) = (input, output) else {
        return None;
    };
    let ty = vm.signature_type(asm, &input, &[], &[]).ok()?;
    let result = vm.signature_type(asm, &output, &[], &[]).ok()?;
    (ty.assembly == settings.assembly
        && ty.token == settings.token
        && vm.type_name(&result).ok()? == "UnityEngine.Vector2")
        .then_some(())
}
#[cfg(test)]
pub(super) fn mono(text: &str) -> Display {
    let text: Vec<u16> = text.encode_utf16().collect();
    let glyphs = (0..text.len() as u32)
        .map(|logical| Utf16Glyph {
            logical,
            id: 1,
            advance: [10., 0.],
            offset: [0.; 2],
        })
        .collect();
    Display {
        text,
        glyphs,
        ..Display::default()
    }
}
#[cfg(test)]
pub(super) fn test_rows(d: &mut Display, width: i64) {
    let mut rows = Vec::new();
    plain(Some(width)).flow(d, &mut Vec::new(), &mut rows);
    d.rows = rows;
}
#[cfg(test)]
fn plain(width: Option<i64>) -> Options {
    Options {
        first: 1280,
        stride: 1472,
        width,
        tab: 2560,
        ..Default::default()
    }
}
#[test]
fn textcore_wraps_glyph_clusters_and_counts_empty_paragraphs() {
    let opts = plain(Some(30 * 64));
    for (text, width, rows) in [
        ("abc def", 30, 2),
        ("a  b c", 30, 2),
        ("abc   ", 60, 1),
        ("x\r\n\n", 10, 3),
        ("x\tb", 10, 2),
        ("東京です", 30, 2),
    ] {
        assert_eq!(
            opts.layout(&mono(text)),
            Extent {
                width: width * 64,
                rows,
                height: 1280 + 1472 * i64::from(rows - 1)
            },
            "{text:?}"
        );
    }
    let mut ligature = mono("ffiA");
    ligature.glyphs[0].advance[0] = 35.;
    ligature.glyphs.drain(1..3);
    assert_eq!(
        opts.layout(&ligature),
        Extent {
            width: 35 * 64,
            rows: 2,
            height: 2752
        }
    );
    assert_eq!(opts.layout(&mono("")), Extent::default());
}

#[cfg(all(test, feature = "il2cpp-guest"))]
#[test]
#[ignore = "requires Linux x64 UnityPlayer.so 6000.7.0f1"]
fn original_textcore_measurement() -> Result<(), Box<dyn std::error::Error>> {
    use crysirror_guest_x64::{Files, Machine, Out, Stat};
    struct Empty;
    impl Files for Empty {
        fn read(&self, _: &str) -> Option<Arc<Vec<u8>>> {
            None
        }
        fn stat(&self, _: &str) -> Option<Stat> {
            None
        }
    }

    let mut m = Machine::new(Box::new(Empty), false)?;
    let base = 0x100000000;
    let player = std::fs::read(std::env::var("UNITY_TEXT_LINUX")?)?;
    assert!(player.starts_with(b"\x7fELF") && player.len() >= 0x1a44000);
    // Load only the text layout, vector move and constant pages. The
    // guest has no file access. Provision each temporary index vector
    // once in the test arena. Release on Machine drop.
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
    for off in [0xde2230, 0xde7ce0] {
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
    m.start()?;
    let p = m.alloc(0x10000)?;
    let mut compared = 0;
    for spaced in [false, true] {
        for (text, brk) in [
            ("abc def", &[0, 4, 7][..]),
            ("abcdef", &[0, 6]),
            ("a  b c", &[0, 3, 5, 6]),
            ("abc   ", &[0, 6]),
            ("    ", &[0, 4]),
            ("  abc def", &[0, 2, 6, 9]),
        ] {
            for width in [-1, 0, 8, 20, 30, 40, 60, 72] {
                let n = text.len() as u64;
                m.write(p, &[0; 0x10000])?;
                let par = p + 0x500;
                let glyphs = p + 0x1000;
                let font = p + 0x3000;
                let lines = p + 0x4000;
                let run = p + 0x6000;
                m.w32(p + 0x72, 1)?;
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
                m.w32(p + 0x228, u32::MAX)?;
                m.w32(p + 0x22c, (width >= 0) as u32)?;
                m.w32(p + 0x24c, 20 * 64)?;
                if spaced {
                    m.w32(p + 0x264, 64)?;
                    m.w32(p + 0x268, 128)?;
                    m.w32(p + 0x270, 64)?;
                }
                for (offset, val) in [
                    (0x60, 20f32),
                    (0x64, 1.),
                    (0x6c, 23.),
                    (0x70, 15.),
                    (0x80, -5.),
                ] {
                    m.w32(font + offset, val.to_bits())?;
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
                    m.w32(g + 0x5c, 10 * 64)?;
                }
                m.set(7, p);
                m.set(6, 0);
                m.call(base + 0x1a05b10, &[])?;
                let rows = m.r64(par + 0x50)?;
                m.set(7, p);
                assert_eq!(m.call(base + 0x1a3d360, &[])? as u32, rows as u32);
                let expected = Extent {
                    width: m.r32(p + 0x68)? as i64,
                    height: m.r32(p + 0x6c)? as i64,
                    rows: rows as i32,
                };
                let mut options = plain((width >= 0).then_some(i64::from(width) * 64));
                if spaced {
                    options.tracking = 12;
                    options.word = 25;
                    options.leading = 12;
                }
                assert_eq!(
                    options.layout(&mono(text)),
                    expected,
                    "{text:?} width={width} spaced={spaced}"
                );
                let mut d = mono(text);
                let mut wraps = Vec::new();
                options.flow(&d, &mut wraps, &mut Vec::new());
                d.soft_wraps = wraps;
                d.spacing = [options.tracking, options.word, options.tab];
                // Seed the per-paragraph glyph map with the supplied
                // monospaced synthetic run, including its terminal caret.
                m.w64(par + 0x108, p + 0x7000)?;
                m.w64(par + 0x118, n + 1)?;
                for limit in [-1, 0, 639, 640, 652, 1280, 1304, 1920, 2584, 4500] {
                    m.set(7, p);
                    m.set(6, limit as u64);
                    let fit = m.call(base + 0x1a3c290, &[])? as i32;
                    assert_eq!(
                        d.fitting_units(limit),
                        fit,
                        "{text:?} width={width} spacing={spaced} limit={limit}"
                    );
                }
                compared += 1;
            }
        }
    }
    eprintln!("TextCore native layout and line count: {compared} cases");
    Ok(())
}
