// SPDX-License-Identifier: MPL-2.0
//! 2D filter programs written in GLSL ES 1.00/3.00 for WebGL engines (PIXI
//! filters of RPG Maker MV/MZ and their plugins) translated to a WGSL
//! fragment stage for the shared 2D layer pipeline.
//!
//! Contract of the translated program:
//! - It is paired with the layer quad vertex stage: location 0 is the layer
//!   UV (the filter's `vTextureCoord`), location 1 the layer colour, 4/5 the
//!   clip rectangle and clip position.
//! - The first `sampler2D` uniform is the layer image (group 0, bindings 0/1).
//!   Further samplers are group 3 textures at bindings 1, 3, … with their
//!   samplers at 2, 4, …; non-sampler uniforms form one std140 block at
//!   group 3 binding 0, described by [`Program::uniforms`].
//! - Texture reads return gamma-encoded, premultiplied colour, as WebGL
//!   filters expect; the program's premultiplied result is converted back to
//!   straight linear colour and multiplied by the layer colour.
//! Varyings other than the texture coordinate, sampler function parameters,
//! `gl_FragCoord` and uniform booleans are rejected with an error.
use anyhow::{Context, Result, bail, ensure};

/// A non-sampler uniform in the parameter block.
#[derive(Clone, Debug, PartialEq)]
pub struct Uniform {
    pub name: String,
    pub ty: Scalar,
    /// Components per element (1..=4 vectors, 4/9/16 matrices).
    pub components: u32,
    /// Columns of a matrix (0 for scalars and vectors).
    pub columns: u32,
    /// Array length; 1 for a single value.
    pub count: u32,
    /// Byte offset in the block.
    pub offset: u32,
    /// Byte stride between array elements (std140).
    pub stride: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scalar {
    Float,
    Int,
}

#[derive(Clone, Debug)]
pub struct Program {
    pub wgsl: String,
    pub uniforms: Vec<Uniform>,
    /// Size of the parameter block in bytes (a multiple of 16, at least 16).
    pub block_size: u32,
    /// Sampler names in binding order; the first is the layer image.
    pub samplers: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Tok {
    Ident(String),
    Num(String),
    Punct(String),
    /// Whitespace/comments collapsed to a separator.
    Space,
    /// A whole preprocessor line, newline included.
    Directive(String),
}

pub(crate) fn lex(src: &str) -> Result<Vec<Tok>> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line_start = true;
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            out.push(Tok::Space);
            line_start = true;
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            out.push(Tok::Space);
            i += 1;
            continue;
        }
        if line_start && c == b'#' {
            let end = src[i..].find('\n').map_or(b.len(), |e| i + e);
            out.push(Tok::Directive(src[i..end].to_owned()));
            i = end;
            continue;
        }
        line_start = false;
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            i = src[i..].find('\n').map_or(b.len(), |e| i + e);
            out.push(Tok::Space);
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            let end = src[i + 2..].find("*/").context("unterminated comment")?;
            i += end + 4;
            out.push(Tok::Space);
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Tok::Ident(src[s..i].to_owned()));
            continue;
        }
        if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.' || ((b[i] == b'+' || b[i] == b'-') && matches!(b[i - 1], b'e' | b'E') && !src[s..i].starts_with("0x"))) {
                i += 1;
            }
            out.push(Tok::Num(src[s..i].to_owned()));
            continue;
        }
        let two = src.get(i..i + 2).unwrap_or("");
        let p = if ["==", "!=", "<=", ">=", "&&", "||", "^^", "++", "--", "+=", "-=", "*=", "/=", "<<", ">>"].contains(&two) { two } else { &src[i..i + 1] };
        out.push(Tok::Punct(p.to_owned()));
        i += p.len();
    }
    Ok(out)
}

