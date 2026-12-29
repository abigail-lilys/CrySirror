// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! The SVG subset of the Anti-Grain Geometry 2.3 SVG viewer
//! (`agg::svg::parser` / `path_renderer` / `path_tokenizer`), as used by
//! KiriKiri's layerExAgg: `title`, `g`, `path`, `rect`, `line`, `polyline`
//! and `polygon`; presentation attributes (also inside `style`) for solid
//! fill/stroke colours, opacity, width, caps, joins and miter limit; and
//! `transform` lists. Fills use the non-zero rule after every sub-path is
//! given the same orientation (`arrange_orientations`), so overlapping
//! sub-paths never cut holes. Elliptical arcs (`A`) are rejected as in 2.3.
//! Error texts follow the original exceptions.
//!
//! Written from the AGG 2.x SVG viewer sources (reading only; ghaerr/agg-2.6
//! c4f36b4432142f22c0bf82c6fbdb41567a236be2 minus the later circle, ellipse,
//! fill-rule and arc additions).
use crate::vector::PathCommand as C;
use anyhow::{Result, anyhow, bail};
use crysirror_core::vector_scene::{VectorBrush, VectorLineCap, VectorLineJoin, VectorNode, VectorStroke};

type Affine = [f64; 6];
const IDENTITY: Affine = [1., 0., 0., 1., 0., 0.];
/// Apply `a` then `b` (AGG `a *= b`).
fn mul(a: Affine, b: Affine) -> Affine {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}
#[derive(Clone, Copy, Debug)]
struct Attr {
    fill: [u8; 4],
    stroke: [u8; 4],
    fill_flag: bool,
    stroke_flag: bool,
    width: f64,
    cap: VectorLineCap,
    join: VectorLineJoin,
    miter: f64,
    transform: Affine,
}
impl Default for Attr {
    fn default() -> Self {
        Self {
            fill: [0, 0, 0, 255],
            stroke: [0, 0, 0, 255],
            fill_flag: true,
            stroke_flag: false,
            width: 1.,
            cap: VectorLineCap::Butt,
            join: VectorLineJoin::MiterClip,
            miter: 4.,
            transform: IDENTITY,
        }
    }
}
/// One parsed path with its attributes.
#[derive(Clone, Debug)]
pub struct AggSvgPath {
    pub commands: Vec<C>,
    attr: Attr,
}
/// A parsed document: paths in document order and the bounding rectangle
/// (x1, y1, x2, y2) of all transformed paths; (1, 1, 0, 0) when empty.
#[derive(Clone, Debug)]
pub struct AggSvg {
    pub paths: Vec<AggSvgPath>,
    pub bounds: [f64; 4],
}

