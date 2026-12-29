// SPDX-License-Identifier: MPL-2.0
//! TextLib produces glyph quads with unit UVs. The managed ProcessMeshInfos
//! resolves the asset, fills the atlas and mutates UV0 in the returned storage.
use super::*;
use crate::native::bind::text::make_struct;
use crysirror_text::font_face::{FaceMetrics, GlyphMetrics};

mod hit;
mod links;
pub(super) use links::{Link, install_links, read_links};
mod vertical;
pub(super) use vertical::install_selection;

const HEADER: &str = "UnityEngine.TextCore.Text.NativeTextInfo";
const MESH: &str = "UnityEngine.TextCore.Text.ATGMeshInfo";
const ELEMENT: &str = "UnityEngine.TextCore.Text.NativeTextElementInfo";
const GLYPH: &str = "UnityEngine.TextCore.NativeGlyphRenderInfo";
const STRIDE: usize = 4 + 4 * 32;

#[derive(Default, Debug, PartialEq)]
struct Style {
    width: i64,
    height: i64,
    ascent: i64,
    line_height: i64,
    cap: i64,
    dx: i32,
    dy: i32,
    offset: i64,
    padding: f32,
    flip: bool,
    color: [u8; 4],
}
impl Style {
    fn read(vm: &mut Runtime, settings: &Value, face: &FaceMetrics) -> R<Self> {
        let int = |n| get_field(vm, settings, n)?.as_i32();
        let optional = |n| {
            get_field(vm, settings, n)
                .ok()
                .map(|v| v.as_i32())
                .transpose()
                .map(|x| x.unwrap_or_default())
        };
        if optional("applyVisibilityLimits")? != 0 {
            return Err(host("TextCore visibility limits are not supported"));
        }
        let scale = int("fontSize")? as f32 / face.point_size as f32;
        let ascent = (face.ascent * scale) as i64;
        let mut style = Self {
            width: int("screenWidth")?.into(),
            height: int("screenHeight")?.into(),
            ascent,
            line_height: ascent - (face.descent * scale) as i64,
            cap: (face.cap_height * scale) as i64,
            dx: int("horizontalAlignment")?,
            dy: int("verticalAlignment")?,
            offset: optional("verticalOffset")?.into(),
            padding: int("vertexPadding")? as f32 / 64.,
            flip: optional("flipYAxis")? != 0,
            color: [0; 4],
        };
        let c = get_field(vm, settings, "color")?;
        let Value::Struct(s) = &c else {
            return Err(host("TextCore expected Color32"));
        };
        style.color = vm
            .native_value_image(&s.ty, &c)?
            .try_into()
            .map_err(|_| host("unexpected TextCore Color32 size"))?;
        Ok(style)
    }
}