pub(crate) fn render(toks: &[Tok]) -> String {
    let mut s = String::new();
    for t in toks {
        match t {
            Tok::Ident(v) | Tok::Num(v) | Tok::Punct(v) => s.push_str(v),
            Tok::Space => {
                if !s.ends_with([' ', '\n']) {
                    s.push(' ');
                }
            }
            Tok::Directive(d) => {
                if !s.ends_with('\n') && !s.is_empty() {
                    s.push('\n');
                }
                s.push_str(d);
                s.push('\n');
            }
        }
    }
    s
}

/// (scalar, components, columns, base alignment, size) of a GLSL type.
pub(crate) fn type_info(ty: &str) -> Option<(Scalar, u32, u32)> {
    Some(match ty {
        "float" => (Scalar::Float, 1, 0),
        "vec2" => (Scalar::Float, 2, 0),
        "vec3" => (Scalar::Float, 3, 0),
        "vec4" => (Scalar::Float, 4, 0),
        "int" => (Scalar::Int, 1, 0),
        "ivec2" => (Scalar::Int, 2, 0),
        "ivec3" => (Scalar::Int, 3, 0),
        "ivec4" => (Scalar::Int, 4, 0),
        "mat2" => (Scalar::Float, 4, 2),
        "mat3" => (Scalar::Float, 9, 3),
        "mat4" => (Scalar::Float, 16, 4),
        _ => return None,
    })
}
/// std140 placement: (alignment, element size, array stride).
pub(crate) fn std140(components: u32, columns: u32, array: bool) -> (u32, u32, u32) {
    if columns > 0 {
        // Matrices are arrays of vec4-aligned columns.
        let size = 16 * columns;
        return (16, size, size);
    }
    let (align, size) = match components {
        1 => (4, 4),
        2 => (8, 8),
        3 => (16, 12),
        _ => (16, 16),
    };
    if array { (16, size, 16) } else { (align, size, size) }
}

pub(crate) const PRECISION: [&str; 3] = ["lowp", "mediump", "highp"];
/// Identifiers that GLSL ES 1.00 allows but GLSL 4.50 reserves.
pub(crate) const RESERVED_450: [&str; 20] = [
    "sample", "patch", "subroutine", "buffer", "shared", "coherent", "volatile", "restrict", "readonly", "writeonly", "common", "partition", "active",
    "resource", "noperspective", "centroid", "invariant", "precise", "filter", "atomic_uint",
];

pub(crate) fn next_non_space(t: &[Tok], mut i: usize) -> usize {
    while i < t.len() && t[i] == Tok::Space {
        i += 1;
    }
    i
}

