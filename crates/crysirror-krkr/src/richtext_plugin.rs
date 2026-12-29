// SPDX-License-Identifier: MPL-2.0
//! krkr_richtext.dll: the `RichText` classes, the Layer drawing extension
//! and `RichTextRender` over the shared `crysirror_richtext` capability.
//! Reference: wamsoft/krkr_richtext @ fea1dbd6 (src/main.cpp,
//! src/RichTextRender.hpp), complete source inspected. Only TJS argument,
//! object and layer-buffer semantics live here; layout, shaping, tags,
//! timing, glyph rasterisation and the atlas are shared.
//!
//! Layer pixels follow the original: draws composite into the layer's image
//! with the shared CPU glyph renderer (source-over on straight alpha), and the
//! result replaces the image through the shared image job.
use crate::natives::{Rt, object_arg, this_of};
use crysirror_core::{
    image_processing::{ImageInput, RgbaImage},
    service::{FontJob, FontLoadSource, FontLoadSpec, FontLoadState},
    state::ClientId,
};
use crysirror_richtext::{
    appearance::Appearance,
    atlas::{Atlas, CopyRect},
    font::{Bidi, Face, Fonts, TextStyle},
    paragraph::{BreakStrategy, HAlign, Paragraph, VAlign},
    render::{self, Canvas, CanvasTarget, GlyphRenderer},
    shape::TextLayout,
    styled::{StyledLayout, WritingMode},
    tags::Callbacks,
    textrender::{Character, Hooks, TextRender},
};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};
use std::{collections::BTreeMap, sync::Arc};

enum Obj {
    Style(TextStyle),
    Appearance(Appearance),
    Layout(TextLayout),
    Paragraph(Paragraph),
    Styled(StyledLayout),
    Atlas(Atlas),
    Render(Box<TextRender>),
}

struct Load {
    ticket: FontJob,
    name: String,
    variable: Option<(u16, bool)>,
    key: String,
}

#[derive(Default)]
pub(crate) struct State {
    fonts: Option<Fonts>,
    objs: BTreeMap<usize, Obj>,
    /// LayerExRichText renderers (glyph mask caches), per layer.
    layers: BTreeMap<usize, GlyphRenderer>,
    /// Loaded font sources (`path:index`) and their published aliases.
    loaded: BTreeMap<String, crysirror_core::service::FontInfo>,
    pending: Option<Load>,
    /// Class constructors, for `clone` (instances must come from `new`).
    classes: BTreeMap<&'static str, H>,
}

impl State {
    pub(crate) fn invalidate(&mut self, h: H) {
        self.objs.remove(&h.0);
        self.layers.remove(&h.0);
    }
}

fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(e.to_string())
}

fn arg(a: &[V], i: usize) -> Result<&V> {
    a.get(i).ok_or_else(TjsError::bad_param_count)
}

fn real(a: &[V], i: usize) -> Result<f32> {
    let v = arg(a, i)?.to_real()?;
    if !v.is_finite() {
        return Err(err("non-finite numeric argument"));
    }
    Ok(v as f32)
}

fn real_or(a: &[V], i: usize, d: f32) -> Result<f32> {
    if a.len() > i { real(a, i) } else { Ok(d) }
}

fn int(a: &[V], i: usize) -> Result<i64> {
    arg(a, i)?.to_integer()
}

fn int_or(a: &[V], i: usize, d: i64) -> Result<i64> {
    if a.len() > i { int(a, i) } else { Ok(d) }
}

fn color(a: &[V], i: usize) -> Result<u32> {
    Ok(int(a, i)? as u32)
}

fn text16(a: &[V], i: usize) -> Result<Vec<u16>> {
    Ok(arg(a, i)?.to_tjs_string()?.encode_utf16().collect())
}

fn string(v: &[u16]) -> V {
    V::String(String::from_utf16_lossy(v))
}

fn max_chars(v: i64) -> Option<usize> {
    usize::try_from(v).ok()
}

fn state(rt: &mut Rt) -> &mut State {
    &mut rt.host_mut().richtext
}

fn fonts(rt: &mut Rt) -> Result<&mut Fonts> {
    if rt.host().richtext.fonts.is_none() {
        let lib = rt.host().fonts.library.clone().ok_or_else(|| err("RichText: engine font library absent"))?;
        rt.host_mut().richtext.fonts = Some(Fonts::new(lib));
    }
    rt.host_mut().richtext.fonts.as_mut().ok_or_else(|| err("RichText: fonts are busy in a callback"))
}

fn dict(rt: &mut Rt, fields: &[(&str, V)]) -> V {
    let h = rt.alloc_dictionary_object();
    for (k, v) in fields {
        rt.set_object_member(h, *k, v.clone());
    }
    V::Object(h)
}

fn array(rt: &mut Rt, values: Vec<V>) -> V {
    V::Object(rt.alloc_array_object(values))
}

fn rect(rt: &mut Rt, r: [f32; 4]) -> V {
    let v = r.iter().map(|&n| V::Real(f64::from(n))).collect();
    array(rt, v)
}

macro_rules! get_obj {
    ($rt:expr, $h:expr, $kind:ident, $what:expr) => {
        match $rt.host_mut().richtext.objs.get_mut(&$h.0) {
            Some(Obj::$kind(o)) => o,
            _ => return Err(err(format!("{} is required", $what))),
        }
    };
}

fn handle(a: &[V], i: usize) -> Result<H> {
    object_arg(arg(a, i)?).ok_or_else(|| err("object argument required"))
}

fn style_of(rt: &mut Rt, a: &[V], i: usize) -> Result<TextStyle> {
    let h = handle(a, i)?;
    Ok(get_obj!(rt, h, Style, "style").clone())
}

fn appearance_of(rt: &mut Rt, a: &[V], i: usize) -> Result<Appearance> {
    let h = handle(a, i)?;
    Ok(get_obj!(rt, h, Appearance, "appearance").clone())
}

/// parseStyles/parseAppearances: one instance becomes "default", else the
/// dictionary's members that are instances.
fn named<T: Clone>(rt: &mut Rt, v: &V, pick: fn(&Obj) -> Option<&T>) -> BTreeMap<String, T> {
    let mut out = BTreeMap::new();
    let Some(h) = object_arg(v) else { return out };
    if let Some(t) = rt.host().richtext.objs.get(&h.0).and_then(pick) {
        out.insert("default".to_owned(), t.clone());
        return out;
    }
    for (k, m) in rt.object_members(h) {
        if let Some(t) = object_arg(&m).and_then(|o| rt.host().richtext.objs.get(&o.0)).and_then(pick) {
            out.insert(k, t.clone());
        }
    }
    out
}

fn styles(rt: &mut Rt, v: &V) -> BTreeMap<String, TextStyle> {
    named(rt, v, |o| if let Obj::Style(s) = o { Some(s) } else { None })
}

fn appearances(rt: &mut Rt, v: &V) -> BTreeMap<String, Appearance> {
    named(rt, v, |o| if let Obj::Appearance(s) = o { Some(s) } else { None })
}

// ------------------------------------------------------------ classes

struct Class {
    name: &'static str,
    methods: &'static [&'static str],
    read_only: &'static [&'static str],
    read_write: &'static [&'static str],
}