struct Tokenizer<'a> {
    s: &'a [u8],
    i: usize,
    command: u8,
    number: f64,
}
impl<'a> Tokenizer<'a> {
    fn new(s: &'a str) -> Self {
        Self { s: s.as_bytes(), i: 0, command: 0, number: 0. }
    }
    fn is_command(c: u8) -> bool {
        b"+-MmZzLlHhVvCcSsQqTtAaFfPp".contains(&c)
    }
    fn is_numeric(c: u8) -> bool {
        b".Ee0123456789".contains(&c)
    }
    fn is_separator(c: u8) -> bool {
        b" ,\t\n\r".contains(&c)
    }
    fn peek(&self) -> u8 {
        self.s.get(self.i).copied().unwrap_or(0)
    }
    fn next(&mut self) -> Result<bool> {
        while self.peek() != 0 && !Self::is_command(self.peek()) && !Self::is_numeric(self.peek()) {
            if !Self::is_separator(self.peek()) {
                bail!("path_tokenizer::next : Invalid Character {}", self.peek() as char);
            }
            self.i += 1;
        }
        if self.peek() == 0 {
            return Ok(false);
        }
        if Self::is_command(self.peek()) {
            if self.peek() == b'-' || self.peek() == b'+' {
                return Ok(self.number());
            }
            self.command = self.peek();
            self.i += 1;
            while self.peek() != 0 && Self::is_separator(self.peek()) {
                self.i += 1;
            }
            if self.peek() == 0 {
                return Ok(true);
            }
        }
        Ok(self.number())
    }
    fn next_for(&mut self, cmd: u8) -> Result<f64> {
        if !self.next()? {
            bail!("parse_path: Unexpected end of path");
        }
        if self.command != cmd {
            bail!("parse_path: Command {}: bad or missing parameters", cmd as char);
        }
        Ok(self.number)
    }
    fn number(&mut self) -> bool {
        let start = self.i;
        while self.i - start < 255 && matches!(self.peek(), b'-' | b'+') {
            self.i += 1;
        }
        while self.i - start < 255 && Self::is_numeric(self.peek()) {
            self.i += 1;
        }
        self.number = atof(std::str::from_utf8(&self.s[start..self.i]).unwrap_or(""));
        true
    }
}
/// C `atof`: the longest numeric prefix after leading spaces, else 0.
fn atof(s: &str) -> f64 {
    let s = s.trim_start();
    let b = s.as_bytes();
    let mut end = 0;
    let mut best = 0.;
    while end < b.len() && (b[end].is_ascii_digit() || b"+-.eE".contains(&b[end])) {
        end += 1;
        if let Ok(v) = s[..end].parse::<f64>() {
            best = v;
        }
    }
    best
}

#[derive(Default)]
struct Storage {
    commands: Vec<C>,
    last: Option<[f64; 2]>,
    start: [f64; 2],
    /// Previous control point for smooth curves, with its kind (3 or 4).
    control: Option<([f64; 2], u8)>,
}
impl Storage {
    fn p(v: [f64; 2]) -> [f32; 2] {
        [v[0] as f32, v[1] as f32]
    }
    fn rel(&self, x: f64, y: f64, rel: bool) -> [f64; 2] {
        let base = if rel { self.last.unwrap_or([0., 0.]) } else { [0., 0.] };
        [x + base[0], y + base[1]]
    }
    fn move_to(&mut self, p: [f64; 2]) {
        self.commands.push(C::Move { to: Self::p(p) });
        self.last = Some(p);
        self.start = p;
        self.control = None;
    }
    fn line_to(&mut self, p: [f64; 2]) {
        if self.last.is_none() {
            return self.move_to(p);
        }
        self.commands.push(C::Line { to: Self::p(p) });
        self.last = Some(p);
        self.control = None;
    }
    fn reflect(&self, kind: u8) -> [f64; 2] {
        let cur = self.last.unwrap_or([0., 0.]);
        match self.control {
            Some((c, k)) if k == kind => [2. * cur[0] - c[0], 2. * cur[1] - c[1]],
            _ => cur,
        }
    }
    fn quad(&mut self, c: [f64; 2], p: [f64; 2]) {
        if self.last.is_none() {
            self.move_to(c);
        }
        self.commands.push(C::Quad { control: Self::p(c), to: Self::p(p) });
        self.last = Some(p);
        self.control = Some((c, 3));
    }
    fn cubic(&mut self, c1: [f64; 2], c2: [f64; 2], p: [f64; 2]) {
        if self.last.is_none() {
            self.move_to(c1);
        }
        self.commands.push(C::Cubic { control1: Self::p(c1), control2: Self::p(c2), to: Self::p(p) });
        self.last = Some(p);
        self.control = Some((c2, 4));
    }
    fn close(&mut self) {
        if self.last.is_some() && !matches!(self.commands.last(), Some(C::Close) | None) {
            self.commands.push(C::Close);
            self.last = Some(self.start);
        }
        self.control = None;
    }
}
fn parse_path_data(d: &str, st: &mut Storage) -> Result<()> {
    let mut tok = Tokenizer::new(d);
    while tok.next()? {
        let cmd = tok.command;
        let rel = cmd.is_ascii_lowercase();
        let first = tok.number;
        match cmd {
            b'M' | b'm' => {
                let y = tok.next_for(cmd)?;
                st.move_to(st.rel(first, y, rel));
            }
            b'L' | b'l' => {
                let y = tok.next_for(cmd)?;
                st.line_to(st.rel(first, y, rel));
            }
            b'H' | b'h' => {
                if let Some([x, y]) = st.last {
                    st.line_to([if rel { x + first } else { first }, y]);
                }
            }
            b'V' | b'v' => {
                if let Some([x, y]) = st.last {
                    st.line_to([x, if rel { y + first } else { first }]);
                }
            }
            b'Q' | b'q' => {
                let a = [first, tok.next_for(cmd)?, tok.next_for(cmd)?, tok.next_for(cmd)?];
                let c = st.rel(a[0], a[1], rel);
                let p = st.rel(a[2], a[3], rel);
                st.quad(c, p);
            }
            b'T' | b't' => {
                let y = tok.next_for(cmd)?;
                let c = st.reflect(3);
                let p = st.rel(first, y, rel);
                st.quad(c, p);
            }
            b'C' | b'c' => {
                let mut a = [first, 0., 0., 0., 0., 0.];
                for v in a.iter_mut().skip(1) {
                    *v = tok.next_for(cmd)?;
                }
                let (c1, c2, p) = (st.rel(a[0], a[1], rel), st.rel(a[2], a[3], rel), st.rel(a[4], a[5], rel));
                st.cubic(c1, c2, p);
            }
            b'S' | b's' => {
                let a = [first, tok.next_for(cmd)?, tok.next_for(cmd)?, tok.next_for(cmd)?];
                let c1 = st.reflect(4);
                let (c2, p) = (st.rel(a[0], a[1], rel), st.rel(a[2], a[3], rel));
                st.cubic(c1, c2, p);
            }
            b'A' | b'a' => bail!("parse_path: Command A: NOT IMPLEMENTED YET"),
            b'Z' | b'z' => st.close(),
            other => bail!("parse_path: Invalid Command {}", other as char),
        }
        if st.commands.len() > 1_000_000 {
            bail!("SVG path command budget");
        }
    }
    Ok(())
}