/// Translates a WebGL filter fragment shader with straight output.
pub fn translate(src: &str) -> Result<Program> {
    translate_with(src, false)
}
/// Translates a WebGL filter fragment shader; `premultiplied` emits
/// premultiplied linear output for blends that expect it.
pub fn translate_with(src: &str, premultiplied: bool) -> Result<Program> {
    translate_impl(src, premultiplied, None)
}
/// Translates a fragment program of a projected mesh part
/// (`crysirror_scene::projected_mesh::MeshProgram`).
///
/// Unlike filter programs, texture reads return straight gamma-encoded
/// colour and the program writes straight gamma-encoded colour, as WebGL
/// mesh shaders over straight textures do; the layer colour multiplies the
/// result. Each name in `varyings` is a `varying`/`in` the program may
/// declare (float to vec4), read from the vec4 location
/// [`mesh_varying_location`] of its index. All samplers but the first are
/// group 3 bindings; up to eight are allowed.
pub fn translate_mesh(src: &str, varyings: &[String], premultiplied: bool) -> Result<Program> {
    ensure!(varyings.len() <= 10, "mesh program with more than ten varyings");
    translate_impl(src, premultiplied, Some(varyings))
}
/// Inter-stage location of mesh varying `k` (at most ten): the layer
/// locations mesh programs leave unused (0, 2, 3), then 6 onwards, within
/// the 15 locations devices guarantee.
pub fn mesh_varying_location(k: usize) -> u32 {
    [0, 2, 3, 6, 7, 8, 9, 10, 11, 12][k]
}
fn translate_impl(src: &str, premultiplied: bool, mesh: Option<&[String]>) -> Result<Program> {
    ensure!(src.len() <= 65536, "filter program larger than 64 KiB");
    let mut mesh_inputs: Vec<(usize, String, String)> = Vec::new();
    let toks = lex(src)?;
    let mut body: Vec<Tok> = Vec::new();
    let mut uniforms: Vec<(String, String, u32)> = Vec::new();
    let mut samplers: Vec<String> = Vec::new();
    let mut coord: Option<String> = None;
    let mut uses_frag_data = false;
    let mut i = 0;
    let mut depth = 0i32;
    while i < toks.len() {
        match &toks[i] {
            Tok::Directive(d) => {
                let t = d.trim_start_matches('#').trim();
                // The version and extensions are replaced; other directives stay.
                if !(t.starts_with("version") || t.starts_with("extension")) {
                    body.push(toks[i].clone());
                }
                i += 1;
            }
            Tok::Punct(p) if p == "{" => {
                depth += 1;
                body.push(toks[i].clone());
                i += 1;
            }
            Tok::Punct(p) if p == "}" => {
                depth -= 1;
                body.push(toks[i].clone());
                i += 1;
            }
            Tok::Ident(w) if depth == 0 && (w == "precision") => {
                // precision <q> <type>;
                while i < toks.len() && toks[i] != Tok::Punct(";".into()) {
                    i += 1;
                }
                i += 1;
            }
            // Storage qualifiers open a declaration only at the start of a
            // statement (not `in` parameters of a function).
            Tok::Ident(w)
                if depth == 0
                    && (w == "uniform" || w == "varying" || w == "in" || w == "out" || w == "attribute")
                    && body.iter().rev().find(|t| **t != Tok::Space).is_none_or(|t| matches!(t, Tok::Punct(p) if p == ";" || p == "}") || matches!(t, Tok::Directive(_))) =>
            {
                let kind = w.clone();
                // Collect the declaration up to ';'.
                let mut decl = Vec::new();
                i += 1;
                while i < toks.len() && toks[i] != Tok::Punct(";".into()) {
                    if let Tok::Ident(v) = &toks[i]
                        && !PRECISION.contains(&v.as_str())
                        && v != "flat"
                        && v != "smooth"
                    {
                        decl.push(Tok::Ident(v.clone()));
                    } else if matches!(&toks[i], Tok::Num(_) | Tok::Punct(_)) {
                        decl.push(toks[i].clone());
                    }
                    i += 1;
                }
                i += 1;
                let Some(Tok::Ident(ty)) = decl.first().cloned() else { bail!("malformed {kind} declaration") };
                if ty == "{" {
                    bail!("interface blocks are not supported in filter programs");
                }
                // name [ '[' N ']' ] { ',' name [..] }
                let mut names: Vec<(String, u32)> = Vec::new();
                let mut k = 1;
                while k < decl.len() {
                    if let Tok::Ident(n) = &decl[k] {
                        let mut count = 1;
                        if decl.get(k + 1) == Some(&Tok::Punct("[".into())) {
                            let Some(Tok::Num(c)) = decl.get(k + 2) else { bail!("uniform array length must be a literal") };
                            count = c.parse().context("array length")?;
                            ensure!((1..=256).contains(&count), "uniform array length {count}");
                            k += 3;
                        }
                        names.push((n.clone(), count));
                    }
                    k += 1;
                }
                match kind.as_str() {
                    "uniform" if ty == "sampler2D" => samplers.extend(names.into_iter().map(|(n, _)| n)),
                    "uniform" if ty == "bool" => bail!("boolean uniforms are not supported"),
                    "uniform" => {
                        ensure!(type_info(&ty).is_some(), "uniform type {ty} is not supported");
                        uniforms.extend(names.into_iter().map(|(n, c)| (n, ty.clone(), c)));
                    }
                    "varying" | "in" if mesh.is_some() => {
                        for (n, _) in names {
                            let slot = mesh.unwrap().iter().position(|v| *v == n).with_context(|| format!("varying {n} is not bound by the mesh"))?;
                            ensure!(matches!(ty.as_str(), "float" | "vec2" | "vec3" | "vec4"), "varying {n} type {ty}");
                            ensure!(!mesh_inputs.iter().any(|(s, _, _)| *s == slot), "varying {n} declared twice");
                            mesh_inputs.push((slot, n, ty.clone()));
                        }
                    }
                    "varying" | "in" => {
                        for (n, _) in names {
                            ensure!(ty == "vec2" && coord.is_none(), "varying {n} is not available to filter programs");
                            coord = Some(n);
                        }
                    }
                    "out" => {
                        ensure!(ty == "vec4" && names.len() == 1, "fragment output must be one vec4");
                        let (n, _) = names.remove(0);
                        // A GLSL ES 3.00 output becomes the frag colour.
                        body.push(Tok::Directive(format!("#define {n} crs_frag")));
                        uses_frag_data = true;
                    }
                    _ => bail!("attribute declarations are not valid in a fragment program"),
                }
            }
            Tok::Ident(w) if w == "gl_FragCoord" => bail!("gl_FragCoord is not available to filter programs"),
            Tok::Ident(w) if w == "gl_FragColor" || w == "gl_FragData" => {
                if w == "gl_FragData" {
                    // gl_FragData[0]
                    let j = next_non_space(&toks, i + 1);
                    ensure!(toks.get(j) == Some(&Tok::Punct("[".into())), "gl_FragData index");
                    let close = (j..toks.len()).find(|&x| toks[x] == Tok::Punct("]".into())).context("gl_FragData index")?;
                    i = close + 1;
                } else {
                    i += 1;
                }
                body.push(Tok::Ident("crs_frag".into()));
                uses_frag_data = true;
            }
            Tok::Ident(w) if w == "main" && depth == 0 => {
                body.push(Tok::Ident("crs_user_main".into()));
                i += 1;
            }
            Tok::Ident(w) if ["texture2D", "texture", "texture2DLod", "textureLod"].contains(&w.as_str()) => {
                let lod = w.ends_with("Lod");
                let j = next_non_space(&toks, i + 1);
                ensure!(toks.get(j) == Some(&Tok::Punct("(".into())), "texture call");
                let s = next_non_space(&toks, j + 1);
                let Some(Tok::Ident(sampler)) = toks.get(s).cloned() else { bail!("texture call without a sampler uniform") };
                let comma = next_non_space(&toks, s + 1);
                ensure!(toks.get(comma) == Some(&Tok::Punct(",".into())), "texture sampler must be a uniform name");
                body.push(Tok::Ident(format!("crs_tex_{sampler}{}", if lod { "_lod" } else { "" })));
                body.push(Tok::Punct("(".into()));
                i = comma + 1;
                // A bias argument (texture2D(s, uv, bias)) is dropped by the
                // helper's overload below.
            }
            Tok::Ident(w) if RESERVED_450.contains(&w.as_str()) => {
                body.push(Tok::Ident(format!("crs_kw_{w}")));
                i += 1;
            }
            _ => {
                body.push(toks[i].clone());
                i += 1;
            }
        }
    }
    ensure!(!samplers.is_empty(), "filter program without a sampler");
    if mesh.is_some() {
        ensure!(samplers.len() <= 8, "mesh program uses more than eight samplers");
    } else {
        ensure!(samplers.len() <= 4, "filter program uses more than four samplers");
    }
    let _ = uses_frag_data;

    // std140 parameter block.
    let mut layout = Vec::new();
    let mut offset = 0u32;
    for (name, ty, count) in &uniforms {
        let (scalar, components, columns) = type_info(ty).unwrap();
        let (align, size, stride) = std140(components, columns, *count > 1);
        offset = offset.next_multiple_of(align);
        layout.push(Uniform { name: name.clone(), ty: scalar, components, columns, count: *count, offset, stride });
        offset += if *count > 1 { stride * count } else { size };
    }
    let block_size = offset.next_multiple_of(16).max(16);

    // Scalar and short-vector arrays become vec4 arrays (the std140 element
    // stride); each indexed use reads its leading components.
    let widened: Vec<(String, &str)> = uniforms
        .iter()
        .filter(|(_, ty, count)| *count > 1 && matches!(ty.as_str(), "float" | "vec2" | "vec3" | "int" | "ivec2" | "ivec3"))
        .map(|(n, ty, _)| (n.clone(), match ty.as_str() { "float" | "int" => ".x", "vec2" | "ivec2" => ".xy", _ => ".xyz" }))
        .collect();
    if !widened.is_empty() {
        let mut out = Vec::with_capacity(body.len());
        let mut pending: Vec<(i32, &str)> = Vec::new();
        let mut depth = 0i32;
        let mut k = 0;
        while k < body.len() {
            let t = body[k].clone();
            match &t {
                Tok::Ident(n) => {
                    if let Some((_, swz)) = widened.iter().find(|(w, _)| w == n) {
                        let j = next_non_space(&body, k + 1);
                        ensure!(body.get(j) == Some(&Tok::Punct("[".into())), "uniform array {n} must be indexed");
                        pending.push((depth, swz));
                    }
                    out.push(t);
                }
                Tok::Punct(p) if p == "[" => {
                    depth += 1;
                    out.push(t);
                }
                Tok::Punct(p) if p == "]" => {
                    depth -= 1;
                    out.push(t);
                    if pending.last().is_some_and(|(d, _)| *d == depth) {
                        let (_, swz) = pending.pop().unwrap();
                        out.push(Tok::Punct(swz.into()));
                    }
                }
                _ => out.push(t),
            }
            k += 1;
        }
        body = out;
    }
    let coord = coord.unwrap_or_else(|| "vTextureCoord".into());
    let mut g = String::from("#version 450\n");
    if mesh.is_some() {
        for (slot, name, ty) in &mesh_inputs {
            let swizzle = match ty.as_str() { "float" => ".x", "vec2" => ".xy", "vec3" => ".xyz", _ => "" };
            g.push_str(&format!("layout(location = {}) in vec4 crs_vary_{slot};\n#define {name} (crs_vary_{slot}{swizzle})\n", mesh_varying_location(*slot)));
        }
    } else {
        g.push_str(&format!("layout(location = 0) in vec2 {coord};\n"));
    }
    g.push_str("layout(location = 1) in vec4 crs_color;\nlayout(location = 4) flat in vec4 crs_clip_rect;\nlayout(location = 5) in vec3 crs_clip_position;\nlayout(location = 0) out vec4 crs_out;\n");
    if uniforms.is_empty() {
        g.push_str("layout(std140, set = 3, binding = 0) uniform CrsParams { vec4 crs_unused; };\n");
    } else {
        g.push_str("layout(std140, set = 3, binding = 0) uniform CrsParams {\n");
        for (name, ty, count) in &uniforms {
            let ty = if widened.iter().any(|(w, _)| w == name) { if ty.starts_with('i') { "ivec4" } else { "vec4" } } else { ty.as_str() };
            g.push_str(&format!("    {ty} {name}{};\n", if *count > 1 { format!("[{count}]") } else { String::new() }));
        }
        g.push_str("};\n");
    }
    for (k, s) in samplers.iter().enumerate() {
        let (set, tb, sb) = if k == 0 { (0, 0, 1) } else { (3, 2 * k - 1, 2 * k) };
        g.push_str(&format!("layout(set = {set}, binding = {tb}) uniform texture2D crs_t_{s};\nlayout(set = {set}, binding = {sb}) uniform sampler crs_s_{s};\n"));
    }
    g.push_str(
        "vec3 crs_to_gamma(vec3 c) { vec3 x = clamp(c, 0.0, 1.0); return mix(1.055 * pow(x, vec3(1.0 / 2.4)) - 0.055, x * 12.92, lessThanEqual(x, vec3(0.0031308))); }\n\
         vec3 crs_to_linear(vec3 c) { vec3 x = clamp(c, 0.0, 1.0); return mix(pow((x + 0.055) / 1.055, vec3(2.4)), x / 12.92, lessThanEqual(x, vec3(0.04045))); }\n\
         vec4 crs_encode(vec4 c) { return vec4(crs_to_gamma(c.rgb) * c.a, c.a); }\n\
         vec4 crs_encode_straight(vec4 c) { return vec4(crs_to_gamma(c.rgb), c.a); }\n\
         vec4 crs_frag;\n",
    );
    let encode = if mesh.is_some() { "crs_encode_straight" } else { "crs_encode" };
    for s in &samplers {
        g.push_str(&format!(
            "vec4 crs_tex_{s}(vec2 uv) {{ return {encode}(texture(sampler2D(crs_t_{s}, crs_s_{s}), uv)); }}\n\
             vec4 crs_tex_{s}(vec2 uv, float bias) {{ return {encode}(texture(sampler2D(crs_t_{s}, crs_s_{s}), uv, bias)); }}\n\
             vec4 crs_tex_{s}_lod(vec2 uv, float lod) {{ return {encode}(textureLod(sampler2D(crs_t_{s}, crs_s_{s}), uv, lod)); }}\n"
        ));
    }
    g.push_str(&render(&body));
    g.push_str(
        "\nvoid main() {\n\
         vec2 crs_screen = crs_clip_position.xy / crs_clip_position.z;\n\
         if (any(lessThan(crs_screen, crs_clip_rect.xy)) || any(greaterThanEqual(crs_screen, crs_clip_rect.zw))) { discard; }\n\
         crs_frag = vec4(0.0);\n\
         crs_user_main();\n\
         float a = clamp(crs_frag.a, 0.0, 1.0);\n",
    );
    g.push_str(if mesh.is_some() {
        "vec3 straight = clamp(crs_frag.rgb, 0.0, 1.0);\n"
    } else {
        "vec3 straight = a > 0.0 ? clamp(crs_frag.rgb / a, 0.0, 1.0) : vec3(0.0);\n"
    });
    g.push_str("crs_out = vec4(crs_to_linear(straight), a) * crs_color;\n");
    g.push_str(if premultiplied { "crs_out = vec4(crs_out.rgb * crs_out.a, crs_out.a);\n}\n" } else { "}\n" });
    let module = crate::glsl_program::module(&g, false).context("filter program")?;
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
        .validate(&module)
        .map_err(|e| anyhow::anyhow!("filter program: {}", e.emit_to_string(&g)))?;
    let wgsl = naga::back::wgsl::write_string(&module, &info, naga::back::wgsl::WriterFlags::empty()).map_err(|e| anyhow::anyhow!("filter program: {e}"))?;
    // The renderer compiles the WGSL text; check it as the device will.
    let reparsed = naga::front::wgsl::parse_str(&wgsl).map_err(|e| anyhow::anyhow!("filter program WGSL: {}", e.emit_to_string(&wgsl)))?;
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
        .validate(&reparsed)
        .map_err(|e| anyhow::anyhow!("filter program WGSL: {}", e.emit_to_string(&wgsl)))?;
    Ok(Program { wgsl, uniforms: layout, block_size, samplers })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mz_color_filter_and_parameter_layout() {
        // The colour filter shape of RPG Maker MZ (hue, tone, blend, brightness).
        let src = "varying vec2 vTextureCoord;uniform sampler2D uSampler;uniform float hue;uniform vec4 colorTone;uniform vec4 blendColor;uniform float brightness;\
            void main() { vec4 sample = texture2D(uSampler, vTextureCoord); float a = sample.a; vec3 rgb = sample.rgb;\
            rgb = clamp((rgb / a + colorTone.rgb / 255.0) * a, 0.0, 1.0); rgb = rgb * brightness / 255.0 + hue * 0.0;\
            gl_FragColor = vec4(mix(rgb, blendColor.rgb / 255.0 * a, blendColor.a / 255.0), a); }";
        let p = translate(src).unwrap();
        assert_eq!(p.samplers, ["uSampler"]);
        let offsets: Vec<_> = p.uniforms.iter().map(|u| (u.name.as_str(), u.offset)).collect();
        assert_eq!(offsets, [("hue", 0), ("colorTone", 16), ("blendColor", 32), ("brightness", 48)]);
        assert_eq!(p.block_size, 64);
        assert!(p.wgsl.contains("@fragment"), "{}", p.wgsl);
        assert!(p.wgsl.contains("@group(3) @binding(0)"), "{}", p.wgsl);
    }

    #[test]
    fn pixi_blur_style_arrays_second_sampler_and_es3() {
        let src = "#version 300 es\nprecision mediump float;\nin vec2 vTextureCoord;\nout vec4 color;\nuniform sampler2D uSampler;\nuniform sampler2D mapSampler;\nuniform vec2 offsets[3];\nuniform mat3 m;\n\
            void main(void) { vec4 c = vec4(0.0); for (int i = 0; i < 3; i++) { c += texture(uSampler, vTextureCoord + offsets[i]) / 3.0; } color = c * texture(mapSampler, (m * vec3(vTextureCoord, 1.0)).xy).a; }";
        let p = translate(src).unwrap();
        assert_eq!(p.samplers, ["uSampler", "mapSampler"]);
        assert_eq!(p.uniforms[0].stride, 16);
        assert!(p.wgsl.contains("array<vec4<f32>, 3>"), "{}", p.wgsl);
        assert_eq!(p.uniforms[1].offset, 48);
        assert_eq!(p.block_size, 96);
    }

    #[test]
    fn mesh_programs_bind_named_varyings() {
        let src = "varying vec4 v_VColor; varying vec2 v_UV1; varying vec3 v_WorldN;\
            uniform sampler2D ColorTexture; uniform sampler2D NormalTexture; uniform vec4 LightDirection;\
            void main() { vec3 n = (texture2D(NormalTexture, v_UV1).xyz - 0.5) * 2.0;\
            gl_FragColor = v_VColor * texture2D(ColorTexture, v_UV1.xy); gl_FragColor.xyz *= max(0.0, dot(n + v_WorldN, LightDirection.xyz));\
            if (gl_FragColor.w <= 0.0) discard; }";
        let names = ["v_WorldN", "v_VColor", "v_UV1", "v_Unused"].map(String::from);
        let p = translate_mesh(src, &names, false).unwrap();
        assert_eq!(p.samplers, ["ColorTexture", "NormalTexture"]);
        assert!(p.wgsl.contains("@location(0)") && p.wgsl.contains("@location(2)") && p.wgsl.contains("@location(3)"), "{}", p.wgsl);
        assert!(translate_mesh(src, &names[1..], false).is_err(), "an unbound varying fails");
    }

    #[test]
    fn in_parameters_are_not_declarations() {
        let src = "varying vec2 v; uniform sampler2D s; float f(in float y, in float x) { return atan(y, x); }\
            void main() { gl_FragColor = texture2D(s, v) * f(1.0, 2.0); }";
        translate(src).unwrap();
    }

    #[test]
    fn unsupported_inputs_fail_visibly() {
        assert!(translate("varying vec2 a; varying vec2 b; uniform sampler2D s; void main(){gl_FragColor=texture2D(s,a+b);}").is_err());
        assert!(translate("varying vec2 v; uniform sampler2D s; void main(){gl_FragColor=texture2D(s,gl_FragCoord.xy);}").is_err());
        assert!(translate("varying vec2 v; uniform bool flip; uniform sampler2D s; void main(){gl_FragColor=texture2D(s,v);}").is_err());
    }
}