const STYLE: Class = Class {
    name: "RichText.Style",
    methods: &["setFonts", "setLocale", "clone"],
    read_only: &[],
    read_write: &["fontSize", "fontWeight", "italic", "letterSpacing", "wordSpacing", "scaleX", "skewX", "fontWidth", "bidi"],
};
const APPEARANCE: Class = Class {
    name: "RichText.Appearance",
    methods: &["addFill", "addStroke", "addShadow", "setColor", "addColor", "setOutline", "addOutline", "setShadow", "clear", "clone"],
    read_only: &["isEmpty", "count"],
    read_write: &[],
};
const LAYOUT: Class = Class {
    name: "RichText.Layout",
    methods: &["layout", "clone"],
    read_only: &["width", "height", "ascent", "descent", "charCount"],
    read_write: &[],
};
const PARAGRAPH: Class = Class {
    name: "RichText.ParagraphLayout",
    methods: &["layout", "getLineInfo", "clone"],
    read_only: &["lineCount", "totalHeight", "maxWidth", "totalCharCount"],
    read_write: &["lineSpacing", "breakStrategy"],
};
const STYLED: Class = Class {
    name: "RichText.StyledLayout",
    methods: &["layout", "resolveAllTimings", "calcShowCount", "getKeyWaits", "getResolvedTimings"],
    read_only: &["lineCount", "totalCharCount", "maxWidth", "maxHeight", "isValid", "bounds", "totalRenderDelay"],
    read_write: &["breakStrategy", "writingMode"],
};
const ATLAS: Class = Class {
    name: "RichText.TextureAtlas",
    methods: &["clear", "addLayout", "addParagraphLayout", "addStyledLayout", "commit", "getCopyRects"],
    read_only: &[],
    read_write: &[],
};
const RENDER: Class = Class {
    name: "RichTextRender",
    methods: &[
        "setRenderSize", "setDefault", "setOption", "setFont", "resetFont", "setStyle", "resetStyle", "clear", "render", "newline", "done",
        "drawToLayer", "getCharacters", "getKeyWaits", "getResolvedTimings", "calcShowCount", "calcLineOffset", "getLinkNames",
        "getLinkRects", "getLinkCharacters", "isLinkContains", "getLinkOfPosition",
    ],
    read_only: &["renderOver", "renderLines", "renderCount", "renderDelay", "renderLeft", "renderTop", "renderRight", "renderBottom", "renderText"],
    read_write: &[
        "timeScale", "fontScale", "defaultFace", "defaultFontSize", "defaultBigFontSize", "defaultSmallFontSize", "defaultLineSize",
        "defaultLineSpacing", "defaultPitch", "defaultAlign", "defaultValign", "defaultRubySize", "defaultColor", "defaultShadow",
        "defaultShadowColor", "defaultEdge", "defaultEdgeColor", "defaultBold", "defaultItalic",
    ],
};

fn setup(rt: &mut Rt, t: Option<H>, class: &'static Class, obj: Obj) -> H {
    let h = t
        .map(|h| rt.bound_this(h).unwrap_or(h))
        .filter(|h| *h != rt.global_handle())
        .unwrap_or_else(|| rt.alloc_ordinary_object());
    rt.add_object_class_info(h, class.name);
    for &op in class.methods {
        rt.register_object_native(h, op, move |rt: &mut Rt, t, a: Vec<V>| {
            let h = this_of(rt, t, op)?;
            call(rt, h, op, &a)
        });
    }
    for &k in class.read_only {
        rt.register_object_native_property(
            h,
            k,
            move |rt, t| {
                let h = this_of(rt, t, k)?;
                get(rt, h, k)
            },
            move |_, _, _| Err(err(format!("{k} is read-only"))),
        );
    }
    for &k in class.read_write {
        rt.register_object_native_property(
            h,
            k,
            move |rt, t| {
                let h = this_of(rt, t, k)?;
                get(rt, h, k)
            },
            move |rt, t, v| {
                let h = this_of(rt, t, k)?;
                set(rt, h, k, &v)
            },
        );
    }
    state(rt).objs.insert(h.0, obj);
    h
}

fn class_of(o: &Obj) -> &'static Class {
    match o {
        Obj::Style(_) => &STYLE,
        Obj::Appearance(_) => &APPEARANCE,
        Obj::Layout(_) => &LAYOUT,
        Obj::Paragraph(_) => &PARAGRAPH,
        Obj::Styled(_) => &STYLED,
        Obj::Atlas(_) => &ATLAS,
        Obj::Render(_) => &RENDER,
    }
}

fn clone_obj(rt: &mut Rt, h: H) -> Result<V> {
    let o = match rt.host().richtext.objs.get(&h.0) {
        Some(Obj::Style(s)) => Obj::Style(s.clone()),
        Some(Obj::Appearance(s)) => Obj::Appearance(s.clone()),
        Some(Obj::Layout(s)) => Obj::Layout(s.clone()),
        Some(Obj::Paragraph(s)) => Obj::Paragraph(s.clone()),
        _ => return Err(err("clone of an unknown RichText object")),
    };
    let class = class_of(&o).name;
    let c = *rt.host().richtext.classes.get(class).ok_or_else(|| err("RichText class is not installed"))?;
    let v = rt.construct(V::Object(c), Vec::new())?;
    let n = v.object_handle().ok_or_else(|| err("clone construction"))?;
    state(rt).objs.insert(n.0, o);
    Ok(v)
}

fn bool_v(b: bool) -> V {
    V::Integer(i64::from(b))
}

fn real_v(f: f32) -> V {
    V::Real(f64::from(f))
}

fn get(rt: &mut Rt, h: H, k: &str) -> Result<V> {
    if k == "totalCharCount"
        && let Some(Obj::Paragraph(p)) = rt.host().richtext.objs.get(&h.0)
    {
        let p = p.clone();
        let n = p.total_char_count(fonts(rt)?).map_err(err)?;
        return Ok(V::Integer(n as i64));
    }
    if k == "bounds"
        && let Some(Obj::Styled(s)) = rt.host().richtext.objs.get(&h.0)
    {
        let b = s.bounds;
        return Ok(rect(rt, b));
    }
    let st = &mut rt.host_mut().richtext;
    let Some(o) = st.objs.get_mut(&h.0) else { return Err(err(format!("{k}: RichText object is gone"))) };
    Ok(match (o, k) {
        (Obj::Style(s), _) => match k {
            "fontSize" => real_v(s.font_size),
            "fontWeight" => V::Integer(s.weight.into()),
            "italic" => bool_v(s.italic),
            "letterSpacing" => real_v(s.letter_spacing),
            "wordSpacing" => real_v(s.word_spacing),
            "scaleX" => real_v(s.scale_x),
            "skewX" => real_v(s.skew_x),
            "fontWidth" => real_v(s.font_width),
            "bidi" => V::Integer(s.bidi as i64),
            _ => V::Void,
        },
        (Obj::Appearance(s), "isEmpty") => bool_v(s.is_empty()),
        (Obj::Appearance(s), "count") => V::Integer(s.len() as i64),
        (Obj::Layout(l), _) => match k {
            "width" => real_v(l.width),
            "height" => real_v(l.height()),
            "ascent" => real_v(l.ascent),
            "descent" => real_v(l.descent),
            "charCount" => V::Integer(l.char_count() as i64),
            _ => V::Void,
        },
        (Obj::Paragraph(p), _) => match k {
            "lineCount" => V::Integer(p.lines.len() as i64),
            "totalHeight" => real_v(p.total_height),
            "maxWidth" => real_v(p.max_width),
            "lineSpacing" => real_v(p.line_spacing),
            "breakStrategy" => V::Integer(p.strategy as i64),
            _ => V::Void,
        },
        (Obj::Styled(s), _) => match k {
            "lineCount" => V::Integer(s.line_count() as i64),
            "totalCharCount" => V::Integer(s.total_char_count as i64),
            "maxWidth" => real_v(s.max_width),
            "maxHeight" => real_v(s.max_height),
            "isValid" => bool_v(s.valid),
            "breakStrategy" => V::Integer(s.para.strategy as i64),
            "writingMode" => V::Integer(s.writing_mode as i64),
            "totalRenderDelay" => real_v(s.total_delay()),
            _ => V::Void,
        },
        (Obj::Render(r), _) => render_get(r, k),
        _ => V::Void,
    })
}

