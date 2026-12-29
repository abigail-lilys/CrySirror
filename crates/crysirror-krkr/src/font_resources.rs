//! Native font naming/wait policy over the engine's asynchronous font library.
//! Reference: wtnbgo/addFont @ 86e6ecc27844a2b4aea8ca9d171061b70bd0072b,
//! complete main.cpp/readme.txt inspected. Native registration is private to the
//! process and returns the registered face count. A collection keeps the VM
//! suspended until every selected face is available through the font library.
//! Both native extraction policies use the engine capability storage: no
//! temporary installation or global OS font registration is needed.
use crate::natives::{Rt, font_property};
use std::borrow::Cow;
use crysirror_core::service::{FontInfo, FontJob, FontLibrary, FontLoadSource, FontLoadSpec, FontLoadState};
use crysirror_tjs2::{
    runtime::{ObjectHandle, Variant},
    Result, TjsError,
};
use std::sync::Arc;
#[derive(Default)]
pub(crate) struct Fonts {
    pub library: Option<Arc<dyn FontLibrary>>,
    pending: Option<Registration>,
    pub mapped: std::collections::BTreeMap<String, String>,
    pub loaded: std::collections::BTreeMap<String, crysirror_core::service::FontInfo>,
}
struct Registration {
    name: String,
    source: FontLoadSource,
    ticket: FontJob,
    binding: Option<String>,
    deliver_count: bool,
    faces: Vec<FontInfo>,
}
pub(crate) fn add(rt: &mut Rt, name: String) -> Result<Variant> {
    begin(rt, name, None)
}
fn signature(rt: &Rt, font: ObjectHandle) -> Result<String> {
    let mut values = Vec::new();
    for member in ["face", "height", "bold", "italic", "angle", "underline", "strikeout", "faceIsFileName"] {
        values.push(font_property(rt, font, member).to_tjs_string()?);
    }
    let key = serde_json::to_string(&values).map_err(|e| TjsError::runtime(e.to_string()))?;
    if key.len() > 4096 {
        return Err(TjsError::runtime("native font binding signature length"));
    }
    Ok(key)
}
fn mapped_alias(rt: &Rt, font: ObjectHandle) -> Result<Option<&str>> {
    let mapped = &rt.host().fonts.mapped;
    if mapped.is_empty() {
        return Ok(None);
    }
    Ok(mapped.get(&signature(rt, font)?).map(String::as_str))
}
pub(crate) fn map(rt: &mut Rt, font: ObjectHandle, name: String) -> Result<Variant> {
    let size = font_property(rt, font, "height").to_integer()?.unsigned_abs();
    if !(1..=512).contains(&size) {
        return Err(TjsError::runtime(
            "Font.mapPrerenderedFont height must have magnitude 1..512",
        ));
    }
    let binding = signature(rt, font)?;
    begin(rt, name, Some((binding, size as u16)))?;
    Ok(Variant::Void)
}
pub(crate) fn unmap(rt: &mut Rt, font: ObjectHandle) -> Result<Variant> {
    let binding = signature(rt, font)?;
    rt.host_mut().fonts.mapped.remove(&binding);
    Ok(Variant::Void)
}
fn begin(rt: &mut Rt, source_name: String, mapping: Option<(String, u16)>) -> Result<Variant> {
    begin_mode(rt,source_name,mapping,true)
}
fn begin_mode(rt: &mut Rt, source_name: String, mapping: Option<(String, u16)>,suspend:bool) -> Result<Variant> {
    let name = match &mapping {
        Some((_, size)) => format!("precomputed:{size}:{source_name}"),
        None => source_name.clone(),
    };
    let lib = rt
        .host()
        .fonts
        .library
        .clone()
        .ok_or_else(|| TjsError::runtime("engine font library absent"))?;
    // Native loading is process registration, repeated calls of an already loaded
    // immutable mounted face return success without additional font leases.
    if let Some(info) = rt.host().fonts.loaded.get(&name).cloned() {
        if let Some((binding, _)) = &mapping {
            rt.host_mut()
                .fonts
                .mapped
                .insert(binding.clone(), info.alias);
        }
        return Ok(Variant::Integer(i64::from(info.collection_faces)));
    }
    if !rt.host().can_suspend {
        return Err(TjsError::runtime(
            "System.addFont requires a resumable font worker boundary",
        ));
    }
    if rt.host().fonts.pending.is_some() {
        return Err(TjsError::runtime(
            "native font registration already pending",
        ));
    }
    let path = rt
        .host()
        .storage
        .as_ref()
        .and_then(|s| s.resolve(&source_name));
    let source = if let Some(path) = path {
        let path = crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, &path)
            .map_err(|e| TjsError::runtime(e.to_string()))?;
        match mapping.as_ref() {
            Some((_, pixel_size)) => FontLoadSource::PrecomputedStorage {
                path,
                pixel_size: *pixel_size,
            },
            None => FontLoadSource::Storage(path),
        }
    } else {
        let bytes = rt
            .read_storage_binary(&source_name, "")
            .map_err(|e| TjsError::runtime(format!("font registration: {e:#}")))?
            .into();
        match mapping.as_ref() {
            Some((_, pixel_size)) => FontLoadSource::PrecomputedBytes {
                bytes,
                pixel_size: *pixel_size,
            },
            None => FontLoadSource::Bytes(bytes),
        }
    };
    let ticket = lib
        .begin(FontLoadSpec {
            name: name.clone(),
            source: source.clone(),
            face_index: 0,
        })
        .map_err(|e| TjsError::runtime(format!("System.addFont: {e}")))?;
    rt.host_mut().fonts.pending = Some(Registration {
        name, source, ticket, deliver_count: suspend && mapping.is_none(),
        binding: mapping.map(|(binding, _)| binding), faces: Vec::new(),
    });
    if suspend {rt.request_suspend();}
    Ok(Variant::Integer(1))
}
pub(crate) fn poll(rt: &mut Rt) -> anyhow::Result<bool> {
    let Some(ticket) = rt.host().fonts.pending.as_ref().map(|reg| reg.ticket) else {
        return Ok(true);
    };
    let lib = rt
        .host()
        .fonts
        .library
        .clone()
        .ok_or_else(|| anyhow::anyhow!("engine font library absent"))?;
    let state = lib.status(ticket)?;
    if matches!(state, FontLoadState::Pending) {
        return Ok(false);
    }
    lib.release_job(ticket)?;
    let mut reg = rt.host_mut().fonts.pending.take().expect("pending registration");
    let result = (|| -> anyhow::Result<bool> {
        let info = match state {
            FontLoadState::Ready(info) => info,
            FontLoadState::Failed(error) => anyhow::bail!("{error}"),
            FontLoadState::Pending => unreachable!(),
        };
        let count = info.collection_faces;
        let index = info.face_index;
        reg.faces.push(info);
        anyhow::ensure!(count > index && index as usize == reg.faces.len() - 1
            && count == reg.faces[0].collection_faces, "inconsistent font collection metadata");
        if index + 1 < count {
            reg.ticket = lib.begin(FontLoadSpec {
                name: reg.name.clone(), source: reg.source.clone(), face_index: index + 1,
            })?;
            return Ok(false);
        }
        let first = &reg.faces[0];
        let host = rt.host_mut();
        if let Some(binding) = reg.binding.take() {
            host.fonts.mapped.insert(binding, first.alias.clone());
        } else if !lib.is_loaded(&host.font)? {
            host.font = first.alias.clone();
        }
        host.push_log(format!("[addFont] {}: {} face(s), {:?}", reg.name, count, first.families));
        host.fonts.loaded.insert(reg.name.clone(), first.clone());
        host.api_calls += 1;
        if reg.deliver_count {
            rt.set_resume_value(Variant::Integer(i64::from(count)));
        }
        Ok(true)
    })();
    match result {
        Ok(false) => {
            rt.host_mut().fonts.pending = Some(reg);
            Ok(false)
        }
        Err(error) => {
            for face in reg.faces {
                lib.release_font(face.handle)?;
            }
            Err(error.context(format!("System.addFont({:?})", reg.name)))
        }
        done => done,
    }
}
pub(crate) struct RasterSize {
    pub measure: f32,
    pub draw: u16,
    pub offset_y: i32,
}