#[derive(Debug, PartialEq)]
struct Line {
    stops: Vec<hit::Stop>,
    start: i32,
    origin: f32,
    baseline: f32,
    width: f32,
    height: f32,
    ascent: f32,
}
#[derive(Debug, PartialEq)]
struct Render {
    element: i32,
    link: i32,
    line: i32,
    start: i32,
    length: i32,
}
impl Render {
    fn fields(&self) -> [(&'static str, Value); 8] {
        [
            (
                "meshIndex",
                Value::I32(if self.element < 0 { -1 } else { 0 }),
            ),
            ("textElementInfoIndex", Value::I32(self.element)),
            ("lineIndex", Value::I32(self.line)),
            ("linkID", Value::I32(self.link)),
            ("kind", Value::I32(0)),
            ("textRangeStart", Value::I32(self.start)),
            ("textRangeLength", Value::I32(self.length)),
            ("isHiddenByVisibilityLimit", Value::I32(0)),
        ]
    }
}

#[derive(Default, Debug, PartialEq)]
pub(super) struct Generated {
    ptr: usize,
    mesh_size: usize,
    asset: u64,
    size: [i32; 2],
    lines: Vec<Line>,
    glyphs: Vec<Render>,
}

fn quad(
    out: &mut Vec<u8>,
    g: &Utf16Glyph,
    m: GlyphMetrics,
    x: f32,
    y: f32,
    s: &Style,
    color: [u8; 4],
) {
    let left = x + g.offset[0] + m.bearing_x - s.padding;
    let top = y - g.offset[1] - m.bearing_y - s.padding;
    let right = left + m.width + 2. * s.padding;
    let bottom = top + m.height + 2. * s.padding;
    out.extend_from_slice(&i32::from(g.id).to_le_bytes());
    for (x, y, u, v) in [
        (left, bottom, 0f32, 0f32),
        (left, top, 0., 1.),
        (right, top, 1., 1.),
        (right, bottom, 1., 0.),
    ] {
        let y = if s.flip { -y } else { y };
        for a in [x, y, 0.] {
            out.extend_from_slice(&a.to_le_bytes());
        }
        out.extend_from_slice(&color);
        for a in [u, v, 1., 0.] {
            out.extend_from_slice(&a.to_le_bytes());
        }
    }
}

fn compose(
    d: &Display,
    s: &Style,
    asset: u64,
    mut metrics: impl FnMut(u16) -> Option<GlyphMetrics>,
) -> R<(Generated, Vec<u8>)> {
    let height = d.rows.last().map_or(0, |row| row.top + s.line_height);
    let width = d.rows.iter().map(|r| r.width).max().unwrap_or(0).max(0);
    let mut data = Generated {
        asset,
        size: [
            i32::try_from(width).map_err(|_| host("TextCore width overflow"))?,
            i32::try_from(height).map_err(|_| host("TextCore height overflow"))?,
        ],
        ..Default::default()
    };
    let spare = if s.height == -1 { 0 } else { s.height - height };
    let shift = match s.dy {
        0 => 0,
        1 => spare >> 1,
        2 => spare,
        3 => (if s.height == -1 { 0 } else { s.height >> 1 }) - s.ascent,
        4 => 0, // Midline uses the final bounds of the ink.
        5 => (if s.height == -1 { 0 } else { s.height >> 1 }) + (s.cap >> 1) - s.ascent,
        _ => return Err(host("unsupported TextCore vertical alignment")),
    } + s.offset;
    for row in &d.rows {
        let spare = if s.width == -1 {
            0
        } else {
            s.width - row.width
        };
        let left = match s.dx {
            0 | 3 | 4 => 0,
            1 => spare >> 1,
            2 => spare,
            _ => return Err(host("unsupported TextCore horizontal alignment")),
        };
        data.lines.push(Line {
            stops: Vec::new(),
            start: row.start as i32,
            origin: left as f32 / 64.,
            baseline: (shift + row.top + s.ascent) as f32 / 64.,
            width: row.width as f32 / 64.,
            height: s.line_height as f32 / 64.,
            ascent: s.ascent as f32 / 64.,
        });
    }
    // Logical cluster lengths are independent of bidi visual order.
    let mut ends = vec![0; d.text.len()];
    for g in &d.glyphs {
        ends[g.logical as usize] = 1;
    }
    let mut end = d.text.len();
    for (i, slot) in ends.iter_mut().enumerate().rev() {
        if *slot != 0 {
            *slot = end;
            end = i;
        }
    }
    // Wrap whitespace retains its logical hit target. A space inside a
    // row can have ink in a custom face and must still consult its extents.
    let mut ink_end = Vec::with_capacity(d.rows.len());
    for (i, row) in d.rows.iter().enumerate() {
        let mut stop = d.rows.get(i + 1).map_or(d.text.len(), |r| r.start);
        if i + 1 < d.rows.len() {
            while stop > row.start
                && char::from_u32(d.text[stop - 1].into()).is_some_and(char::is_whitespace)
            {
                stop -= 1;
            }
        }
        ink_end.push(stop);
    }
    // Unity 6000.7 Linux 1a39a47, 1a39cb2 and 1a39e12. Each group
    // advances by the change in cumulative integer allocation. Rounding a
    // per-gap increment instead would leave the last glyph off the edge.
    let mut gaps = Vec::new();
    if matches!(s.dx, 3 | 4) && s.width != -1 {
        for (i, row) in d.rows.iter().enumerate() {
            let end = ink_end[i];
            let mut counts = [0i64; 2];
            let soft = d.rows.get(i + 1).is_some_and(|next| {
                !matches!(d.text[next.start - 1], 10..=13 | 0x85 | 0x2028 | 0x2029)
            });
            if s.dx == 4 || soft {
                for j in row.start..end {
                    if ends[j] != 0 && ends[j] < end {
                        let is_space =
                            char::from_u32(d.text[j].into()).is_some_and(char::is_whitespace);
                        counts[usize::from(is_space)] += 1;
                    }
                }
            }
            let extra = (s.width - row.width).max(0);
            let words = if counts[1] > 0 {
                (extra as f32 * 0.7) as i64
            } else {
                0
            };
            gaps.push((counts, [extra - words, words], [0i64; 2]));
        }
    }
    let mut bounds = [f32::INFINITY, f32::NEG_INFINITY];
    let mut pen = vec![0i64; d.rows.len()];
    let mut elements = Vec::new();
    let [tracking, word, tab] = d.spacing;
    for (i, g) in d.glyphs.iter().enumerate() {
        let start = g.logical as usize;
        let row = d
            .rows
            .partition_point(|r| r.start <= start)
            .checked_sub(1)
            .ok_or_else(|| host("TextCore glyph outside rows"))?;
        let line = &mut data.lines[row];
        let link = d.link_at_index(start as i32);
        let unit = d.text[start];
        let space = char::from_u32(unit.into()).is_some_and(char::is_whitespace);
        let x = &mut pen[row];
        let mut element = -1;
        let left = line.origin + *x as f32 / 64.;
        if start < ink_end[row]
            && !matches!(unit,0..=31|0x200b..=0x200f|0x202a..=0x202e|0x2060..=0x206f|0xfeff)
        {
            let m = metrics(g.id)
                .ok_or_else(|| host(format!("missing TextCore glyph extents {}", g.id)))?;
            if m.width != 0. && m.height != 0. {
                element = (elements.len() / STRIDE) as i32;
                if s.dy == 4 {
                    let top = line.baseline - g.offset[1] - m.bearing_y;
                    bounds[0] = bounds[0].min(top - s.padding);
                    bounds[1] = bounds[1].max(top + m.height + s.padding);
                }
                quad(
                    &mut elements,
                    g,
                    m,
                    line.origin + *x as f32 / 64.,
                    line.baseline,
                    s,
                    link.and_then(|l| l.tint).unwrap_or(s.color),
                );
            }
        }
        data.glyphs.push(Render {
            link: link.map_or(-1, |l| l.id),
            element,
            line: row as i32,
            start: start as i32,
            length: (ends[start] - start) as i32,
        });
        if unit == 9 && tab > 0 {
            *x += tab - x.rem_euclid(tab);
        } else {
            *x += (g.advance[0] * 64.).round() as i64;
            if d.glyphs.get(i + 1).is_none_or(|n| n.logical != g.logical) {
                *x += tracking + if space { word } else { 0 };
                if let Some((counts, amount, seen)) = gaps.get_mut(row) {
                    let k = usize::from(space);
                    if seen[k] < counts[k] {
                        let previous = seen[k] * amount[k] / counts[k];
                        seen[k] += 1;
                        *x += seen[k] * amount[k] / counts[k] - previous;
                    }
                }
            }
        }
        let right = line.origin + *x as f32 / 64.;
        let next = ends[start].min(ink_end[row]) as i32;
        let logical = (start as i32).min(next);
        line.stops.push(hit::Stop {
            cluster: start as i32..ends[start] as i32,
            left,
            right,
            logical,
            next,
        });
    }
    if s.dy == 4 && bounds[0] <= bounds[1] {
        // 1a3b186 centres the ink, including overshoots and descenders.
        let center = if s.height == -1 { 0 } else { s.height >> 1 };
        let delta = ((center + s.offset) as f32 - ((bounds[0] + bounds[1]) * 32.).round()) / 64.;
        for line in &mut data.lines {
            line.baseline += delta;
        }
        for elem in elements.chunks_exact_mut(STRIDE) {
            for v in elem[4..].chunks_exact_mut(32) {
                let y = f32::from_le_bytes(v[4..8].try_into().unwrap());
                v[4..8].copy_from_slice(&(y + if s.flip { -delta } else { delta }).to_le_bytes());
            }
        }
    }
    Ok((data, elements))
}

impl Generated {
    pub(super) fn release(self, vm: &mut Runtime) -> R<()> {
        if self.ptr != 0 {
            vm.release_domain_storage(self.ptr)?;
        }
        Ok(())
    }

