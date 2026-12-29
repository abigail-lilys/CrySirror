// SPDX-License-Identifier: MPL-2.0
//! OpenGL ES / desktop GLSL vertex and fragment programs translated to WGSL
//! for wgpu hosts.
//!
//! Each stage is rewritten into Vulkan GLSL with explicit interfaces, then
//! parsed, validated and emitted as WGSL by Naga on every host.
//!
//! Contract of the translated program:
//! - Loose uniforms of both stages form one std140 block at group
//!   [`UNIFORM_GROUP`] binding 0, described by [`Program::uniforms`]. Scalar
//!   and short-vector arrays use a 16-byte element stride; booleans are
//!   32-bit integers.
//! - Each sampler uniform becomes a texture at group [`TEXTURE_GROUP`]
//!   binding `2k` and a sampler at `2k + 1`, in first-declaration order.
//! - Vertex attributes take locations in declaration order; varyings take
//!   the same location in both stages, in vertex declaration order. The
//!   fragment colour (`gl_FragColor`, `gl_FragData[0]` or one `out vec4`) is
//!   location 0.
//! - Clip-space depth is remapped from GL's [-w, w] to [0, w]. The
//!   framebuffer keeps GL's orientation only for `gl_FragCoord`, which reads
//!   the [`FRAMEBUFFER_HEIGHT`] uniform the host must fill; programs written
//!   for a top-left framebuffer ([`translate_top_left`], the kzgpu and
//!   Vulkan convention) read the device's `gl_FragCoord` unchanged.
//! Struct uniforms, sampler parameters of user functions and other
//! interface blocks are rejected with an error.
use crate::glsl_filter::{
    PRECISION, RESERVED_450, Scalar, Tok, lex, next_non_space, render, std140, type_info,
};
use anyhow::{Context, Result, bail, ensure};

pub const UNIFORM_GROUP: u32 = 0;
pub const TEXTURE_GROUP: u32 = 1;
/// Uniform added when a fragment stage reads `gl_FragCoord`.
pub const FRAMEBUFFER_HEIGHT: &str = "crs_framebuffer_height";