fn render_get(r: &mut TextRender, k: &str) -> V {
    let d = &r.default_font;
    match k {
        "renderOver" => bool_v(r.over),
        "renderLines" => V::Integer(r.line_offsets.len() as i64),
        "renderCount" => V::Integer(r.characters.len() as i64),
        "renderDelay" => real_v(r.layout.total_delay()),
        "renderLeft" => real_v(r.bounds[0]),
        "renderTop" => real_v(r.bounds[1]),
        "renderRight" => real_v(r.bounds[2]),
        "renderBottom" => real_v(r.bounds[3]),
        "renderText" => string(&r.text),
        "timeScale" => real_v(r.time_scale),
        "fontScale" => real_v(r.font_scale),
        "defaultFace" => string(&d.face),
        "defaultFontSize" => real_v(d.size),
        "defaultBigFontSize" => real_v(r.big_font_size),
        "defaultSmallFontSize" => real_v(r.small_font_size),
        "defaultLineSize" => real_v(r.default_style.line_size),
        "defaultLineSpacing" => real_v(r.default_style.line_spacing),
        "defaultPitch" => real_v(r.default_style.pitch),
        "defaultAlign" => V::Integer(r.default_style.align.into()),
        "defaultValign" => V::Integer(r.default_style.valign.into()),
        "defaultRubySize" => real_v(r.ruby_size),
        "defaultColor" => V::Integer(d.color.into()),
        "defaultShadow" => bool_v(d.shadow),
        "defaultShadowColor" => V::Integer(d.shadow_color.into()),
        "defaultEdge" => bool_v(d.edge),
        "defaultEdgeColor" => V::Integer(d.edge_color.into()),
        "defaultBold" => bool_v(d.bold),
        "defaultItalic" => bool_v(d.italic),
        _ => V::Void,
    }
}

fn set(rt: &mut Rt, h: H, k: &str, v: &V) -> Result<()> {
    let f = || -> Result<f32> { Ok(v.to_real()? as f32) };
    let i = || v.to_integer();
    let st = &mut rt.host_mut().richtext;
    let Some(o) = st.objs.get_mut(&h.0) else { return Err(err(format!("{k}: RichText object is gone"))) };
    match o {
        Obj::Style(s) => match k {
            "fontSize" => s.font_size = f()?,
            "fontWeight" => s.weight = i()? as u16,
            "italic" => s.italic = v.is_truthy(),
            "letterSpacing" => s.letter_spacing = f()?,
            "wordSpacing" => s.word_spacing = f()?,
            "scaleX" => s.scale_x = f()?,
            "skewX" => s.skew_x = f()?,
            "fontWidth" => s.font_width = f()?,
            "bidi" => s.bidi = Bidi::from_i64(i()?).map_err(err)?,
            _ => {}
        },
        Obj::Paragraph(p) => match k {
            "lineSpacing" => p.line_spacing = f()?,
            "breakStrategy" => p.strategy = BreakStrategy::from_i64(i()?),
            _ => {}
        },
        Obj::Styled(s) => match k {
            "breakStrategy" => s.set_break_strategy(BreakStrategy::from_i64(i()?)),
            "writingMode" => s.writing_mode = WritingMode::from_i64(i()?),
            _ => {}
        },
        Obj::Render(r) => {
            let d = &mut r.default_font;
            match k {
                "timeScale" => r.time_scale = f()?,
                "fontScale" => r.font_scale = f()?,
                "defaultFace" => d.face = v.to_tjs_string()?.encode_utf16().collect(),
                "defaultFontSize" => d.size = f()?,
                "defaultBigFontSize" => r.big_font_size = f()?,
                "defaultSmallFontSize" => r.small_font_size = f()?,
                "defaultLineSize" => r.default_style.line_size = f()?,
                "defaultLineSpacing" => r.default_style.line_spacing = f()?,
                "defaultPitch" => r.default_style.pitch = f()?,
                "defaultAlign" => r.default_style.align = i()? as i32,
                "defaultValign" => r.default_style.valign = i()? as i32,
                "defaultRubySize" => r.ruby_size = f()?,
                "defaultColor" => d.color = i()? as u32,
                "defaultShadow" => d.shadow = v.is_truthy(),
                "defaultShadowColor" => d.shadow_color = i()? as u32,
                "defaultEdge" => d.edge = v.is_truthy(),
                "defaultEdgeColor" => d.edge_color = i()? as u32,
                "defaultBold" => d.bold = v.is_truthy(),
                "defaultItalic" => d.italic = v.is_truthy(),
                _ => {}
            }
        }
        _ => {}
    }
    Ok(())
}

fn strings(rt: &Rt, v: &V, what: &str) -> Result<Vec<String>> {
    let list = object_arg(v).and_then(|h| rt.array_elements(h)).ok_or_else(|| err(format!("{what} must be an array")))?;
    list.iter().map(V::to_tjs_string).collect()
}

fn call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V> {
    let kind = match rt.host().richtext.objs.get(&h.0) {
        Some(o) => class_of(o).name,
        None => return Err(err(format!("{op}: RichText object is gone"))),
    };
    match kind {
        "RichText.Style" => style_call(rt, h, op, a),
        "RichText.Appearance" => appearance_call(rt, h, op, a),
        "RichText.Layout" => layout_call(rt, h, op, a),
        "RichText.ParagraphLayout" => paragraph_call(rt, h, op, a),
        "RichText.StyledLayout" => styled_call(rt, h, op, a),
        "RichText.TextureAtlas" => atlas_call(rt, h, op, a),
        _ => render_call(rt, h, op, a),
    }
}

fn style_call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V> {
    match op {
        "setFonts" => {
            let names = strings(rt, arg(a, 0)?, "fonts")?;
            let c = fonts(rt)?.create_collection(&names);
            get_obj!(rt, h, Style, "style").collection = c;
        }
        "setLocale" => {
            let l = arg(a, 0)?.to_tjs_string()?;
            let id = fonts(rt)?.locale_id(&l);
            get_obj!(rt, h, Style, "style").locale = id;
        }
        _ => return clone_obj(rt, h),
    }
    Ok(V::Void)
}

fn appearance_call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V> {
    if op == "clone" {
        return clone_obj(rt, h);
    }
    let app = get_obj!(rt, h, Appearance, "appearance").clone();
    let mut app = app;
    match op {
        "addFill" => app.add_fill(color(a, 0)?, real_or(a, 1, 0.)?, real_or(a, 2, 0.)?),
        "addStroke" => app.add_stroke(color(a, 0)?, real(a, 1)?, real_or(a, 2, 0.)?, real_or(a, 3, 0.)?),
        "addShadow" => app.add_shadow(color(a, 0)?, real(a, 1)?, real(a, 2)?),
        "setColor" => app.set_color(color(a, 0)?),
        "addColor" => app.add_color(color(a, 0)?, real_or(a, 1, 0.)?, real_or(a, 2, 0.)?),
        "setOutline" => app.set_outline(color(a, 0)?, real(a, 1)?, real_or(a, 2, 0.)?, real_or(a, 3, 0.)?),
        "addOutline" => app.add_outline(color(a, 0)?, real(a, 1)?, real_or(a, 2, 0.)?, real_or(a, 3, 0.)?),
        "setShadow" => app.set_shadow(color(a, 0)?, real(a, 1)?, real(a, 2)?),
        _ => app.clear(),
    }
    *get_obj!(rt, h, Appearance, "appearance") = app;
    Ok(V::Void)
}

fn layout_call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V> {
    if op == "clone" {
        return clone_obj(rt, h);
    }
    let text = text16(a, 0)?;
    let style = style_of(rt, a, 1)?;
    let l = fonts(rt)?.layout(&text, &style).map_err(err)?;
    *get_obj!(rt, h, Layout, "layout") = l;
    Ok(V::Void)
}