    fn header(&self, e: &Engine, vm: &mut Runtime, array: Option<Value>) -> R<Value> {
        let mut values = vec![
            ("totalWidth", Value::I32(self.size[0])),
            ("totalHeight", Value::I32(self.size[1])),
            ("isElided", Value::I32(0)),
            ("hasMultipleColors", Value::I32(0)),
        ];
        if let Some(array) = array {
            values.push(("meshInfos", array));
        } else {
            values.push(("m_MeshInfosPtr", Value::NativeInt(self.ptr as isize)));
            values.push(("meshInfoCount", Value::I32(i32::from(self.ptr != 0))));
        }
        make_struct(e, vm, HEADER, &values)
    }

    fn managed(&self, e: &Engine, vm: &mut Runtime, bytes: &[u8]) -> R<Value> {
        let mut meshes = Vec::new();
        let mesh = e.managed_type(vm, MESH)?;
        let ty = e.managed_type(vm, ELEMENT)?;
        let mut root = None;
        if !bytes.is_empty() {
            let elements = bytes
                .chunks_exact(STRIDE)
                .map(|b| vm.native_value_from_image(&ty, b))
                .collect::<R<Vec<_>>>()?;
            let array = vm.new_array(ty, elements)?;
            root = Some(vm.root(array)?);
            meshes.push(make_struct(
                e,
                vm,
                MESH,
                &[
                    ("textElementInfos", Value::Object(array)),
                    (
                        "textElementCount",
                        Value::I32((bytes.len() / STRIDE) as i32),
                    ),
                    ("fontAssetId", Value::I32(self.asset as i32)),
                ],
            )?);
        }
        let array = vm.new_array(mesh, meshes)?;
        let _meshes = vm.root(array)?;
        drop(root);
        self.header(e, vm, Some(Value::Object(array)))
    }