fn parse_color(s: &str) -> Result<[u8; 4]> {
    let s = s.trim_start_matches(' ');
    if let Some(hex) = s.strip_prefix('#') {
        // sscanf("%x"): the leading hex digits, then rgb8_packed.
        let digits: String = hex.chars().take_while(char::is_ascii_hexdigit).collect();
        let c = u32::from_str_radix(&digits, 16).unwrap_or(0);
        return Ok([(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]);
    }
    let valid = s.len() < 22 && s.bytes().all(|b| b.is_ascii_lowercase()) && s != "transparent";
    match valid.then(|| crate::css_color::parse(s)).flatten() {
        Some([r, g, b, _]) => Ok([r, g, b, 255]),
        None => Err(anyhow!("parse_color: Invalid color name '{s}'")),
    }
}
fn opacity(c: &mut [u8; 4], v: f64) {
    c[3] = (v.clamp(0., 1.) * 255. + 0.5) as u8;
}
fn transform_args(s: &str, max: usize) -> Result<(Vec<f64>, usize)> {
    let open = s.find('(').ok_or_else(|| anyhow!("parse_transform_args: Invalid syntax"))?;
    let close = open + s[open..].find(')').ok_or_else(|| anyhow!("parse_transform_args: Invalid syntax"))?;
    let b = s.as_bytes();
    let numeric = |c: u8| b"0123456789+-.eE".contains(&c);
    let (mut args, mut i) = (vec![], open);
    while i < close {
        if numeric(b[i]) {
            if args.len() >= max {
                bail!("parse_transform_args: Too many arguments");
            }
            args.push(atof(&s[i..close]));
            while i < close && numeric(b[i]) {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    Ok((args, close))
}
fn parse_transform(s: &str, t: &mut Affine) -> Result<()> {
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        let c = rest.as_bytes()[0];
        if !c.is_ascii_lowercase() {
            i += 1;
            continue;
        }
        let m: Option<(Affine, usize)> = if rest.starts_with("matrix") {
            let (a, n) = transform_args(rest, 6)?;
            if a.len() != 6 {
                bail!("parse_matrix: Invalid number of arguments");
            }
            Some(([a[0], a[1], a[2], a[3], a[4], a[5]], n))
        } else if rest.starts_with("translate") {
            let (a, n) = transform_args(rest, 2)?;
            let (x, y) = (a.first().copied().unwrap_or(0.), if a.len() == 1 { 0. } else { a.get(1).copied().unwrap_or(0.) });
            Some(([1., 0., 0., 1., x, y], n))
        } else if rest.starts_with("rotate") {
            let (a, n) = transform_args(rest, 3)?;
            let r = |deg: f64| {
                let (s, c) = deg.to_radians().sin_cos();
                [c, s, -s, c, 0., 0.]
            };
            match a.len() {
                1 => Some((r(a[0]), n)),
                3 => Some((mul(mul([1., 0., 0., 1., -a[1], -a[2]], r(a[0])), [1., 0., 0., 1., a[1], a[2]]), n)),
                _ => bail!("parse_rotate: Invalid number of arguments"),
            }
        } else if rest.starts_with("scale") {
            let (a, n) = transform_args(rest, 2)?;
            let x = a.first().copied().unwrap_or(0.);
            let y = if a.len() == 1 { x } else { a.get(1).copied().unwrap_or(0.) };
            Some(([x, 0., 0., y, 0., 0.], n))
        } else if rest.starts_with("skewX") || rest.starts_with("skewY") {
            let (a, n) = transform_args(rest, 1)?;
            let k = a.first().copied().unwrap_or(0.).to_radians().tan();
            Some((if rest.starts_with("skewX") { [1., 0., k, 1., 0., 0.] } else { [1., k, 0., 1., 0., 0.] }, n))
        } else {
            None
        };
        match m {
            // premultiply: the new transform applies before the existing one.
            Some((m, n)) => {
                *t = mul(m, *t);
                i += n.max(1);
            }
            None => i += 1,
        }
    }
    Ok(())
}
/// parser::parse_attr(name, value); false when the name is not an attribute.
fn parse_attr(name: &str, value: &str, a: &mut Attr) -> Result<bool> {
    match name {
        "style" => parse_style(value, a)?,
        "fill" => {
            if value == "none" {
                a.fill_flag = false;
            } else {
                a.fill = parse_color(value)?;
                a.fill_flag = true;
            }
        }
        "fill-opacity" => opacity(&mut a.fill, atof(value)),
        "stroke" => {
            if value == "none" {
                a.stroke_flag = false;
            } else {
                a.stroke = parse_color(value)?;
                a.stroke_flag = true;
            }
        }
        "stroke-width" => a.width = atof(value),
        "stroke-linecap" => match value {
            "butt" => a.cap = VectorLineCap::Butt,
            "round" => a.cap = VectorLineCap::Round,
            "square" => a.cap = VectorLineCap::Square,
            _ => {}
        },
        "stroke-linejoin" => match value {
            "miter" => a.join = VectorLineJoin::MiterClip,
            "round" => a.join = VectorLineJoin::Round,
            "bevel" => a.join = VectorLineJoin::Bevel,
            _ => {}
        },
        "stroke-miterlimit" => a.miter = atof(value),
        "stroke-opacity" => opacity(&mut a.stroke, atof(value)),
        "transform" => parse_transform(value, &mut a.transform)?,
        _ => return Ok(false),
    }
    Ok(true)
}
fn parse_style(s: &str, a: &mut Attr) -> Result<()> {
    for item in s.split(';') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let (name, value) = item.split_once(':').unwrap_or((item, ""));
        parse_attr(name.trim(), value.trim_start(), a)?;
    }
    Ok(())
}

struct Parser {
    stack: Vec<Attr>,
    paths: Vec<AggSvgPath>,
    in_path: bool,
}
impl Parser {
    fn cur(&mut self) -> &mut Attr {
        self.stack.last_mut().expect("attribute stack")
    }
    fn push(&mut self) {
        let top = self.stack.last().copied().unwrap_or_default();
        self.stack.push(top);
    }
    /// begin_path .. end_path around `f`, which fills the storage.
    fn path(&mut self, f: impl FnOnce(&mut Self, &mut Storage) -> Result<()>) -> Result<()> {
        self.push();
        let mut st = Storage::default();
        f(self, &mut st)?;
        let attr = self.stack.pop().expect("attribute stack");
        self.paths.push(AggSvgPath { commands: st.commands, attr });
        if self.paths.len() > 65_536 {
            bail!("SVG path budget");
        }
        Ok(())
    }
    fn element(&mut self, node: roxmltree::Node) -> Result<()> {
        let name = node.tag_name().name();
        let attrs: Vec<(String, String)> = node.attributes().map(|a| (a.name().to_string(), a.value().to_string())).collect();
        let mut popped = false;
        match name {
            "g" => {
                self.push();
                for (k, v) in &attrs {
                    parse_attr(k, v, self.cur())?;
                }
                popped = true;
            }
            "path" => {
                if self.in_path {
                    bail!("start_element: Nested path");
                }
                self.path(|p, st| {
                    for (k, v) in &attrs {
                        if k == "d" {
                            parse_path_data(v, st)?;
                        } else {
                            parse_attr(k, v, p.cur())?;
                        }
                    }
                    Ok(())
                })?;
                self.in_path = true;
            }
            "rect" => self.path(|p, st| {
                let (mut x, mut y, mut w, mut h) = (0., 0., 0., 0.);
                for (k, v) in &attrs {
                    if !parse_attr(k, v, p.cur())? {
                        match k.as_str() {
                            "x" => x = atof(v),
                            "y" => y = atof(v),
                            "width" => w = atof(v),
                            "height" => h = atof(v),
                            _ => {}
                        }
                    }
                }
                if w != 0. && h != 0. {
                    if w < 0. {
                        bail!("parse_rect: Invalid width: {w:.6}");
                    }
                    if h < 0. {
                        bail!("parse_rect: Invalid height: {h:.6}");
                    }
                    st.move_to([x, y]);
                    st.line_to([x + w, y]);
                    st.line_to([x + w, y + h]);
                    st.line_to([x, y + h]);
                    st.close();
                }
                Ok(())
            })?,
            "line" => self.path(|p, st| {
                let mut c = [0.; 4];
                for (k, v) in &attrs {
                    if !parse_attr(k, v, p.cur())? {
                        match k.as_str() {
                            "x1" => c[0] = atof(v),
                            "y1" => c[1] = atof(v),
                            "x2" => c[2] = atof(v),
                            "y2" => c[3] = atof(v),
                            _ => {}
                        }
                    }
                }
                st.move_to([c[0], c[1]]);
                st.line_to([c[2], c[3]]);
                Ok(())
            })?,
            "polyline" | "polygon" => {
                let close = name == "polygon";
                self.path(|p, st| {
                    for (k, v) in &attrs {
                        if !parse_attr(k, v, p.cur())? && k == "points" {
                            let mut tok = Tokenizer::new(v);
                            if !tok.next()? {
                                bail!("parse_poly: Too few coordinates");
                            }
                            let x = tok.number;
                            if !tok.next()? {
                                bail!("parse_poly: Too few coordinates");
                            }
                            st.move_to([x, tok.number]);
                            while tok.next()? {
                                let x = tok.number;
                                if !tok.next()? {
                                    bail!("parse_poly: Odd number of coordinates");
                                }
                                st.line_to([x, tok.number]);
                            }
                        }
                    }
                    if close {
                        st.close();
                    }
                    Ok(())
                })?
            }
            _ => {}
        }
        for child in node.children().filter(roxmltree::Node::is_element) {
            self.element(child)?;
        }
        if popped {
            self.stack.pop();
        }
        if name == "path" {
            self.in_path = false;
        }
        Ok(())
    }
}
fn signed_area(points: &[[f32; 2]]) -> f64 {
    let n = points.len();
    (0..n)
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % n]);
            f64::from(a[0]) * f64::from(b[1]) - f64::from(b[0]) * f64::from(a[1])
        })
        .sum()
}
/// Reverse one sub-path (move first), keeping a trailing close.
fn reverse(sub: &[C]) -> Vec<C> {
    let closed = matches!(sub.last(), Some(C::Close));
    let body = if closed { &sub[..sub.len() - 1] } else { sub };
    let ends: Vec<[f32; 2]> = body
        .iter()
        .filter_map(|c| match c {
            C::Move { to } | C::Line { to } | C::Quad { to, .. } | C::Cubic { to, .. } => Some(*to),
            _ => None,
        })
        .collect();
    let Some(last) = ends.last() else { return sub.to_vec() };
    let mut out = vec![C::Move { to: *last }];
    for i in (1..body.len()).rev() {
        let to = ends[i - 1];
        out.push(match &body[i] {
            C::Quad { control, .. } => C::Quad { control: *control, to },
            C::Cubic { control1, control2, .. } => C::Cubic { control1: *control2, control2: *control1, to },
            _ => C::Line { to },
        });
    }
    if closed {
        out.push(C::Close);
    }
    out
}
/// arrange_orientations_all_paths: one orientation for every sub-path.
fn arrange(commands: &[C]) -> Vec<C> {
    let mut out = vec![];
    let mut start = 0;
    for i in 1..=commands.len() {
        if i == commands.len() || matches!(commands[i], C::Move { .. }) {
            let sub = &commands[start..i];
            let pts: Vec<[f32; 2]> = sub
                .iter()
                .flat_map(|c| match c {
                    C::Move { to } | C::Line { to } => vec![*to],
                    C::Quad { control, to } => vec![*control, *to],
                    C::Cubic { control1, control2, to } => vec![*control1, *control2, *to],
                    _ => vec![],
                })
                .collect();
            if signed_area(&pts) < 0. {
                out.extend(reverse(sub));
            } else {
                out.extend_from_slice(sub);
            }
            start = i;
        }
    }
    out
}
fn f32x6(m: Affine) -> [f32; 6] {
    m.map(|v| v as f32)
}