fn paragraph_call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V> {
    match op {
        "layout" => {
            let text = text16(a, 0)?;
            let width = real(a, 1)?;
            let style = style_of(rt, a, 2)?;
            let mut p = get_obj!(rt, h, Paragraph, "paragraph").clone();
            let runs = [(0, text.len(), style)];
            p.layout(fonts(rt)?, &text, width, &runs).map_err(err)?;
            *get_obj!(rt, h, Paragraph, "paragraph") = p;
            Ok(V::Void)
        }
        "getLineInfo" => {
            let i = int(a, 0)?;
            let p = get_obj!(rt, h, Paragraph, "paragraph");
            let Some(l) = usize::try_from(i).ok().and_then(|i| p.lines.get(i)).cloned() else {
                return Err(err("line index out of range"));
            };
            Ok(dict(rt, &[
                ("startIndex", V::Integer(l.start as i64)),
                ("endIndex", V::Integer(l.end as i64)),
                ("width", real_v(l.width)),
                ("height", real_v(l.height())),
            ]))
        }
        _ => clone_obj(rt, h),
    }
}

fn timing_list(rt: &mut Rt, t: &[crysirror_richtext::timing::Resolved]) -> V {
    let v = t.iter().map(|r| dict(rt, &[("charIndex", V::Integer(r.index.into())), ("delay", real_v(r.delay))])).collect();
    array(rt, v)
}

fn key_wait_list(rt: &mut Rt, t: &[crysirror_richtext::timing::KeyWait]) -> V {
    let v = t.iter().map(|r| dict(rt, &[("pos", V::Integer(r.index.into())), ("time", real_v(r.delay))])).collect();
    array(rt, v)
}

fn styled_call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V> {
    match op {
        "layout" => {
            if a.len() < 7 {
                return Err(TjsError::bad_param_count());
            }
            let text = text16(a, 0)?;
            let size = (real(a, 1)?, real(a, 2)?);
            let align = (HAlign::from_i64(int(a, 3)?), VAlign::from_i64(int(a, 4)?));
            let s = styles(rt, &a[5]);
            let ap = appearances(rt, &a[6]);
            let spacing = real_or(a, 7, 0.)?;
            let mut sl = std::mem::take(get_obj!(rt, h, Styled, "styledLayout"));
            let r = sl.layout(fonts(rt)?, &text, size, align, &s, &ap, spacing, &mut Callbacks::default());
            *get_obj!(rt, h, Styled, "styledLayout") = sl;
            r.map_err(err)?;
            Ok(V::Void)
        }
        "resolveAllTimings" => {
            let scale = real_or(a, 0, 1.)?;
            let width = int_or(a, 1, 0)? != 0;
            get_obj!(rt, h, Styled, "styledLayout").resolve_timings(scale, width);
            Ok(V::Void)
        }
        "calcShowCount" => {
            let t = real(a, 0)?;
            Ok(V::Integer(get_obj!(rt, h, Styled, "styledLayout").show_count(t) as i64))
        }
        "getKeyWaits" => {
            let k = get_obj!(rt, h, Styled, "styledLayout").key_waits().to_vec();
            Ok(key_wait_list(rt, &k))
        }
        _ => {
            let r = get_obj!(rt, h, Styled, "styledLayout").resolved().to_vec();
            Ok(timing_list(rt, &r))
        }
    }
}

// ------------------------------------------------------------ layer pixels

fn layer_handle(rt: &Rt, v: &V) -> Result<H> {
    let h = object_arg(v).ok_or_else(|| err("argument must be a Layer"))?;
    rt.host().layer(h).map_err(|_| err("argument must be a Layer"))?;
    Ok(h)
}

/// The layer image as ARGB words (straight alpha), as mainImageBufferForWrite.
fn read_layer(rt: &mut Rt, h: H, what: &str) -> Result<([u32; 2], Vec<u32>)> {
    let (size, rgba) = crate::province_ex::pixels(rt, h, what)?;
    let px = rgba.chunks_exact(4).map(|p| u32::from(p[3]) << 24 | u32::from(p[0]) << 16 | u32::from(p[1]) << 8 | u32::from(p[2])).collect();
    Ok((size, px))
}

fn write_layer(rt: &mut Rt, h: H, size: [u32; 2], px: &[u32]) -> Result<()> {
    let bytes: Vec<u8> = px.iter().flat_map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8]).collect();
    let image = RgbaImage::new(ClientId(rt.host().client), size, bytes.into()).map_err(err)?;
    crate::image_api::queue_chain(rt, h, ImageInput::Resource(Arc::new(image)), vec![])?;
    Ok(())
}

/// Draw with `f` into the layer's image, replace it, and answer [x, y, w, h].
fn draw_layer(
    rt: &mut Rt,
    h: H,
    what: &str,
    renderer: Option<GlyphRenderer>,
    f: impl FnOnce(&Fonts, &mut CanvasTarget) -> anyhow::Result<[f32; 4]>,
) -> Result<V> {
    let (size, mut px) = read_layer(rt, h, what)?;
    let mut r = match renderer {
        Some(r) => r,
        None => state(rt).layers.remove(&h.0).unwrap_or_default(),
    };
    fonts(rt)?;
    let fonts = rt.host().richtext.fonts.as_ref().expect("fonts");
    let mut canvas = Canvas { pixels: &mut px, width: size[0] as i32, height: size[1] as i32, stride: size[0] as usize };
    let result = f(fonts, &mut CanvasTarget { renderer: &mut r, canvas: &mut canvas });
    state(rt).layers.insert(h.0, r);
    let b = result.map_err(err)?;
    write_layer(rt, h, size, &px)?;
    let v = rect(rt, b);
    rt.set_resume_value(v.clone());
    Ok(v)
}

fn layer_method(rt: &mut Rt, t: Option<H>, a: Vec<V>, op: &'static str) -> Result<V> {
    let h = this_of(rt, t, op)?;
    let what = format!("Layer.{op}");
    match op {
        "drawTextEx" => {
            let text = text16(&a, 0)?;
            let (x, y) = (real(&a, 1)?, real(&a, 2)?);
            let style = style_of(rt, &a, 3)?;
            let app = appearance_of(rt, &a, 4)?;
            draw_layer(rt, h, &what, None, |f, t| {
                let l = f.layout(&text, &style)?;
                render::draw_layout(t, f, &l, x, y, &app, None)
            })
        }
        "drawParagraph" => {
            let text = text16(&a, 0)?;
            let r = [real(&a, 1)?, real(&a, 2)?, real(&a, 3)?, real(&a, 4)?];
            let align = (HAlign::from_i64(int(&a, 5)?), VAlign::from_i64(int(&a, 6)?));
            let style = style_of(rt, &a, 7)?;
            let app = appearance_of(rt, &a, 8)?;
            draw_layer(rt, h, &what, None, |f, t| {
                let mut p = Paragraph::default();
                p.layout(f, &text, r[2], &[(0, text.len(), style.clone())])?;
                render::draw_paragraph(t, f, &p, r, align, &style, &app, None)
            })
        }
        "drawStyledText" => {
            if a.len() < 9 {
                return Err(TjsError::bad_param_count());
            }
            let text = text16(&a, 0)?;
            let r = [real(&a, 1)?, real(&a, 2)?, real(&a, 3)?, real(&a, 4)?];
            let align = (HAlign::from_i64(int(&a, 5)?), VAlign::from_i64(int(&a, 6)?));
            let s = styles(rt, &a[7]);
            let ap = appearances(rt, &a[8]);
            let spacing = real_or(&a, 9, 0.)?;
            draw_layer(rt, h, &what, None, |f, t| {
                if text.is_empty() {
                    return Ok(r);
                }
                let mut sl = StyledLayout::default();
                sl.layout(f, &text, (r[2], r[3]), align, &s, &ap, spacing, &mut Callbacks::default())?;
                if !sl.valid {
                    return Ok(r);
                }
                render::draw_styled(t, f, &sl, r[0], r[1], None)
            })
        }
        "drawTextLayout" => {
            let lh = handle(&a, 0)?;
            let l = get_obj!(rt, lh, Layout, "textLayout").clone();
            let (x, y) = (real(&a, 1)?, real(&a, 2)?);
            let app = appearance_of(rt, &a, 3)?;
            let max = max_chars(int_or(&a, 4, -1)?);
            draw_layer(rt, h, &what, None, |f, t| render::draw_layout(t, f, &l, x, y, &app, max))
        }
        "drawParagraphLayout" => {
            let ph = handle(&a, 0)?;
            let p = get_obj!(rt, ph, Paragraph, "paraLayout").clone();
            let r = [real(&a, 1)?, real(&a, 2)?, real(&a, 3)?, real(&a, 4)?];
            let align = (HAlign::from_i64(int(&a, 5)?), VAlign::from_i64(int(&a, 6)?));
            let style = style_of(rt, &a, 7)?;
            let app = appearance_of(rt, &a, 8)?;
            let max = max_chars(int_or(&a, 9, -1)?);
            draw_layer(rt, h, &what, None, |f, t| render::draw_paragraph(t, f, &p, r, align, &style, &app, max))
        }
        "drawStyledLayout" => {
            let sh = handle(&a, 0)?;
            let sl = get_obj!(rt, sh, Styled, "styledLayout").clone();
            let (x, y) = (real(&a, 1)?, real(&a, 2)?);
            let max = max_chars(int_or(&a, 3, -1)?);
            draw_layer(rt, h, &what, None, |f, t| render::draw_styled(t, f, &sl, x, y, max))
        }
        "drawRectEx" => {
            let (x, y, w, hh) = (real(&a, 0)?, real(&a, 1)?, real(&a, 2)?, real(&a, 3)?);
            let (fill, stroke, sw) = (color(&a, 4)?, int_or(&a, 5, 0)? as u32, real_or(&a, 6, 0.)?);
            draw_layer(rt, h, &what, None, |_, t| {
                t.canvas.draw_rect(x, y, w, hh, fill, stroke, sw);
                Ok([x, y, w, hh])
            })?;
            rt.set_resume_value(V::Void);
            Ok(V::Void)
        }
        "clearCache" => {
            state(rt).layers.entry(h.0).or_default().clear_cache();
            Ok(V::Void)
        }
        _ => {
            let n = int(&a, 0)?.max(0) as usize;
            state(rt).layers.entry(h.0).or_default().set_cache_max_size(n);
            Ok(V::Void)
        }
    }
}