    // 6000.3 switched to borrowed arrays. A single allocation owns both
    // records. Never hand a Rust slice or a host pointer to managed code.
    fn publish(&mut self, e: &Engine, vm: &mut Runtime, bytes: &[u8]) -> R<Value> {
        if !bytes.is_empty() {
            let mesh = e.managed_type(vm, MESH)?;
            let size = match vm.unmanaged_size(&mesh)? {
                Some(size @ (16 | 24)) if usize::BITS == 64 => size,
                _ => return Err(host("unsupported TextCore ATGMeshInfo ABI")),
            };
            let p = vm.allocate_domain_storage(size + bytes.len(), 8)?;
            self.ptr = p;
            self.mesh_size = size;
            let mut header = [0u8; 24];
            header[..8].copy_from_slice(&((p + size) as u64).to_le_bytes());
            header[8..12].copy_from_slice(&((bytes.len() / STRIDE) as u32).to_le_bytes());
            if size == 16 {
                header[12..16].copy_from_slice(&(self.asset as u32).to_le_bytes());
            } else {
                header[16..].copy_from_slice(&self.asset.to_le_bytes());
            }
            vm.write_native(p, &header[..size])?;
            vm.write_native(p + size, bytes)?;
        }
        self.header(e, vm, None)
    }

    fn reusable(&self, vm: &mut Runtime, next: &Self, bytes: &[u8]) -> R<bool> {
        if self.ptr == 0
            || self.asset != next.asset
            || self.lines != next.lines
            || self.size != next.size
            || self.glyphs != next.glyphs
        {
            return Ok(false);
        }
        // Only UV0 belongs to the atlas pass. Verify all other bytes before
        // telling the caller that the existing atlas mapping may be kept.
        let offset = self.mesh_size;
        let old = vm.read_native(self.ptr + offset, bytes.len())?;
        Ok(old
            .chunks_exact(STRIDE)
            .zip(bytes.chunks_exact(STRIDE))
            .all(|(a, b)| {
                a[..4] == b[..4]
                    && a[4..]
                        .chunks_exact(32)
                        .zip(b[4..].chunks_exact(32))
                        .all(|(u, v)| u[..16] == v[..16] && u[24..] == v[24..])
            }))
    }