/// The Windows font rasterizer requests a negative LOGFONT height (em pixels)
/// and positions ink at GetOutlineTextMetrics.otmAscent. Precomputed fonts
/// already carry the game's integer advances and bitmap origins.
pub(crate) fn raster_size(rt: &Rt, font: ObjectHandle, alias: &str, em: u64) -> Result<RasterSize> {
    let identity = RasterSize { measure: em as f32, draw: em as u16, offset_y: 0 };
    if mapped_alias(rt, font)? == Some(alias) { return Ok(identity); }
    let Some(lib) = &rt.host().fonts.library else { return Ok(identity) };
    if !lib.is_loaded(alias).map_err(|e| TjsError::runtime(e.to_string()))? { return Ok(identity); }
    let metric = match lib.outline_em_metrics(alias, em as f32) {
        Ok(m) => m,
        Err(crysirror_core::Error::Unsupported(_)) => return Ok(identity),
        Err(e) => return Err(TjsError::runtime(e.to_string())),
    };
    let draw = metric.line_height.round().max(1.) as u16;
    let draw_ascent = metric.ascent * f32::from(draw) / metric.line_height;
    Ok(RasterSize {
        measure: metric.line_height, draw,
        offset_y: (metric.typographic_ascent.round() - draw_ascent).round() as i32,
    })
}

/// KiriKiri's comma-separated family preference list. Shared registrations are
/// consulted first; configured project font is the portable host fallback.
pub(crate) fn alias(rt: &mut Rt, font: ObjectHandle) -> Result<String> {
    if let Some(alias) = mapped_alias(rt, font)? {
        return Ok(alias.to_owned());
    }
    outline_alias(rt, font)
}