// ------------------------------------------------------------ atlas

fn copy_rects(rt: &mut Rt, rects: &[CopyRect]) -> V {
    let mut out = Vec::with_capacity(rects.len());
    for r in rects {
        let mut f = vec![
            ("srcX", V::Integer(r.src[0].into())),
            ("srcY", V::Integer(r.src[1].into())),
            ("srcWidth", V::Integer(r.src[2].into())),
            ("srcHeight", V::Integer(r.src[3].into())),
            ("dstX", real_v(r.dst[0])),
            ("dstY", real_v(r.dst[1])),
            ("displayIndex", V::Integer(r.display_index as i64)),
            ("charIndex", V::Integer(r.char_index as i64)),
        ];
        if r.delay >= 0. {
            f.push(("delay", real_v(r.delay)));
        }
        if let Some(l) = r.link {
            f.push(("linkIndex", V::Integer(l as i64)));
        }
        if r.kind != 0 {
            f.push(("kind", V::Integer(r.kind.into())));
        }
        out.push(dict(rt, &f));
    }
    array(rt, out)
}

fn atlas_layer(rt: &Rt, h: H) -> Result<H> {
    rt.object_member(h, "__richtext_layer").object_handle().ok_or_else(|| err("TextureAtlas has no layer"))
}

fn atlas_call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V> {
    fonts(rt)?;
    match op {
        "clear" => {
            get_obj!(rt, h, Atlas, "atlas").clear();
            Ok(V::Void)
        }
        "addLayout" | "addParagraphLayout" | "addStyledLayout" => {
            let src = handle(a, 0)?;
            let mut atlas = std::mem::take(get_obj!(rt, h, Atlas, "atlas"));
            let r = (|| -> Result<bool> {
                match op {
                    "addLayout" => {
                        let l = get_obj!(rt, src, Layout, "layout").clone();
                        let app = appearance_of(rt, a, 1)?;
                        atlas.add_layout(fonts(rt)?, &l, &app).map_err(err)
                    }
                    "addParagraphLayout" => {
                        let p = get_obj!(rt, src, Paragraph, "paraLayout").clone();
                        let style = style_of(rt, a, 1)?;
                        let app = appearance_of(rt, a, 2)?;
                        atlas.add_paragraph(fonts(rt)?, &p, &style, &app).map_err(err)
                    }
                    _ => {
                        let sl = get_obj!(rt, src, Styled, "styledLayout").clone();
                        atlas.add_styled(fonts(rt)?, &sl).map_err(err)
                    }
                }
            })();
            *get_obj!(rt, h, Atlas, "atlas") = atlas;
            Ok(bool_v(r?))
        }
        "commit" => {
            let layer = atlas_layer(rt, h)?;
            let atlas = get_obj!(rt, h, Atlas, "atlas");
            let (w, hh, buffer) = (atlas.width, atlas.height, atlas.buffer.clone());
            if buffer.is_empty() {
                return Ok(V::Void);
            }
            // LayerTexture::update: copy into the layer image, clipped to it.
            let (size, mut px) = read_layer(rt, layer, "TextureAtlas.commit")?;
            for y in 0..hh.min(size[1] as usize) {
                let n = w.min(size[0] as usize);
                px[y * size[0] as usize..][..n].copy_from_slice(&buffer[y * w..][..n]);
            }
            write_layer(rt, layer, size, &px)?;
            rt.set_resume_value(V::Void);
            Ok(V::Void)
        }
        _ => {
            if a.len() < 3 {
                return Err(TjsError::bad_param_count());
            }
            let src = handle(a, 0)?;
            let (x, y) = (real(a, 1)?, real(a, 2)?);
            let rects = match rt.host_mut().richtext.objs.get_mut(&src.0) {
                Some(Obj::Styled(sl)) => {
                    let max = max_chars(int_or(a, 3, -1)?);
                    let mut sl = sl.clone();
                    let timings = sl.resolved().to_vec();
                    get_obj!(rt, h, Atlas, "atlas").copy_rects_styled(&sl, x, y, max, Some(&timings))
                }
                Some(Obj::Layout(l)) => {
                    let l = l.clone();
                    let app = appearance_of(rt, a, 3)?;
                    let max = max_chars(int_or(a, 4, -1)?);
                    get_obj!(rt, h, Atlas, "atlas").copy_rects_layout(&l, x, y, &app, max)
                }
                Some(Obj::Paragraph(p)) => {
                    if a.len() < 9 {
                        return Err(TjsError::bad_param_count());
                    }
                    let p = p.clone();
                    let r = [x, y, real(a, 3)?, real(a, 4)?];
                    let align = (HAlign::from_i64(int(a, 5)?), VAlign::from_i64(int(a, 6)?));
                    let style = style_of(rt, a, 7)?;
                    let app = appearance_of(rt, a, 8)?;
                    let max = max_chars(int_or(a, 9, -1)?);
                    fonts(rt)?;
                    let st = &rt.host().richtext;
                    let Some(Obj::Atlas(atlas)) = st.objs.get(&h.0) else { return Err(err("atlas is required")) };
                    atlas.copy_rects_paragraph(st.fonts.as_ref().expect("fonts"), &p, r, align, &style, &app, max).map_err(err)?
                }
                _ => return Err(err("getCopyRects: layout argument required")),
            };
            Ok(copy_rects(rt, &rects))
        }
    }
}

// ------------------------------------------------------------ RichTextRender

struct ScriptHooks<'a> {
    rt: &'a mut Rt,
    this: H,
    error: Option<TjsError>,
}

impl ScriptHooks<'_> {
    fn invoke(&mut self, name: &str, value: V) -> Option<V> {
        if self.error.is_some() || matches!(self.rt.object_member(self.this, name), V::Void) {
            return None;
        }
        match self.rt.call_variant_method(V::Object(self.this), name, vec![value]) {
            Ok(v) => Some(v),
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }
}