impl AggSvg {
    pub fn parse(text: &str) -> Result<Self> {
        let doc = roxmltree::Document::parse_with_options(text, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() })
            .map_err(|e| anyhow!("{e}"))?;
        let mut p = Parser { stack: vec![Attr::default()], paths: vec![], in_path: false };
        p.element(doc.root_element())?;
        let mut paths = p.paths;
        for path in &mut paths {
            path.commands = arrange(&path.commands);
        }
        let mut bounds: Option<[f64; 4]> = None;
        for path in &paths {
            if path.commands.is_empty() {
                continue;
            }
            let [x, y, w, h] = crate::vector_geometry::fill_bounds(&path.commands, f32x6(path.attr.transform))?;
            let b = [f64::from(x), f64::from(y), f64::from(x + w), f64::from(y + h)];
            bounds = Some(bounds.map_or(b, |o| [o[0].min(b[0]), o[1].min(b[1]), o[2].max(b[2]), o[3].max(b[3])]));
        }
        Ok(Self { paths, bounds: bounds.unwrap_or([1., 1., 0., 0.]) })
    }
    /// Scene nodes for drawing under `m` (applied after each path's own
    /// transform): fill then stroke per path, in document order.
    pub fn nodes(&self, m: Affine) -> Vec<VectorNode> {
        let mut out = vec![];
        for path in &self.paths {
            if path.commands.is_empty() {
                continue;
            }
            let a = path.attr;
            let transform = f32x6(mul(a.transform, m));
            if a.fill_flag {
                out.push(VectorNode::Path {
                    commands: path.commands.clone(),
                    transform,
                    fill: Some(VectorBrush::Solid { color: a.fill }),
                    stroke: None,
                    even_odd: false,
                    anti_alias: true,
                });
            }
            if a.stroke_flag && a.width > 0. {
                out.push(VectorNode::Path {
                    commands: path.commands.clone(),
                    transform,
                    fill: None,
                    stroke: Some(VectorStroke {
                        brush: VectorBrush::Solid { color: a.stroke },
                        width: a.width as f32,
                        cap: a.cap,
                        join: a.join,
                        miter_limit: (a.miter as f32).max(1.),
                        dash: vec![],
                        dash_offset: 0.,
                        start_cap: None,
                        end_cap: None,
                        inset: false, outset: false, side: 0, compound: vec![],
                        min_device_width: 0.,
                    }),
                    even_odd: false,
                    anti_alias: true,
                });
            }
        }
        out
    }
}
/// Rotation (degrees), scale and translation about a centre, as layerExAgg
/// composes them: translate(-c) · scale · rotate · translate(c + offset).
pub fn centred_transform(center: [f64; 2], scale: f64, degrees: f64, offset: [f64; 2]) -> [f64; 6] {
    let (s, c) = degrees.to_radians().sin_cos();
    let m = mul([1., 0., 0., 1., -center[0], -center[1]], [scale, 0., 0., scale, 0., 0.]);
    let m = mul(m, [c, s, -s, c, 0., 0.]);
    mul(m, [1., 0., 0., 1., center[0] + offset[0], center[1] + offset[1]])
}
/// Compose two transforms: `first` then `second`.
pub fn then(first: [f64; 6], second: [f64; 6]) -> [f64; 6] {
    mul(first, second)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn agg_subset_parses_shapes_styles_and_reports_original_errors() {
        let svg = AggSvg::parse(
            r##"<svg><g style="fill:#ff0000;stroke:blue" transform="translate(10,0)">
              <rect x="0" y="0" width="4" height="2"/>
              <path d="M0 0 L4 0 L4 4z m1 1 h2 v2 z" fill="none" stroke-width="2"/>
              <polygon points="0,0 1,0 1,1"/></g><title>t</title></svg>"##,
        )
        .unwrap();
        assert_eq!(svg.paths.len(), 3);
        assert_eq!(svg.paths[0].attr.fill, [255, 0, 0, 255]);
        assert!(svg.paths[1].attr.stroke_flag && !svg.paths[1].attr.fill_flag);
        assert_eq!(svg.bounds, [10., 0., 14., 4.]);
        let err = |s: &str| AggSvg::parse(s).unwrap_err().to_string();
        assert_eq!(err(r#"<svg><path d="M0 0 A1 1 0 0 1 2 2"/></svg>"#), "parse_path: Command A: NOT IMPLEMENTED YET");
        assert_eq!(err(r#"<svg><path d="M0 0"><path d="M1 1"/></path></svg>"#), "start_element: Nested path");
        assert_eq!(err(r#"<svg><polyline points="1 2 3"/></svg>"#), "parse_poly: Odd number of coordinates");
        assert_eq!(err(r#"<svg><rect width="-1" height="2"/></svg>"#), "parse_rect: Invalid width: -1.000000");
        assert_eq!(err(r#"<svg><rect fill="Red" width="1" height="2"/></svg>"#), "parse_color: Invalid color name 'Red'");
        // Circles are later additions to the viewer and are ignored.
        assert!(AggSvg::parse(r#"<svg><circle r="3"/></svg>"#).unwrap().paths.is_empty());
        // Every sub-path gets one orientation, so a nested square fills.
        let holes = AggSvg::parse(r#"<svg><path d="M0 0 L4 0 L4 4 L0 4 Z M1 1 L1 3 L3 3 L3 1 Z"/></svg>"#).unwrap();
        let base = crate::ImageSurface::filled(4, 4, [0; 4]).unwrap();
        let out = crate::vector_scene::draw_onto(&base, &holes.nodes(IDENTITY), &Default::default(), &|| Ok(())).unwrap();
        assert_eq!(&out.rgba[(2 * 4 + 2) * 4..(2 * 4 + 2) * 4 + 4], &[0, 0, 0, 255]);
    }
}