fn outline_alias(rt: &mut Rt, font: ObjectHandle) -> Result<String> {
    let face = font_property(rt, font, "face").to_tjs_string()?;
    if font_property(rt, font, "faceIsFileName").is_truthy() {
        if face.is_empty(){return Err(TjsError::runtime("Font.faceIsFileName requires a resource filename"));}
        if let Some(info)=rt.host().fonts.loaded.get(&face){return Ok(info.alias.clone());}
        if rt.host().fonts.pending.is_some(){return Err(TjsError::resource_pending("font file preparation"));}
        begin_mode(rt,face,None,false)?;
        return Err(TjsError::resource_pending("font file preparation"));
    }
    if let Some(lib) = &rt.host().fonts.library {
        for name in face.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if name.starts_with('@') {
                return Err(TjsError::runtime(
                    "vertical native Font.face requires a mapped vertical layout profile",
                ));
            }
            if let Some(info) = lib
                .resolve(name)
                .map_err(|e| TjsError::runtime(e.to_string()))?
            {
                return Ok(info.alias);
            }
            if lib
                .is_loaded(name)
                .map_err(|e| TjsError::runtime(e.to_string()))?
            {
                return Ok(name.into());
            }
        }
    }
    Ok(rt.host().font.clone())
}

// FreeTypeFontRasterizer::GetTextExtent and GetBitmap use the same
// replacement order. Keep default-ignorable codepoints and bitmap runs intact.
fn outline_text<'a>(rt: &Rt, alias: &str, text: &'a str) -> Result<Cow<'a, str>> {
    let Some(lib) = &rt.host().fonts.library else { return Ok(Cow::Borrowed(text)) };
    if rt.host().font_rasterizer_preference != 0
        || !lib.is_loaded(alias).map_err(|e| TjsError::runtime(e.to_string()))?
    {
        return Ok(Cow::Borrowed(text));
    }
    Ok(replace_missing(text, |ch| matches!(lib.glyph_id(alias, ch), Ok(0))))
}

fn replace_missing(text: &str, missing: impl Fn(char) -> bool) -> Cow<'_, str> {
    let mut output = String::new();
    let mut start = 0;
    let mut replacement = None;
    for (at, ch) in text.char_indices() {
        if ch.is_control() || matches!(ch, '?' | '\u{fffd}' | '\u{200b}'..='\u{200f}'
            | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}') || !missing(ch) {
            continue;
        }
        let glyph = *replacement.get_or_insert_with(|| {
            ['\u{fffd}', '?'].into_iter().find(|&c| !missing(c))
        });
        let Some(glyph) = glyph else { return Cow::Borrowed(text) };
        output.push_str(&text[start..at]);
        output.push(glyph);
        start = at + ch.len_utf8();
    }
    if start == 0 { return Cow::Borrowed(text); }
    output.push_str(&text[start..]);
    Cow::Owned(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn freetype_fallback_preserves_joiners_and_variation_selectors() {
        assert_eq!(replace_missing("a😀b", |c| c == '😀'), "a�b");
        assert_eq!(replace_missing("中\u{200d}日\u{fe0f}", |c| c != '?'), "?\u{200d}?\u{fe0f}");
        assert_eq!(replace_missing("中", |_| true), "中");
    }
}

pub(crate) struct FontRun<'a> {
    pub text: Cow<'a, str>,
    pub alias: String,
    pub raster: RasterSize,
    pub mapped: bool,
}

/// A bitmap font can cover only part of the text. KiriKiri uses its mapped
/// glyphs where available and measures/draws the remaining glyphs with the
/// underlying outline face (krkrz LayerBitmapImpl.cpp, GetTextSize).
pub(crate) fn text_runs<'a>(rt: &mut Rt, font: ObjectHandle, em: u64, text: &'a str) -> Result<Vec<FontRun<'a>>> {
    let Some(mapped) = mapped_alias(rt, font)?.map(str::to_owned) else {
        let alias = outline_alias(rt, font)?;
        let raster = raster_size(rt, font, &alias, em)?;
        return Ok(vec![FontRun { text: outline_text(rt, &alias, text)?, alias, raster, mapped: false }]);
    };
    let library = rt.host().fonts.library.clone()
        .ok_or_else(|| TjsError::runtime("engine font library absent"))?;
    let mut segments: Vec<(usize, bool)> = Vec::new();
    for (start, ch) in text.char_indices() {
        let bitmap = library.glyph_id(&mapped, if ch == '\t' { ' ' } else { ch }).is_ok();
        if segments.last().is_none_or(|(_, prev)| *prev != bitmap) {
            segments.push((start, bitmap));
        }
    }
    let outline = if segments.iter().any(|(_, bitmap)| !*bitmap) {
        Some(outline_alias(rt, font)?)
    } else {
        None
    };
    segments.iter().enumerate().map(|(i, &(start, bitmap))| {
        let end = segments.get(i + 1).map_or(text.len(), |(next, _)| *next);
        let alias = if bitmap { &mapped } else { outline.as_ref().expect("outline fallback") };
        Ok(FontRun {
            text: if bitmap { Cow::Borrowed(&text[start..end]) } else { outline_text(rt, alias, &text[start..end])? },
            alias: alias.clone(),
            raster: raster_size(rt, font, alias, em)?, mapped: bitmap,
        })
    }).collect()
}
