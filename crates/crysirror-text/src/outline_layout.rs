// SPDX-License-Identifier: MPL-2.0
//! Horizontal vector type layout. Breaks are chosen at shaped cluster
//! boundaries. Re-shape final lines for ligatures and contextual forms.
use anyhow::{Result, ensure};
use crysirror_core::{
    service::{FontLibrary, ShapeRequest},
    vector_scene::PathCommand as C,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrap {
    None,
    Character,
    Word,
    Smart,
    Ellipsis,
}

pub struct Style {
    pub wrap: Wrap,
    pub width: f32,
    pub spacing: f32,
    pub line_spacing: f32,
    pub shear: f32,
    pub underline: bool,
    pub strikeout: bool,
}

#[derive(Default)]
pub struct Outlines {
    pub commands: Vec<C>,
    pub embolden: f32,
    pub lines: Vec<f32>,
    pub ends: Vec<usize>,
    pub ascent: f32,
    pub line_height: f32,
}

fn breaks(text: &str, clusters: &[(usize, f32)], style: &Style, dots: f32) -> Vec<String> {
    if clusters.is_empty() || style.wrap == Wrap::None {
        return vec![text.to_owned()];
    }
    let mut result = Vec::new();
    let mut start = 0;
    while start < clusters.len() {
        let mut width = 0.;
        let mut word = None;
        let mut i = start;
        let mut truncated = start;
        while i < clusters.len() {
            let (offset, advance) = clusters[i];
            let blank = text[offset..].starts_with(char::is_whitespace);
            if blank && i > start {
                word = Some(i);
            }
            width += advance;
            if width + dots <= style.width {
                truncated = i + 1;
            }
            if width > style.width {
                if style.wrap == Wrap::Ellipsis {
                    let end = clusters.get(truncated).map_or(text.len(), |c| c.0);
                    return vec![format!("{}...", text[..end].trim_end())];
                }
                if matches!(style.wrap, Wrap::Smart | Wrap::Word) {
                    if let Some(end) = word {
                        i = end;
                        break;
                    }
                    if style.wrap == Wrap::Word {
                        i += 1;
                        continue;
                    }
                }
                i = i.max(start + 1);
                break;
            }
            i += 1;
        }
        let end = clusters.get(i).map_or(text.len(), |c| c.0);
        result.push(text[clusters[start].0..end].to_owned());
        start = i;
        if matches!(style.wrap, Wrap::Word | Wrap::Smart) {
            while start < clusters.len()
                && text[clusters[start].0..].starts_with(char::is_whitespace)
            {
                start += 1;
            }
        }
    }
    result
}

pub fn layout(lib: &dyn FontLibrary, mut request: ShapeRequest, style: Style) -> Result<Outlines> {
    ensure!(
        request.text.len() <= 1 << 20
            && style.spacing.is_finite()
            && style.spacing >= 0.
            && style.line_spacing.is_finite()
            && style.shear.is_finite()
            && (style.wrap == Wrap::None || style.width.is_finite() && style.width > 0.),
        "invalid outline layout"
    );
    let mut run = Outlines::default();
    let text = std::mem::take(&mut request.text);
    let dots = if style.wrap == Wrap::Ellipsis {
        request.text = "...".into();
        lib.shape(&request)?
            .iter()
            .map(|g| g.x_advance)
            .sum::<f32>()
            * style.spacing
    } else {
        0.
    };
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let mut clusters = Vec::<(usize, f32)>::new();
        if style.wrap != Wrap::None && !raw.is_empty() {
            request.text = raw.into();
            let mut glyphs=lib.shape(&request)?;
            // Wrap in logical order, then shape each line in visual order.
            if request.direction==crysirror_core::service::ShapeDirection::RightToLeft {
                glyphs.reverse();
            }
            for glyph in glyphs {
                let pos = glyph.cluster as usize;
                ensure!(
                    pos < raw.len() && raw.is_char_boundary(pos),
                    "invalid shape cluster"
                );
                if let Some((at, advance)) = clusters.last_mut() {
                    ensure!(*at <= pos, "horizontal layout requires ordered clusters");
                    if *at == pos {
                        *advance += glyph.x_advance * style.spacing;
                        continue;
                    }
                }
                clusters.push((pos, glyph.x_advance * style.spacing));
            }
        }
        for line in breaks(raw, &clusters, &style, dots) {
            ensure!(run.lines.len() < 4096, "outline line limit");
            request.text = line;
            let mut shaped = lib.outline_text(&request)?;
            run.ascent = shaped.ascent;
            run.line_height = (run.ascent + shaped.descent + shaped.line_gap) * style.line_spacing;
            let dy = run.line_height * run.lines.len() as f32;
            let mut offsets = shaped.cluster_origins.into_iter().peekable();
            let mut dx = 0.;
            for (index, c) in shaped.commands.iter_mut().enumerate() {
                while offsets.peek().is_some_and(|p| p.0 == index) {
                    dx = offsets.next().unwrap().1 * (style.spacing - 1.);
                }
                let map = |p: &mut [f32; 2]| {
                    p[0] += dx - style.shear * p[1];
                    p[1] += dy;
                };
                match c {
                    C::Move { to } | C::Line { to } => map(to),
                    C::Quad { control, to } => {
                        map(control);
                        map(to);
                    }
                    C::Cubic {
                        control1,
                        control2,
                        to,
                    } => {
                        map(control1);
                        map(control2);
                        map(to);
                    }
                    C::Close => {}
                }
            }
            let width = shaped.advance * style.spacing;
            run.commands.append(&mut shaped.commands);
            let weight = (request.size / 16.).max(1.);
            for (enabled, y) in [
                (style.underline, dy + shaped.descent * 0.45),
                (style.strikeout, dy - run.ascent * 0.37),
            ] {
                if enabled && width > 0. {
                    run.commands.extend([
                        C::Move { to: [0., y] },
                        C::Line { to: [width, y] },
                        C::Line {
                            to: [width, y + weight],
                        },
                        C::Line {
                            to: [0., y + weight],
                        },
                        C::Close,
                    ]);
                }
            }
            ensure!(run.commands.len() <= 262144, "outline path budget");
            run.lines.push(width);
            run.ends.push(run.commands.len());
        }
    }
    Ok(run)
}

#[test]
fn word_character_and_ellipsis_keep_clusters() {
    let mut style = Style {
        wrap: Wrap::Smart,
        width: 3.,
        spacing: 1.,
        line_spacing: 1.,
        shear: 0.,
        underline: false,
        strikeout: false,
    };
    let text = "ff x日本語";
    let clusters = [(0, 2.), (2, 1.), (3, 1.), (4, 1.), (7, 1.), (10, 1.)];
    assert_eq!(breaks(text, &clusters, &style, 0.), ["ff", "x日本", "語"]);
    style.wrap = Wrap::Word;
    assert_eq!(breaks(text, &clusters, &style, 0.), ["ff", "x日本語"]);
    style.wrap = Wrap::Ellipsis;
    assert_eq!(breaks(text, &clusters, &style, 1.), ["ff..."]);
}