impl Hooks for ScriptHooks<'_> {
    fn eval(&mut self, name: &[u16]) -> Vec<u16> {
        self.invoke("onEval", string(name)).and_then(|v| v.to_tjs_string().ok()).map(|s| s.encode_utf16().collect()).unwrap_or_default()
    }

    fn label(&mut self, label: &str) -> f32 {
        self.invoke("onLabel", V::String(label.to_owned())).and_then(|v| v.to_real().ok()).map_or(0., |v| v as f32)
    }

    fn graph_size(&mut self, name: &[u16]) -> Option<(f32, f32)> {
        let h = self.invoke("onGetGraphSize", string(name))?.object_handle()?;
        let n = |k| self.rt.object_member(h, k).to_real().map_or(0., |v| v as f32);
        Some((n("width"), n("height")))
    }
}

fn member<T>(rt: &Rt, d: H, k: &str, f: impl FnOnce(&V) -> Result<T>) -> Result<Option<T>> {
    if !rt.has_object_member(d, k) {
        return Ok(None);
    }
    f(&rt.object_member(d, k)).map(Some)
}

fn character(rt: &mut Rt, c: &Character, full: bool) -> V {
    let mut f = vec![("text", string(&c.text))];
    if !full {
        f.extend([("x", real_v(c.x)), ("y", real_v(c.y)), ("cw", real_v(c.cw))]);
        return dict(rt, &f);
    }
    if !c.graph.is_empty() {
        f.push(("graph", string(&c.graph)));
    }
    f.extend([
        ("x", real_v(c.x)),
        ("y", real_v(c.y)),
        ("cw", real_v(c.cw)),
        ("size", real_v(c.size)),
        ("face", string(&c.face)),
        ("color", V::Integer(c.color.into())),
        ("bold", bool_v(c.bold)),
        ("italic", bool_v(c.italic)),
        ("shadow", bool_v(c.shadow)),
        ("edge", bool_v(c.edge)),
        ("shadowColor", V::Integer(c.shadow_color.into())),
        ("edgeColor", V::Integer(c.edge_color.into())),
        ("delay", real_v(c.delay)),
        ("link", V::Integer(c.link.into())),
    ]);
    if c.link >= 0 {
        f.push(("linkName", V::String(c.link_name.clone())));
    }
    if !c.ruby.is_empty() {
        let list = c
            .ruby
            .iter()
            .map(|r| dict(rt, &[("text", string(&r.text)), ("x", real_v(r.x)), ("y", real_v(r.y)), ("size", real_v(r.size))]))
            .collect();
        let v = array(rt, list);
        f.push(("ruby", v));
    }
    dict(rt, &f)
}

fn render_call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V> {
    let dict_arg = |a: &[V]| a.first().and_then(object_arg);
    match op {
        "setRenderSize" => {
            let (w, hh) = (real(a, 0)?, real(a, 1)?);
            let r = get_obj!(rt, h, Render, "RichTextRender");
            (r.width, r.height) = (w, hh);
        }
        "setDefault" | "setFont" | "setStyle" | "setOption" => {
            let Some(d) = dict_arg(a) else { return Ok(V::Void) };
            let num = |rt: &Rt, k| member(rt, d, k, |v| Ok(v.to_real()? as f32));
            let int = |rt: &Rt, k| member(rt, d, k, V::to_integer);
            let flag = |rt: &Rt, k| member(rt, d, k, |v| Ok(v.is_truthy()));
            let text = |rt: &Rt, k| member(rt, d, k, |v| Ok(v.to_tjs_string()?.encode_utf16().collect::<Vec<u16>>()));
            let mut r = std::mem::take(get_obj!(rt, h, Render, "RichTextRender"));
            let res = (|| -> Result<()> {
                match op {
                    "setDefault" => {
                        let d = &mut r.default_font;
                        if let Some(v) = text(rt, "face")? { d.face = v }
                        if let Some(v) = num(rt, "fontsize")? { d.size = v }
                        if let Some(v) = num(rt, "bigfontsize")? { r.big_font_size = v }
                        if let Some(v) = num(rt, "smallfontsize")? { r.small_font_size = v }
                        let d = &mut r.default_font;
                        if let Some(v) = int(rt, "bold")? { d.bold = v != 0 }
                        if let Some(v) = int(rt, "italic")? { d.italic = v != 0 }
                        if let Some(v) = int(rt, "color")? { d.color = v as u32 }
                        if let Some(v) = int(rt, "shadow")? { d.shadow = v != 0 }
                        if let Some(v) = int(rt, "shadowcolor")? { d.shadow_color = v as u32 }
                        if let Some(v) = int(rt, "edge")? { d.edge = v != 0 }
                        if let Some(v) = int(rt, "edgecolor")? { d.edge_color = v as u32 }
                        let s = &mut r.default_style;
                        if let Some(v) = num(rt, "linespacing")? { s.line_spacing = v }
                        if let Some(v) = num(rt, "pitch")? { s.pitch = v }
                        if let Some(v) = num(rt, "linesize")? { s.line_size = v }
                        if let Some(v) = int(rt, "align")? { s.align = v as i32 }
                        if let Some(v) = int(rt, "valign")? { s.valign = v as i32 }
                        if let Some(v) = num(rt, "rubysize")? { r.ruby_size = v }
                        r.reset_font();
                        r.reset_style();
                    }
                    "setFont" => {
                        let f = &mut r.font;
                        if let Some(v) = text(rt, "face")? { f.face = v }
                        if let Some(v) = num(rt, "fontsize")? { f.size = v }
                        if let Some(v) = flag(rt, "bold")? { f.bold = v }
                        if let Some(v) = flag(rt, "italic")? { f.italic = v }
                        if let Some(v) = int(rt, "color")? { f.color = v as u32 }
                        if let Some(v) = flag(rt, "shadow")? { f.shadow = v }
                        if let Some(v) = int(rt, "shadowcolor")? { f.shadow_color = v as u32 }
                        if let Some(v) = flag(rt, "edge")? { f.edge = v }
                        if let Some(v) = int(rt, "edgecolor")? { f.edge_color = v as u32 }
                    }
                    "setStyle" => {
                        let s = &mut r.style;
                        if let Some(v) = num(rt, "linespacing")? { s.line_spacing = v }
                        if let Some(v) = num(rt, "pitch")? { s.pitch = v }
                        if let Some(v) = num(rt, "linesize")? { s.line_size = v }
                        if let Some(v) = int(rt, "align")? { s.align = v as i32 }
                        if let Some(v) = int(rt, "valign")? { s.valign = v as i32 }
                    }
                    _ => {
                        let (c, p) = (&mut r.convert, &mut r.parser);
                        for (k, a, b) in [
                            ("ignore_color", &mut c.ignore_color, &mut p.ignore_color),
                            ("ignore_size", &mut c.ignore_size, &mut p.ignore_size),
                            ("ignore_type", &mut c.ignore_type, &mut p.ignore_type),
                            ("ignore_face", &mut c.ignore_face, &mut p.ignore_face),
                            ("ignore_ruby", &mut c.ignore_ruby, &mut p.ignore_ruby),
                        ] {
                            if let Some(v) = flag(rt, k)? {
                                (*a, *b) = (v, v);
                            }
                        }
                        p.ignore_delay = flag(rt, "ignore_delay")?.unwrap_or(false);
                        p.ignore_spacing = flag(rt, "ignore_style")?.unwrap_or(false);
                        if let Some(v) = flag(rt, "width_time_scale")? {
                            r.width_time_scale = v;
                        }
                        if let Some(v) = member(rt, d, "locale", V::to_tjs_string)?.filter(|l| !l.is_empty()) {
                            r.locale = v;
                        }
                    }
                }
                Ok(())
            })();
            *get_obj!(rt, h, Render, "RichTextRender") = r;
            res?;
        }
        "resetFont" => get_obj!(rt, h, Render, "RichTextRender").reset_font(),
        "resetStyle" => get_obj!(rt, h, Render, "RichTextRender").reset_style(),
        "clear" => get_obj!(rt, h, Render, "RichTextRender").clear(),
        "render" => {
            let text = text16(a, 0)?;
            let (diff, all) = (real_or(a, 2, 0.)?, real_or(a, 3, 0.)?);
            let keep = int_or(a, 4, 0)? != 0;
            get_obj!(rt, h, Render, "RichTextRender").render(&text, diff, all, keep);
            return Ok(V::Integer(1));
        }
        "newline" => get_obj!(rt, h, Render, "RichTextRender").newline(),
        "done" => {
            fonts(rt)?;
            let mut r = std::mem::take(get_obj!(rt, h, Render, "RichTextRender"));
            let mut f = rt.host_mut().richtext.fonts.take().expect("fonts");
            let mut hooks = ScriptHooks { rt, this: h, error: None };
            let res = r.done(&mut f, &mut hooks);
            let error = hooks.error.take();
            rt.host_mut().richtext.fonts = Some(f);
            if let Some(Obj::Render(slot)) = rt.host_mut().richtext.objs.get_mut(&h.0) {
                *slot = r;
            }
            if let Some(e) = error {
                return Err(e);
            }
            res.map_err(err)?;
        }
        "drawToLayer" => {
            if a.len() < 3 {
                return Err(TjsError::bad_param_count());
            }
            let layer = layer_handle(rt, &a[0])?;
            let (x, y) = (real(a, 1)?, real(a, 2)?);
            let max = max_chars(int_or(a, 3, -1)?);
            let sl = get_obj!(rt, h, Render, "RichTextRender").layout.clone();
            return draw_layer(rt, layer, "RichTextRender.drawToLayer", Some(GlyphRenderer::default()), |f, t| render::draw_styled(t, f, &sl, x, y, max));
        }
        "getCharacters" => {
            let start = int_or(a, 0, 0)?.max(0) as usize;
            let num = int_or(a, 1, 0)?;
            let chars = &get_obj!(rt, h, Render, "RichTextRender").characters;
            let end = if num <= 0 { chars.len() } else { (start + num as usize).min(chars.len()) };
            let list: Vec<Character> = chars.get(start..end).map(<[_]>::to_vec).unwrap_or_default();
            let v = list.iter().map(|c| character(rt, c, true)).collect();
            return Ok(array(rt, v));
        }
        "getKeyWaits" => {
            let k = get_obj!(rt, h, Render, "RichTextRender").layout.key_waits().to_vec();
            return Ok(key_wait_list(rt, &k));
        }
        "getResolvedTimings" => {
            let k = get_obj!(rt, h, Render, "RichTextRender").layout.resolved().to_vec();
            return Ok(timing_list(rt, &k));
        }
        "calcShowCount" => {
            let t = real(a, 0)?;
            return Ok(V::Integer(get_obj!(rt, h, Render, "RichTextRender").layout.show_count(t) as i64));
        }
        "calcLineOffset" => {
            let l = int(a, 0)?;
            return Ok(real_v(get_obj!(rt, h, Render, "RichTextRender").line_offset(l)));
        }
        "getLinkNames" => {
            let names: Vec<V> = get_obj!(rt, h, Render, "RichTextRender").links.iter().map(|l| V::String(l.name.clone())).collect();
            return Ok(array(rt, names));
        }
        "getLinkRects" => {
            let l = int(a, 0)?;
            let r = get_obj!(rt, h, Render, "RichTextRender");
            let rects = usize::try_from(l).ok().and_then(|l| r.links.get(l)).map(|r| r.rects.clone()).unwrap_or_default();
            let v = rects
                .iter()
                .map(|q| dict(rt, &[("left", real_v(q[0])), ("top", real_v(q[1])), ("width", real_v(q[2] - q[0])), ("height", real_v(q[3] - q[1]))]))
                .collect();
            return Ok(array(rt, v));
        }
        "getLinkCharacters" => {
            let l = int(a, 0)?;
            let r = get_obj!(rt, h, Render, "RichTextRender");
            let list: Vec<Character> = usize::try_from(l)
                .ok()
                .and_then(|l| r.links.get(l))
                .map(|lr| lr.chars.iter().filter_map(|&i| r.characters.get(i).cloned()).collect())
                .unwrap_or_default();
            let v = list.iter().map(|c| character(rt, c, false)).collect();
            return Ok(array(rt, v));
        }
        "isLinkContains" => {
            let (l, x, y) = (int(a, 0)?, real(a, 1)?, real(a, 2)?);
            return Ok(bool_v(get_obj!(rt, h, Render, "RichTextRender").link_contains(l, x, y)));
        }
        _ => {
            let (x, y) = (real(a, 0)?, real(a, 1)?);
            return Ok(V::Integer(get_obj!(rt, h, Render, "RichTextRender").link_at(x, y)));
        }
    }
    Ok(V::Void)
}