#[derive(Clone, Debug, PartialEq)]
pub struct Uniform {
    pub name: String,
    pub ty: Scalar,
    /// The source declared a `bool`; it is stored as a 32-bit integer.
    pub boolean: bool,
    pub components: u32,
    pub columns: u32,
    pub count: u32,
    pub offset: u32,
    pub stride: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureKind {
    D2,
    Cube,
    D3,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Texture {
    pub name: String,
    pub kind: TextureKind,
    pub texture_binding: u32,
    pub sampler_binding: u32,
}
#[derive(Clone, Debug)]
pub struct Program {
    pub vertex_wgsl: String,
    pub fragment_wgsl: String,
    /// Vertex attributes with their locations.
    pub attributes: Vec<(String, u32)>,
    /// Scalar type and component count of each attribute, in the same order.
    pub attribute_types: Vec<(Scalar, u32)>,
    pub uniforms: Vec<Uniform>,
    /// Size of the uniform block (a multiple of 16, at least 16).
    pub block_size: u32,
    pub textures: Vec<Texture>,
}

#[derive(Default)]
struct Shared {
    uniforms: Vec<(String, String, u32)>,
    textures: Vec<(String, TextureKind)>,
    varyings: Vec<(String, String)>,
    attributes: Vec<(String, String)>,
    frag_coord: bool,
    top_left: bool,
}

enum Profile {
    Es,
    Desktop,
}

fn version(toks: &[Tok]) -> Result<Profile> {
    for t in toks {
        if let Tok::Directive(d) = t {
            let t = d.trim_start_matches('#').trim();
            if let Some(rest) = t.strip_prefix("version") {
                let mut it = rest.split_whitespace();
                let n: u32 = it.next().context("#version")?.parse().context("#version")?;
                let es = it.next() == Some("es");
                return Ok(if es || n == 100 { Profile::Es } else { Profile::Desktop });
            }
        }
    }
    Ok(Profile::Es)
}

fn at_statement_start(body: &[Tok]) -> bool {
    body.iter()
        .rev()
        .find(|t| **t != Tok::Space)
        .is_none_or(|t| matches!(t, Tok::Punct(p) if p == ";" || p == "}") || matches!(t, Tok::Directive(_)))
}

/// One declaration after its storage qualifier: (type, [(name, count)]).
fn declaration(toks: &[Tok], i: &mut usize) -> Result<(String, Vec<(String, u32)>)> {
    let mut decl = Vec::new();
    while *i < toks.len() && toks[*i] != Tok::Punct(";".into()) {
        match &toks[*i] {
            Tok::Ident(v)
                if PRECISION.contains(&v.as_str())
                    || ["flat", "smooth", "highp", "invariant", "centroid"].contains(&v.as_str()) => {}
            Tok::Space | Tok::Directive(_) => {}
            t => decl.push(t.clone()),
        }
        *i += 1;
    }
    *i += 1;
    // layout(...) qualifiers of ES 3.00 sources are replaced.
    if matches!(decl.first(), Some(Tok::Ident(l)) if l == "layout") {
        let close = decl
            .iter()
            .position(|t| *t == Tok::Punct(")".into()))
            .context("layout qualifier")?;
        decl.drain(..=close);
    }
    let Some(Tok::Ident(ty)) = decl.first().cloned() else {
        bail!("malformed declaration")
    };
    ensure!(
        decl.get(1) != Some(&Tok::Punct("{".into())),
        "interface blocks are not supported"
    );
    let mut names = Vec::new();
    let mut k = 1;
    while k < decl.len() {
        if let Tok::Ident(n) = &decl[k] {
            let mut count = 1;
            if decl.get(k + 1) == Some(&Tok::Punct("[".into())) {
                let Some(Tok::Num(c)) = decl.get(k + 2) else {
                    bail!("array length of {n} must be a literal")
                };
                count = c.parse().context("array length")?;
                ensure!((1..=4096).contains(&count), "array length {count}");
                k += 3;
            }
            names.push((n.clone(), count));
        } else if decl[k] == Tok::Punct("=".into()) {
            bail!("initialised interface declarations are not supported");
        }
        k += 1;
    }
    Ok((ty, names))
}

const TEXTURE_CALLS: [(&str, &str); 10] = [
    ("texture2D", "texture"),
    ("texture2DLod", "textureLod"),
    ("texture2DProj", "textureProj"),
    ("texture2DProjLod", "textureProjLod"),
    ("textureCube", "texture"),
    ("textureCubeLod", "textureLod"),
    ("texture2DLodEXT", "textureLod"),
    ("texture2DGradEXT", "textureGrad"),
    ("textureCubeLodEXT", "textureLod"),
    ("texture3D", "texture"),
];
/// Extensions whose features are core in the rewritten versions.
const CORE_EXTENSIONS: [&str; 4] = [
    "GL_OES_standard_derivatives",
    "GL_EXT_shader_texture_lod",
    "GL_EXT_frag_depth",
    "GL_EXT_draw_buffers",
];

/// Rewrite one stage's body; declarations go into `shared`.
fn rewrite(src: &str, vertex: bool, shared: &mut Shared) -> Result<(Profile, Vec<Tok>, bool)> {
    ensure!(src.len() <= 1 << 20, "program larger than 1 MiB");
    let toks = lex(src)?;
    let profile = version(&toks)?;
    let mut body = Vec::new();
    let mut frag_out = false;
    let mut depth = 0i32;
    let mut i = 0;
    while i < toks.len() {
        match &toks[i] {
            Tok::Directive(d) => {
                let t = d.trim_start_matches('#').trim();
                let core = t.starts_with("extension")
                    && CORE_EXTENSIONS.iter().any(|e| t.contains(e));
                if !(t.starts_with("version") || core) {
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
            Tok::Ident(w)
                if depth == 0
                    && ["uniform", "attribute", "varying", "in", "out", "layout"].contains(&w.as_str())
                    && at_statement_start(&body) =>
            {
                let mut kind = w.clone();
                if kind == "layout" {
                    // layout(...) <storage> ...
                    let close = (i..toks.len())
                        .find(|&x| toks[x] == Tok::Punct(")".into()))
                        .context("layout qualifier")?;
                    let q = next_non_space(&toks, close + 1);
                    let Some(Tok::Ident(storage)) = toks.get(q) else {
                        bail!("layout qualifier without storage")
                    };
                    if storage == "precision" || !["uniform", "in", "out"].contains(&storage.as_str()) {
                        bail!("layout qualifier on {storage}");
                    }
                    kind = storage.clone();
                    i = q;
                }
                i += 1;
                let (ty, names) = declaration(&toks, &mut i)?;
                let kind = match (kind.as_str(), vertex) {
                    ("attribute", true) | ("in", true) => "attribute",
                    ("varying", true) | ("out", true) => "varying",
                    ("varying", false) | ("in", false) => "varying",
                    ("out", false) => "fragment output",
                    ("uniform", _) => "uniform",
                    _ => bail!("{kind} declaration in this stage"),
                };
                match kind {
                    "uniform" => {
                        let texture = match ty.as_str() {
                            "sampler2D" => Some(TextureKind::D2),
                            "samplerCube" => Some(TextureKind::Cube),
                            "sampler3D" => Some(TextureKind::D3),
                            t if t.starts_with("sampler") || t.starts_with("isampler") || t.starts_with("usampler") => {
                                bail!("sampler type {t} is not supported")
                            }
                            _ => None,
                        };
                        for (n, count) in names {
                            if let Some(k) = texture {
                                ensure!(count == 1, "sampler arrays are not supported");
                                match shared.textures.iter().find(|(m, _)| *m == n) {
                                    Some((_, prev)) => ensure!(*prev == k, "sampler {n} redeclared"),
                                    None => shared.textures.push((n, k)),
                                }
                                continue;
                            }
                            ensure!(ty == "bool" || type_info(&ty).is_some(), "uniform type {ty} is not supported");
                            ensure!(ty != "bool" || count == 1, "boolean uniform arrays are not supported");
                            match shared.uniforms.iter().find(|(m, _, _)| *m == n) {
                                Some((_, t, c)) => ensure!(*t == ty && *c == count, "uniform {n} redeclared"),
                                None => shared.uniforms.push((n, ty.clone(), count)),
                            }
                        }
                    }
                    "attribute" => {
                        for (n, count) in names {
                            ensure!(count == 1 && type_info(&ty).is_some(), "attribute {n} type {ty}");
                            shared.attributes.push((n, ty.clone()));
                        }
                    }
                    "varying" => {
                        for (n, count) in names {
                            ensure!(count == 1 && type_info(&ty).is_some_and(|t| t.0 == Scalar::Float), "varying {n} type {ty}");
                            match shared.varyings.iter().find(|(m, _)| *m == n) {
                                Some((_, t)) => ensure!(*t == ty, "varying {n} type differs between stages"),
                                None if vertex => shared.varyings.push((n, ty.clone())),
                                None => bail!("varying {n} is not written by the vertex stage"),
                            }
                        }
                    }
                    _ => {
                        ensure!(ty == "vec4" && names.len() == 1 && !frag_out, "fragment output must be one vec4");
                        body.push(Tok::Directive(format!("#define {} crs_frag_color", names[0].0)));
                        frag_out = true;
                    }
                }
            }
            Tok::Ident(w) if w == "gl_FragColor" || w == "gl_FragData" => {
                ensure!(!vertex, "{w} in a vertex stage");
                if w == "gl_FragData" {
                    let j = next_non_space(&toks, i + 1);
                    let k = next_non_space(&toks, j + 1);
                    let l = next_non_space(&toks, k + 1);
                    ensure!(
                        toks.get(j) == Some(&Tok::Punct("[".into()))
                            && toks.get(k) == Some(&Tok::Num("0".into()))
                            && toks.get(l) == Some(&Tok::Punct("]".into())),
                        "only gl_FragData[0] is supported"
                    );
                    i = l + 1;
                } else {
                    i += 1;
                }
                body.push(Tok::Ident("crs_frag_color".into()));
                frag_out = true;
            }
            Tok::Ident(w) if w == "gl_FragCoord" => {
                ensure!(!vertex, "gl_FragCoord in a vertex stage");
                shared.frag_coord = true;
                body.push(Tok::Ident("crs_frag_coord".into()));
                i += 1;
            }
            Tok::Ident(w) if w == "main" && depth == 0 && vertex => {
                body.push(Tok::Ident("crs_user_main".into()));
                i += 1;
            }
            Tok::Ident(w) if TEXTURE_CALLS.iter().any(|(f, _)| f == w) => {
                let to = TEXTURE_CALLS.iter().find(|(f, _)| f == w).unwrap().1;
                body.push(Tok::Ident(to.into()));
                i += 1;
            }
            Tok::Ident(w) if shared.textures.iter().any(|(n, _)| n == w) => {
                let kind = shared.textures.iter().find(|(n, _)| n == w).unwrap().1;
                let ty = match kind {
                    TextureKind::D2 => "sampler2D",
                    TextureKind::Cube => "samplerCube",
                    TextureKind::D3 => "sampler3D",
                };
                for t in [
                    Tok::Ident(ty.into()),
                    Tok::Punct("(".into()),
                    Tok::Ident(format!("crs_t_{w}")),
                    Tok::Punct(",".into()),
                    Tok::Ident(format!("crs_s_{w}")),
                    Tok::Punct(")".into()),
                ] {
                    body.push(t);
                }
                i += 1;
            }
            Tok::Ident(w)
                if shared
                    .uniforms
                    .iter()
                    .any(|(n, t, _)| n == w && t == "bool") =>
            {
                for t in [
                    Tok::Punct("(".into()),
                    Tok::Ident(w.clone()),
                    Tok::Punct("!=".into()),
                    Tok::Num("0".into()),
                    Tok::Punct(")".into()),
                ] {
                    body.push(t);
                }
                i += 1;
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
    ensure!(vertex || frag_out, "fragment stage writes no colour");
    Ok((profile, body, frag_out))
}

/// Scalar and short-vector arrays become 16-byte element arrays; each
/// indexed use reads its leading components.
fn widen(body: Vec<Tok>, shared: &Shared) -> Result<Vec<Tok>> {
    let widened: Vec<(&str, &str)> = shared
        .uniforms
        .iter()
        .filter(|(_, ty, count)| {
            *count > 1 && matches!(ty.as_str(), "float" | "vec2" | "vec3" | "int" | "ivec2" | "ivec3")
        })
        .map(|(n, ty, _)| {
            (n.as_str(), match ty.as_str() {
                "float" | "int" => ".x",
                "vec2" | "ivec2" => ".xy",
                _ => ".xyz",
            })
        })
        .collect();
    if widened.is_empty() {
        return Ok(body);
    }
    let mut out = Vec::with_capacity(body.len());
    let mut pending: Vec<(i32, &str)> = Vec::new();
    let mut depth = 0i32;
    for (k, t) in body.iter().enumerate() {
        match t {
            Tok::Ident(n) => {
                if let Some((_, swz)) = widened.iter().find(|(w, _)| w == n) {
                    let j = next_non_space(&body, k + 1);
                    ensure!(body.get(j) == Some(&Tok::Punct("[".into())), "uniform array {n} must be indexed");
                    pending.push((depth, swz));
                }
                out.push(t.clone());
            }
            Tok::Punct(p) if p == "[" => {
                depth += 1;
                out.push(t.clone());
            }
            Tok::Punct(p) if p == "]" => {
                depth -= 1;
                out.push(t.clone());
                if pending.last().is_some_and(|(d, _)| *d == depth) {
                    out.push(Tok::Punct(pending.pop().unwrap().1.into()));
                }
            }
            _ => out.push(t.clone()),
        }
    }
    Ok(out)
}

fn layout(shared: &Shared) -> (Vec<Uniform>, u32) {
    let mut out = Vec::new();
    let mut offset = 0u32;
    for (name, ty, count) in &shared.uniforms {
        let boolean = ty == "bool";
        let (scalar, components, columns) = type_info(if boolean { "int" } else { ty }).unwrap();
        let (align, size, stride) = std140(components, columns, *count > 1);
        offset = offset.next_multiple_of(align);
        out.push(Uniform {
            name: name.clone(),
            ty: scalar,
            boolean,
            components,
            columns,
            count: *count,
            offset,
            stride,
        });
        offset += if *count > 1 { stride * count } else { size };
    }
    (out, offset.next_multiple_of(16).max(16))
}

fn source(profile: &Profile, vertex: bool, body: &[Tok], shared: &Shared, frag_out: bool) -> String {
    let mut g = String::from(match profile {
        Profile::Es => "#version 310 es\n",
        Profile::Desktop => "#version 450\n",
    });
    if !vertex {
        // ES 1.00 and 3.00 fragment stages declare their own float precision.
        g.push_str("precision highp int;\n");
    }
    if !shared.uniforms.is_empty() {
        g.push_str(&format!("layout(std140, set = {UNIFORM_GROUP}, binding = 0) uniform CrsUniforms {{\n"));
        for (name, ty, count) in &shared.uniforms {
            let arrayed = *count > 1;
            let ty = match ty.as_str() {
                "bool" => "int",
                "float" | "vec2" | "vec3" if arrayed => "vec4",
                "int" | "ivec2" | "ivec3" if arrayed => "ivec4",
                t => t,
            };
            let suffix = if arrayed { format!("[{count}]") } else { String::new() };
            g.push_str(&format!("    highp {ty} {name}{suffix};\n"));
        }
        g.push_str("};\n");
    }
    for (k, (name, kind)) in shared.textures.iter().enumerate() {
        let ty = match kind {
            TextureKind::D2 => "texture2D",
            TextureKind::Cube => "textureCube",
            TextureKind::D3 => "texture3D",
        };
        g.push_str(&format!(
            "layout(set = {TEXTURE_GROUP}, binding = {}) uniform highp {ty} crs_t_{name};\n\
             layout(set = {TEXTURE_GROUP}, binding = {}) uniform highp sampler crs_s_{name};\n",
            2 * k,
            2 * k + 1
        ));
    }
    if vertex {
        for (k, (name, ty)) in shared.attributes.iter().enumerate() {
            g.push_str(&format!("layout(location = {k}) in highp {ty} {name};\n"));
        }
    }
    let storage = if vertex { "out" } else { "in" };
    for (k, (name, ty)) in shared.varyings.iter().enumerate() {
        g.push_str(&format!("layout(location = {k}) {storage} highp {ty} {name};\n"));
    }
    if !vertex && frag_out {
        g.push_str("layout(location = 0) out highp vec4 crs_frag_color;\n");
    }
    if !vertex && shared.frag_coord && shared.top_left {
        g.push_str("#define crs_frag_coord gl_FragCoord\n");
    } else if !vertex && shared.frag_coord {
        g.push_str(&format!(
            "#define crs_frag_coord vec4(gl_FragCoord.x, {FRAMEBUFFER_HEIGHT} - gl_FragCoord.y, gl_FragCoord.zw)\n"
        ));
    }
    g.push_str(&render(body));
    if vertex {
        g.push_str(
            "\nvoid main() {\n    crs_user_main();\n    gl_Position.z = (gl_Position.z + gl_Position.w) * 0.5;\n}\n",
        );
    }
    g
}

pub(crate) fn module(g: &str, vertex: bool) -> Result<naga::Module> {
    // ES syntax is already lowered to Vulkan GLSL. Use the core profile.
    let normalized = g.replacen("#version 310 es\n", "#version 450\n", 1);
    // Vulkan GLSL has no ES precision classes. In particular Naga rejects
    // qualifiers on members of the generated std140 block. Strip tokens,
    // leaving identifiers containing "highp" and preprocessor lines intact.
    let mut tokens = lex(&normalized)?;
    let mut declaration = false;
    for token in &mut tokens {
        if matches!(token, Tok::Ident(name) if name == "precision") {
            declaration = true;
        }
        if declaration {
            declaration = !matches!(token, Tok::Punct(p) if p == ";");
            *token = Tok::Space;
        } else if matches!(token, Tok::Ident(name) if PRECISION.contains(&name.as_str())) {
            *token = Tok::Space;
        }
    }
    ensure!(!declaration, "unterminated precision declaration");
    let normalized = render(&tokens);
    let g = normalized.as_str();
    let stage = if vertex { naga::ShaderStage::Vertex } else { naga::ShaderStage::Fragment };
    naga::front::glsl::Frontend::default()
        .parse(&naga::front::glsl::Options::from(stage), g)
        .map_err(|e| anyhow::anyhow!("GLSL: {}", e.emit_to_string(g)))
}

fn wgsl(g: &str, vertex: bool) -> Result<String> {
    let module = module(g, vertex)?;
    let validate = |m: &naga::Module| {
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(m)
    };
    let info = validate(&module).map_err(|e| anyhow::anyhow!("program: {}", e.emit_to_string(g)))?;
    let out = naga::back::wgsl::write_string(&module, &info, naga::back::wgsl::WriterFlags::empty())
        .map_err(|e| anyhow::anyhow!("program: {e}"))?;
    // The device compiles the WGSL text; check it as the device will.
    let reparsed = naga::front::wgsl::parse_str(&out)
        .map_err(|e| anyhow::anyhow!("program WGSL: {}", e.emit_to_string(&out)))?;
    validate(&reparsed).map_err(|e| anyhow::anyhow!("program WGSL: {}", e.emit_to_string(&out)))?;
    Ok(out)
}

/// Translate a vertex and fragment stage pair.
pub fn translate(vertex: &str, fragment: &str) -> Result<Program> {
    translate_with(vertex, fragment, false)
}
/// Translate a pair written for a framebuffer whose `gl_FragCoord` origin is
/// the top-left corner; no [`FRAMEBUFFER_HEIGHT`] uniform is added.
pub fn translate_top_left(vertex: &str, fragment: &str) -> Result<Program> {
    translate_with(vertex, fragment, true)
}

/// Exact Canvas modules for offline DKSH/GXP compilation. Use the target
/// frontend even on a workstation: the library keys include the WGSL bytes.
pub fn translate_console(vertex: &str, fragment: &str) -> Result<Program> {
    translate_top_left(vertex, fragment)
}
mod console_variant;
pub use console_variant::{ConsoleLiterals, translate_console_variant};

fn translate_with(vertex: &str, fragment: &str, top_left: bool) -> Result<Program> {
    translate_inner(vertex, fragment, top_left, None)
}

fn translate_inner(vertex: &str, fragment: &str, top_left: bool, literals: Option<&mut ConsoleLiterals>) -> Result<Program> {
    let mut shared = Shared { top_left, ..Shared::default() };
    let (vp, mut vbody, _) = rewrite(vertex, true, &mut shared)?;
    let (fp, mut fbody, frag_out) = rewrite(fragment, false, &mut shared)?;
    if let Some(literals) = literals {
        literals.lift(&mut vbody)?;
        literals.lift(&mut fbody)?;
        literals.declare(&mut shared)?;
    }
    if shared.frag_coord && !top_left && !shared.uniforms.iter().any(|(n, _, _)| n == FRAMEBUFFER_HEIGHT) {
        shared.uniforms.push((FRAMEBUFFER_HEIGHT.into(), "float".into(), 1));
    }
    ensure!(shared.textures.len() <= 16, "program uses more than 16 samplers");
    ensure!(shared.attributes.len() <= 16, "program uses more than 16 attributes");
    ensure!(shared.varyings.len() <= 15, "program uses more than 15 varyings");
    let vbody = widen(vbody, &shared)?;
    let fbody = widen(fbody, &shared)?;
    let vg = source(&vp, true, &vbody, &shared, false);
    let fg = source(&fp, false, &fbody, &shared, frag_out);
    let vertex_wgsl = wgsl(&vg, true).context("vertex stage")?;
    let fragment_wgsl = wgsl(&fg, false).context("fragment stage")?;
    let (uniforms, block_size) = layout(&shared);
    Ok(Program {
        vertex_wgsl,
        fragment_wgsl,
        attributes: shared
            .attributes
            .iter()
            .enumerate()
            .map(|(k, (n, _))| (n.clone(), k as u32))
            .collect(),
        attribute_types: shared
            .attributes
            .iter()
            .map(|(_, ty)| {
                let (scalar, components, _) = type_info(ty).unwrap();
                (scalar, components)
            })
            .collect(),
        uniforms,
        block_size,
        textures: shared
            .textures
            .iter()
            .enumerate()
            .map(|(k, (name, kind))| Texture {
                name: name.clone(),
                kind: *kind,
                texture_binding: 2 * k as u32,
                sampler_binding: 2 * k as u32 + 1,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // wamsoft/krkrgles 84b98bf21d8be6899c8a8abc4f4acd17f5688463 GLTexture.cpp.
    const DRAWER_VS: &str = "attribute vec2 a_position;attribute vec2 a_texCoord;varying vec2 v_texCoord;\
        void main(){gl_Position = vec4( a_position, 0.0, 1.0 );v_texCoord = a_texCoord;}";
    const DRAWER_FS: &str = "precision mediump float;varying vec2 v_texCoord;uniform sampler2D s_texture;\
        uniform float a_opacity;void main(){vec4 color = texture2D( s_texture, v_texCoord );color.a *= a_opacity;gl_FragColor = color;}";

    #[test]
    fn es100_texture_drawer() {
        let p = translate(DRAWER_VS, DRAWER_FS).unwrap();
        assert_eq!(p.attributes, [("a_position".into(), 0), ("a_texCoord".into(), 1)]);
        assert_eq!(p.uniforms.len(), 1);
        assert_eq!(p.block_size, 16);
        assert_eq!(p.textures[0].name, "s_texture");
        assert!(p.fragment_wgsl.contains("@group(1) @binding(1)"), "{}", p.fragment_wgsl);
        assert!(p.vertex_wgsl.contains("@vertex"), "{}", p.vertex_wgsl);
    }

    #[test]
    fn es300_loops_uniform_arrays_and_bool() {
        let vs = "#version 300 es\nin vec2 a_position;\nin vec2 a_texCoord;\nout vec2 v_uv;\n\
            void main() { gl_Position = vec4(a_position, 0.0, 1.0); v_uv = a_texCoord; }";
        let fs = "#version 300 es\nprecision highp float;\nuniform sampler2D s_tex;\nuniform int u_count;\n\
            uniform int u_ops[32];\nuniform vec4 u_params[32];\nuniform bool u_flip;\nin vec2 v_uv;\nout vec4 fragColor;\n\
            void main() { vec4 c = texture(s_tex, v_uv); for (int i = 0; i < u_count; i++) { if (u_ops[i] == 1) c += u_params[i]; }\
            if (u_flip) c = c.bgra; fragColor = c * (gl_FragCoord.y > 1.0 ? 1.0 : 0.5); }";
        let p = translate(vs, fs).unwrap();
        let names: Vec<_> = p.uniforms.iter().map(|u| (u.name.as_str(), u.offset)).collect();
        assert_eq!(
            names,
            [("u_count", 0), ("u_ops", 16), ("u_params", 528), ("u_flip", 1040), (FRAMEBUFFER_HEIGHT, 1044)]
        );
        assert!(p.uniforms[3].boolean);
    }

    // wamsoft/krkrgles GLClip.cpp mask composite and GLEffect.cpp blur.
    #[test]
    fn krkrgles_mask_and_blur_programs() {
        let mask = "precision mediump float;varying vec2 v_texCoord;uniform sampler2D s_texture;uniform sampler2D s_mask;\
            uniform vec2 u_res;uniform vec4 u_maskRect;uniform vec2 u_maskUV;uniform int u_useMask;\
            void main(){vec4 color = texture2D(s_texture, v_texCoord);if (u_useMask != 0) {\
            vec2 pixel = vec2(v_texCoord.x * u_res.x, (1.0 - v_texCoord.y) * u_res.y);vec2 m = (pixel - u_maskRect.xy) / u_maskRect.zw;\
            float a = 0.0;if (m.x >= 0.0 && m.x <= 1.0 && m.y >= 0.0 && m.y <= 1.0) {\
            a = texture2D(s_mask, vec2(m.x * u_maskUV.x, (1.0 - m.y) * u_maskUV.y)).a;}color.a *= a;}gl_FragColor = color;}";
        let p = translate(DRAWER_VS, mask).unwrap();
        assert_eq!(p.textures.len(), 2);
        assert_eq!(p.uniforms.iter().map(|u| u.offset).collect::<Vec<_>>(), [0, 16, 32, 40]);
        let vs = "#version 300 es\nin vec2 a_position;\nin vec2 a_texCoord;\nout vec2 v_uv;\n\
            void main() {\n  gl_Position = vec4(a_position, 0.0, 1.0);\n  v_uv = a_texCoord;\n}\n";
        let blur = "#version 300 es\nprecision highp float;\nuniform sampler2D s_tex;\nuniform vec2 u_dir;\nuniform int u_radius;\n\
            uniform float u_weights[129];\nin vec2 v_uv;\nout vec4 fragColor;\nvoid main() {\n  vec4 sum = vec4(0.0);\n\
            for (int i = -64; i <= 64; i++) {\n    if (i < -u_radius || i > u_radius) continue;\n\
            sum += texture(s_tex, v_uv + u_dir * float(i)) * u_weights[i + u_radius];\n  }\n  fragColor = sum;\n}\n";
        let p = translate(vs, blur).unwrap();
        assert_eq!(p.uniforms[2].stride, 16);
        assert_eq!(p.block_size, 16 + 129 * 16);
    }

    #[test]
    fn top_left_frag_coord_adds_no_height_uniform() {
        let fs = "precision mediump float;varying vec2 v_texCoord;uniform float a_opacity;\
            void main(){gl_FragColor = vec4(gl_FragCoord.xy / 4.0, v_texCoord.x, a_opacity);}";
        let p = translate_top_left(DRAWER_VS, fs).unwrap();
        assert_eq!(p.uniforms.len(), 1);
        assert_eq!(p.attribute_types, [(Scalar::Float, 2), (Scalar::Float, 2)]);
        let p = translate(DRAWER_VS, fs).unwrap();
        assert_eq!(p.uniforms.last().unwrap().name, FRAMEBUFFER_HEIGHT);
    }

    #[test]
    fn unsupported_inputs_fail_visibly() {
        assert!(translate(DRAWER_VS, "precision mediump float; void main(){}").is_err());
        assert!(translate(DRAWER_VS, "precision mediump float; struct S{float a;}; uniform S s; void main(){gl_FragColor=vec4(s.a);}").is_err());
        assert!(translate(DRAWER_VS, "precision mediump float; varying vec2 other; void main(){gl_FragColor=vec4(other,0.,1.);}").is_err());
    }
}