    fn number(&self, name: &str, i: i32, n: i32) -> Value {
        let at = i.max(0) as usize;
        if name == "GetLineStartIndex" {
            return Value::I32(self.lines.get(at).map_or(n, |l| l.start));
        }
        let Some(line) = self.lines.get(at).or_else(|| self.lines.last()) else {
            return Value::F32(0.);
        };
        Value::F32(match name {
            "GetLineHeight" => line.height,
            "GetLineAscender" => line.ascent,
            "GetLineBaselineY" => line.baseline,
            "GetLineXOrigin" => line.origin,
            "GetLineWidth" => line.width,
            _ => unreachable!(),
        })
    }
}

fn out(vm: &mut Runtime, addr: &Value, v: Value) -> R<()> {
    let Value::ByRef(r) = addr else {
        return Err(host("TextCore requires a byref result"));
    };
    vm.write_byref(r, v)
}

fn generate(
    e: &Engine,
    vm: &mut Runtime,
    d: &mut Display,
    breaks: Option<Arc<BreakData>>,
    settings: &Value,
    buffer: bool,
    borrow: bool,
    a: &[Value],
) -> R<Option<Value>> {
    let (mut next, face) = shape(e, vm, settings, buffer, breaks)?;
    let (mut data, bytes) = if let Some(face) = face {
        let metrics = face.metrics();
        measure::measure(vm, settings, &mut next, Some(&metrics))?;
        let style = Style::read(vm, settings, &metrics)?;
        let size = get_field(vm, settings, "fontSize")?.as_i32()? as f32 / 64.;
        let id = asset::text_id(e, next.selection.handle)?;
        compose(&next, &style, id, |g| face.shaping_metrics(g, size))?
    } else {
        (Generated::default(), Vec::new())
    };
    if borrow
        && d.selection == next.selection
        && d.breaks.is_some() == next.breaks.is_some()
        && d.links == next.links
        && d.records == next.records
        && d.text == next.text
        && d.rtl == next.rtl
        && let Some(old) = &d.generated
        && old.reusable(vm, &data, &bytes)?
    {
        let header = old.header(e, vm, None)?;
        out(vm, &a[3], Value::I32(1))?;
        out(vm, &a[4], header)?;
        return Ok(None);
    }
    let result = (|| {
        let header = if borrow {
            out(vm, &a[3], Value::I32(0))?;
            data.publish(e, vm, &bytes)?
        } else {
            data.managed(e, vm, &bytes)?
        };
        out(vm, a.last().unwrap(), header)
    })();
    if let Err(err) = result {
        data.release(vm)?;
        return Err(err);
    }
    d.release(vm)?;
    next.generated = Some(data);
    *d = next;
    Ok(None)
}

impl Display {
    pub(super) fn row_index(&self, method: &str, i: i32) -> i32 {
        let n = self.text.len();
        let at = (i.max(0) as usize).min(n);
        let index = self
            .rows
            .partition_point(|r| r.start <= at)
            .saturating_sub(1);
        if method == "GetLineNumber" {
            return index as i32;
        }
        let first = self.rows.get(index).map_or(0, |r| r.start);
        let end = self.rows.get(index + 1).map_or(n, |r| r.start);
        let visual = |g: &&Utf16Glyph| (first..end).contains(&(g.logical as usize));
        if method == "GetFirstCharacterIndexOnLine" {
            self.glyphs
                .iter()
                .find(visual)
                .map_or(first as i32, |g| g.logical as i32)
        } else if at == n {
            n as i32
        } else {
            self.glyphs
                .iter()
                .rfind(visual)
                .map_or(first as i32, |g| g.logical as i32)
        }
    }
}

fn signature(vm: &mut Runtime, asm: usize, owner: &str, name: &str, args: &[&str]) -> Option<()> {
    signature_with_return(vm, asm, owner, name, args, &TypeSig::Void)
}

fn signature_with_return(
    vm: &mut Runtime,
    asm: usize,
    owner: &str,
    name: &str,
    args: &[&str],
    ret: &TypeSig,
) -> Option<()> {
    let id = vm.find_method(asm, owner, name, args.len()).ok()?;
    let def = vm.assembly(asm).ok()?.method(id.token).ok()?;
    let params = def.signature.params.clone();
    if !matches_static_icall(def, &params, ret) {
        return None;
    }
    for (ty, arg) in params.iter().zip(args) {
        match (ty, *arg) {
            (TypeSig::I, "System.IntPtr")
            | (TypeSig::I4, "System.Int32")
            | (TypeSig::Bool, "System.Boolean") => {}
            (TypeSig::ByRef(inner), "System.Int32&") if **inner == TypeSig::I4 => {}
            (TypeSig::ByRef(inner), "System.Boolean&") if **inner == TypeSig::Bool => {}
            (TypeSig::ByRef(inner), expected) => {
                let handle = vm.signature_type(asm, inner, &[], &[]).ok()?;
                if vm.type_name(&handle).ok()? != expected.strip_suffix('&')? {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(())
}

pub(super) fn install(
    vm: &mut Runtime,
    asm: usize,
    engine: &Shared,
    state: &Arc<Mutex<Infos>>,
    buffer: bool,
    ty: TypeHandle,
    borrow: bool,
) {
    const P: &str = "System.IntPtr";
    const OUTPUT: &str = "UnityEngine.TextCore.Text.NativeTextInfo&";
    let mut args = vec![P, "UnityEngine.TextCore.NativeTextGenerationSettings&", P];
    if borrow {
        args.push("System.Boolean&");
    }
    args.push(OUTPUT);
    let name = "GenerateTextInternal_Injected";
    if signature(vm, asm, LIB, name, &args).is_none() {
        return;
    }
    let s = state.clone();
    let e = engine.clone();
    vm.bind(MethodKey::new(LIB, name, &args, true), move |vm, a| {
        let settings = managed_utf16::typed_referenced_value(vm, &a[1], &ty)?;
        let mut infos = lock(&s, "TextCore")?;
        if infos.library != Some(a[0].as_native_int()?) {
            return Err(host("invalid TextLib"));
        }
        let breaks = infos.breaks.clone();
        let editor = infos
            .entries
            .get_mut(&a[2].as_native_int()?)
            .ok_or_else(|| host("expired TextGenerationInfo"))?;
        generate(
            &e,
            vm,
            &mut editor.display,
            breaks,
            &settings,
            buffer,
            borrow,
            a,
        )
    });
    hit::install(vm, asm, engine, state);

    for (name, args) in [
        ("GetTextInfo_Injected", &[P, OUTPUT][..]),
        (
            "GetTextRenderingIndices_Injected",
            &[
                P,
                "System.Int32",
                "UnityEngine.TextCore.TextRenderingIndices&",
            ][..],
        ),
        (
            "GetGlyphRenderInfo_Injected",
            &[
                P,
                "System.Int32",
                "UnityEngine.TextCore.NativeGlyphRenderInfo&",
            ][..],
        ),
    ] {
        if signature(vm, asm, INFO, name, args).is_none() {
            continue;
        }
        let e = engine.clone();
        let s = state.clone();
        vm.bind(MethodKey::new(INFO, name, args, true), move |vm, a| {
            let infos = lock(&s, "TextCore")?;
            let d = &infos
                .entries
                .get(&a[0].as_native_int()?)
                .ok_or_else(|| host("expired TextGenerationInfo"))?
                .display;
            let empty = Generated::default();
            let data = d.generated.as_ref().unwrap_or(&empty);
            let result = if name == "GetTextInfo_Injected" {
                data.header(&e, vm, None)?
            } else {
                let g = data
                    .glyphs
                    .get(a[1].as_i32()? as usize)
                    .ok_or_else(|| host("invalid TextCore glyph index"))?;
                if name == "GetTextRenderingIndices_Injected" {
                    // 6000.2–4 expose only the mesh and element slots.
                    make_struct(
                        &e,
                        vm,
                        "UnityEngine.TextCore.TextRenderingIndices",
                        &g.fields()[..2],
                    )?
                } else {
                    make_struct(&e, vm, GLYPH, &g.fields())?
                }
            };
            out(vm, a.last().unwrap(), result)?;
            Ok(None)
        });
    }
    use TypeSig::{I, I4, R4};
    for name in [
        "GetLineNumber",
        "GetFirstCharacterIndexOnLine",
        "GetLastCharacterIndexOnLine",
    ] {
        let s = state.clone();
        register(vm, asm, SELECT, name, &[I, I4], I4, move |_, a| {
            let infos = lock(&s, "TextCore")?;
            let d = &infos
                .entries
                .get(&a[0].as_native_int()?)
                .ok_or_else(|| host("expired TextGenerationInfo"))?
                .display;
            Ok(Some(Value::I32(d.row_index(name, a[1].as_i32()?))))
        });
    }
    for (owner, name) in [
        (SELECT, "GetLineHeight"),
        (INFO, "GetLineStartIndex"),
        (INFO, "GetLineHeight"),
        (INFO, "GetLineAscender"),
        (INFO, "GetLineBaselineY"),
        (INFO, "GetLineXOrigin"),
        (INFO, "GetLineWidth"),
    ] {
        let s = state.clone();
        register(
            vm,
            asm,
            owner,
            name,
            &[I, I4],
            if name == "GetLineStartIndex" { I4 } else { R4 },
            move |_, a| {
                let infos = lock(&s, "TextCore")?;
                let d = &infos
                    .entries
                    .get(&a[0].as_native_int()?)
                    .ok_or_else(|| host("expired TextGenerationInfo"))?
                    .display;
                let empty = Generated::default();
                let data = d.generated.as_ref().unwrap_or(&empty);
                Ok(Some(data.number(name, a[1].as_i32()?, d.text.len() as i32)))
            },
        );
    }
}

#[cfg(all(test, feature = "il2cpp-guest"))]
mod native;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) use tests::verify;