// ------------------------------------------------------------ fonts

fn source(rt: &mut Rt, path: &str) -> Result<FontLoadSource> {
    if let Some(p) = rt.host().storage.as_ref().and_then(|s| s.resolve(path)) {
        let p = crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, &p).map_err(err)?;
        return Ok(FontLoadSource::Storage(p));
    }
    let bytes = rt.read_storage_binary(path, "").map_err(|e| err(format!("RichText.registerFont: {e:#}")))?;
    Ok(FontLoadSource::Bytes(bytes.into()))
}

fn publish(rt: &mut Rt, name: &str, info: &crysirror_core::service::FontInfo, variable: Option<(u16, bool)>) -> Result<bool> {
    let fonts = fonts(rt)?;
    let width_axis = fonts.lib.variations(&info.alias).ok().and_then(|v| v.axes.iter().find(|a| &a.tag == b"wdth").map(|a| (a.minimum, a.maximum)));
    let face = Face { alias: info.alias.clone(), names: info.families.clone(), weight: 400, italic: false, variations: Vec::new(), width_axis };
    match variable {
        None => {
            fonts.register(name, face);
            Ok(true)
        }
        Some((w, i)) => match fonts.register_variable(name, face, w, i).map_err(|e| e.to_string()) {
            Ok(()) => Ok(true),
            Err(e) => {
                rt.host_mut().push_log(format!("[richtext] registerVariableFont({name}): {e}"));
                Ok(false)
            }
        },
    }
}

/// registerFont/registerVariableFont: loads through the engine font
/// library, suspending until published; answers the original's bool.
fn register_font(rt: &mut Rt, a: &[V], variable: bool) -> Result<V> {
    if a.len() < if variable { 3 } else { 2 } {
        return Err(TjsError::bad_param_count());
    }
    let path = arg(a, 0)?.to_tjs_string()?;
    let name = arg(a, 1)?.to_tjs_string()?;
    let (var, index) = if variable {
        (Some((int(a, 2)? as u16, int_or(a, 3, 0)? != 0)), int_or(a, 4, 0)?)
    } else {
        (None, int_or(a, 2, 0)?)
    };
    let index = u32::try_from(index).map_err(|_| err("font index"))?;
    let key = format!("{path}\u{0}{index}");
    fonts(rt)?;
    if let Some(info) = rt.host().richtext.loaded.get(&key).cloned() {
        if !variable {
            state(rt).fonts.as_mut().expect("fonts").unregister(&name);
        }
        return Ok(bool_v(publish(rt, &name, &info, var)?));
    }
    if !rt.host().can_suspend {
        return Err(err("RichText.registerFont requires a resumable font worker boundary"));
    }
    if rt.host().richtext.pending.is_some() {
        return Err(err("RichText font registration already pending"));
    }
    if !variable {
        state(rt).fonts.as_mut().expect("fonts").unregister(&name);
    }
    let src = match source(rt, &path) {
        Ok(s) => s,
        Err(e) => {
            rt.host_mut().push_log(format!("[richtext] failed to open font '{path}': {e}"));
            return Ok(bool_v(false));
        }
    };
    let lib = rt.host().fonts.library.clone().ok_or_else(|| err("engine font library absent"))?;
    let ticket = lib.begin(FontLoadSpec { name: format!("richtext:{path}"), source: src, face_index: index }).map_err(err)?;
    state(rt).pending = Some(Load { ticket, name, variable: var, key });
    rt.request_suspend();
    Ok(bool_v(false))
}

pub(crate) fn poll(rt: &mut Rt) -> anyhow::Result<bool> {
    let Some(ticket) = rt.host().richtext.pending.as_ref().map(|l| l.ticket) else { return Ok(true) };
    let lib = rt.host().fonts.library.clone().ok_or_else(|| anyhow::anyhow!("engine font library absent"))?;
    let state_now = lib.status(ticket)?;
    if matches!(state_now, FontLoadState::Pending) {
        return Ok(false);
    }
    lib.release_job(ticket)?;
    let load = rt.host_mut().richtext.pending.take().expect("pending font");
    let ok = match state_now {
        FontLoadState::Ready(info) => {
            rt.host_mut().richtext.loaded.insert(load.key, info.clone());
            publish(rt, &load.name, &info, load.variable).map_err(|e| anyhow::anyhow!("{e}"))?
        }
        FontLoadState::Failed(e) => {
            rt.host_mut().push_log(format!("[richtext] failed to register font '{}': {e}", load.name));
            false
        }
        FontLoadState::Pending => unreachable!(),
    };
    rt.set_resume_value(bool_v(ok));
    Ok(true)
}

// ------------------------------------------------------------ install

fn constructor(rt: &mut Rt, class: &'static Class, make: fn(&mut Rt, &[V]) -> Result<Obj>) -> H {
    let c = rt.alloc_native_constructor(move |rt: &mut Rt, t: Option<H>, a: Vec<V>| {
        let o = make(rt, &a)?;
        let h = setup(rt, t, class, o);
        if class.name == "RichText.TextureAtlas" {
            rt.set_object_member(h, "__richtext_layer", a[0].clone());
        }
        Ok(V::Object(h))
    });
    rt.add_object_class_info(c, class.name);
    state(rt).classes.insert(class.name, c);
    c
}

pub(crate) fn install(rt: &mut Rt) {
    let rich = rt.alloc_ordinary_object();
    rt.add_object_class_info(rich, "RichText");
    let consts: &[(&str, i64)] = &[
        ("HALIGN_LEFT", 0),
        ("HALIGN_CENTER", 1),
        ("HALIGN_RIGHT", 2),
        ("HALIGN_JUSTIFY", 3),
        ("VALIGN_TOP", 0),
        ("VALIGN_MIDDLE", 1),
        ("VALIGN_BOTTOM", 2),
        ("BREAK_GREEDY", 0),
        ("BREAK_HIGH_QUALITY", 1),
        ("BREAK_BALANCED", 2),
        ("WRITING_HORIZONTAL", 0),
        ("WRITING_VERTICAL_RL", 1),
        ("WRITING_VERTICAL_LR", 2),
        ("BIDI_LTR", Bidi::Ltr as i64),
        ("BIDI_RTL", Bidi::Rtl as i64),
        ("BIDI_DEFAULT_LTR", Bidi::DefaultLtr as i64),
        ("BIDI_DEFAULT_RTL", Bidi::DefaultRtl as i64),
    ];
    for (k, v) in consts {
        rt.set_object_member(rich, *k, V::Integer(*v));
    }
    rt.register_object_native(rich, "registerFont", |rt: &mut Rt, _, a: Vec<V>| register_font(rt, &a, false));
    rt.register_object_native(rich, "registerVariableFont", |rt: &mut Rt, _, a: Vec<V>| register_font(rt, &a, true));
    rt.register_object_native(rich, "unregisterFont", |rt: &mut Rt, _, a: Vec<V>| {
        let n = arg(&a, 0)?.to_tjs_string()?;
        Ok(bool_v(fonts(rt)?.unregister(&n)))
    });
    rt.register_object_native(rich, "registerCollection", |rt: &mut Rt, _, a: Vec<V>| {
        let n = arg(&a, 0)?.to_tjs_string()?;
        let names = strings(rt, arg(&a, 1)?, "fontNames")?;
        Ok(bool_v(fonts(rt)?.register_collection(&n, &names)))
    });
    rt.register_object_native(rich, "unregisterCollection", |rt: &mut Rt, _, a: Vec<V>| {
        let n = arg(&a, 0)?.to_tjs_string()?;
        Ok(bool_v(fonts(rt)?.unregister_collection(&n)))
    });
    rt.register_object_native(rich, "registerLocale", |rt: &mut Rt, _, a: Vec<V>| {
        let n = arg(&a, 0)?.to_tjs_string()?;
        Ok(V::Integer(fonts(rt)?.register_locale(&n).into()))
    });
    let subclasses: [(&str, &'static Class, fn(&mut Rt, &[V]) -> Result<Obj>); 6] = [
        ("Style", &STYLE, |_, _| Ok(Obj::Style(TextStyle::default()))),
        ("Appearance", &APPEARANCE, |_, _| Ok(Obj::Appearance(Appearance::default()))),
        ("Layout", &LAYOUT, |_, _| Ok(Obj::Layout(TextLayout::default()))),
        ("ParagraphLayout", &PARAGRAPH, |_, _| Ok(Obj::Paragraph(Paragraph::default()))),
        ("StyledLayout", &STYLED, |_, _| Ok(Obj::Styled(StyledLayout::default()))),
        ("TextureAtlas", &ATLAS, |rt, a| {
            let layer = layer_handle(rt, arg(a, 0)?)?;
            let l = rt.host().layer(layer)?;
            let (w, h) = (l.image_width.max(0) as usize, l.image_height.max(0) as usize);
            Ok(Obj::Atlas(Atlas::new(w, h)))
        }),
    ];
    for (name, class, make) in subclasses {
        let c = constructor(rt, class, make);
        rt.set_object_member(rich, name, V::Object(c));
    }
    rt.set_global_member("RichText", V::Object(rich));
    let render = constructor(rt, &RENDER, |_, _| Ok(Obj::Render(Box::default())));
    rt.set_global_member("RichTextRender", V::Object(render));

    let Some(layer) = rt.global_member("Layer").object_handle() else { return };
    crate::natives::methods(
        rt,
        layer,
        &[
            ("drawTextEx", |rt, t, a| layer_method(rt, t, a, "drawTextEx")),
            ("drawParagraph", |rt, t, a| layer_method(rt, t, a, "drawParagraph")),
            ("drawStyledText", |rt, t, a| layer_method(rt, t, a, "drawStyledText")),
            ("drawTextLayout", |rt, t, a| layer_method(rt, t, a, "drawTextLayout")),
            ("drawParagraphLayout", |rt, t, a| layer_method(rt, t, a, "drawParagraphLayout")),
            ("drawStyledLayout", |rt, t, a| layer_method(rt, t, a, "drawStyledLayout")),
            ("drawRectEx", |rt, t, a| layer_method(rt, t, a, "drawRectEx")),
            ("clearCache", |rt, t, a| layer_method(rt, t, a, "clearCache")),
            ("setCacheMaxSize", |rt, t, a| layer_method(rt, t, a, "setCacheMaxSize")),
        ],
    );
    crate::natives::properties(
        rt,
        layer,
        &[(
            "useCache",
            |rt, t| {
                let h = this_of(rt, t, "useCache")?;
                Ok(bool_v(rt.host().richtext.layers.get(&h.0).is_none_or(|r| r.use_cache)))
            },
            |rt, t, v| {
                let h = this_of(rt, t, "useCache")?;
                state(rt).layers.entry(h.0).or_default().use_cache = v.is_truthy();
                Ok(())
            },
        )],
    );
}
