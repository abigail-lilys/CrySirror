// SPDX-License-Identifier: MPL-2.0
//! Advanced Text Generator, one selected FontAsset per shaped run.
//! The submitted buffer is a snapshot. SetText, composition and native array
//! disposal must not change the glyphs used by selection until the next shape.
use super::*;
use crate::native::{Engine, Shared, bind::font_engine::asset};
use crysirror_text::font_face::{Utf16Glyph, icu::BreakData};

const LIB: &str = "UnityEngine.TextCore.Text.TextLib";
const SETTINGS: &str = "UnityEngine.TextCore.NativeTextGenerationSettings";

mod measure;
mod mesh;
mod navigation;
mod rich;

#[derive(Default)]
pub(super) struct Display {
    navigation: std::sync::OnceLock<navigation::Stops>,
    selection: asset::Selection,
    pub(super) text: Vec<u16>,
    glyphs: Vec<Utf16Glyph>,
    line_count: i32,
    soft_wraps: Vec<u32>,
    spacing: [i64; 3],
    logical_to_glyph: std::sync::OnceLock<Vec<i32>>,
    borrowed: Option<usize>,
    borrowed_words: Option<(usize, i32)>,
    breaks: Option<Arc<BreakData>>,
    links: Vec<mesh::Link>,
    records: Vec<rich::Record>,
    rows: Vec<measure::Row>,
    generated: Option<mesh::Generated>,
    rtl: bool,
}

impl Display {
    // 6000.7 Linux 1a3d8b0 returns a view into the shaped string, not
    // a new caller-owned allocation. Managed code takes the length in
    // UTF-16 units and may retain the view only until reshape or destroy.
    fn parsed_ptr(&mut self, vm: &mut Runtime) -> R<usize> {
        if let Some(p) = self.borrowed {
            return Ok(p);
        }
        if self.text.is_empty() {
            return Ok(0);
        }
        let bytes: Vec<_> = self
            .text
            .iter()
            .copied()
            .flat_map(u16::to_le_bytes)
            .collect();
        let ptr = vm.allocate_domain_storage(bytes.len(), 2)?;
        if let Err(err) = vm.write_native(ptr, &bytes) {
            vm.release_domain_storage(ptr)?;
            return Err(err);
        }
        self.borrowed = Some(ptr);
        Ok(ptr)
    }

    fn words_ptr(&mut self, vm: &mut Runtime) -> R<(usize, i32)> {
        if let Some(pair) = self.borrowed_words {
            return Ok(pair);
        }
        let ranges = self.ranges();
        if ranges.is_empty() {
            return Ok((0, 0));
        }
        let count = ranges.len() as i32;
        let bytes: Vec<_> = ranges
            .into_iter()
            .flatten()
            .flat_map(i32::to_le_bytes)
            .collect();
        let ptr = vm.allocate_domain_storage(bytes.len(), 4)?;
        if let Err(err) = vm.write_native(ptr, &bytes) {
            vm.release_domain_storage(ptr)?;
            return Err(err);
        }
        self.borrowed_words = Some((ptr, count));
        Ok((ptr, count))
    }

    pub(super) fn release(&mut self, vm: &mut Runtime) -> R<()> {
        if let Some((ptr, _)) = self.borrowed_words.take() {
            vm.release_domain_storage(ptr)?;
        }
        if let Some(data) = self.generated.take() {
            data.release(vm)?;
        }
        if let Some(p) = self.borrowed {
            vm.release_domain_storage(p)?;
            self.borrowed = None;
        }
        Ok(())
    }

    // 6000.7.0f1 Linux 1a2d440 -> 1a27c40. The first glyph of each
    // cluster wins. Unassigned code units inherit the preceding slot.
    // The caret past the last unit advances from its glyph, even in RTL.
    fn glyph_index(&self, logical: i32) -> i32 {
        if self.glyphs.is_empty() {
            return 0;
        }
        let map = self.logical_to_glyph.get_or_init(|| {
            let mut slots = vec![-1; self.text.len() + 1];
            for (visual, g) in self.glyphs.iter().enumerate() {
                let s = &mut slots[g.logical as usize];
                if *s < 0 {
                    *s = visual as i32;
                }
            }
            let mut last = 0;
            for s in &mut slots {
                if *s < 0 {
                    *s = last;
                }
                last = *s;
            }
            slots[self.text.len()] += 1;
            slots
        });
        map[logical.clamp(0, self.text.len() as i32) as usize]
    }
}

impl Editor {
    // Linux x64 6000.7 1a40950 and 1a40af0 both write the clamped
    // endpoints back, unlike GetCursorIndex on the editable buffer.
    pub(super) fn display_selection(&mut self) -> &[u16] {
        let n = self.display.text.len() as i32;
        self.cursor = self.cursor.clamp(0, n);
        self.anchor = self.anchor.clamp(0, n);
        let a = self.cursor as usize;
        let b = self.anchor as usize;
        &self.display.text[a.min(b)..a.max(b)]
    }

    pub(super) fn display_operation(&mut self, name: &str) -> i32 {
        let before = self.endpoints();
        let n = self.display.text.len() as i32;
        let mut mask = 0;
        match name {
            "GetHasSelection" => return i32::from(!self.display_selection().is_empty()),
            // 1a41270 and 1a42af0 preserve the horizontal/alternate state.
            "SelectTextEnd" => self.cursor = n,
            "MoveTextEnd" => {
                self.cursor = n;
                self.anchor = n;
            }
            // OnBlur (1a37ce0) additionally cancels the IME preview before
            // collapsing and reports the old reveal bit.
            "OnBlur" | "SelectNone" => {
                if name == "OnBlur" {
                    mask = i32::from(std::mem::take(&mut self.reveal)) << 2;
                    self.restore();
                }
                self.cursor = self.cursor.clamp(0, n);
                self.anchor = self.cursor;
                self.clear_position();
            }
            _ => unreachable!(),
        }
        mask | self.changes(before)
    }
}

fn input(vm: &mut Runtime, settings: &Value, buffer: bool) -> R<Vec<u16>> {
    const LIMIT: usize = 1024 * 1024;
    if !buffer {
        let text = get_field(vm, settings, "text")?;
        if text == Value::Null {
            return Ok(Vec::new());
        }
        let units = vm.string_value(&text)?;
        if units.len() > LIMIT {
            return Err(host("TextCore text too long"));
        }
        return Ok(units.to_vec());
    }
    let count = get_field(vm, settings, "textBufferLength")?.as_i32()? as usize;
    if count > LIMIT {
        return Err(host("invalid TextCore textBufferLength"));
    }
    if count == 0 {
        return Ok(Vec::new());
    }
    let ptr = get_field(vm, settings, "textBufferPtr")?.as_native_int()? as usize;
    vm.check_owned_guest_range(ptr, count * 2)?;
    Ok(vm
        .read_native(ptr, count * 2)?
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect())
}

fn shape(
    engine: &Engine,
    vm: &mut Runtime,
    settings: &Value,
    buffer: bool,
    breaks: Option<Arc<BreakData>>,
) -> R<(Display, Option<crysirror_text::font_face::FontFace>)> {
    let text = input(vm, settings, buffer)?;
    let rtl = match get_field(vm, settings, "languageDirection")?.as_i32()? {
        0 => false,
        1 => true,
        _ => return Err(host("unexpected TextCore language direction")),
    };
    let rich::Parsed {
        text,
        links,
        records,
    } = if buffer
        && text.contains(&60)
        && get_field(vm, settings, "richTextEnabled")?.as_i32()? != 0
    {
        rich::parse(&text)?
    } else {
        let links = if buffer || text.is_empty() {
            Vec::new()
        } else {
            mesh::read_links(vm, settings, &text)?
        };
        rich::Parsed {
            text,
            links,
            ..Default::default()
        }
    };
    if text.is_empty() {
        return Ok((
            Display {
                rtl,
                ..Display::default()
            },
            None,
        ));
    }
    let flags = get_field(vm, settings, "preProcessFlags")
        .ok()
        .map(|v| v.as_i32())
        .transpose()?
        .unwrap_or(0);
    if flags != 0 {
        return Err(host(format!(
            "unsupported TextCore preprocessing flags {flags}"
        )));
    }
    let style = get_field(vm, settings, "fontStyle")?.as_i32()?;
    let weight = get_field(vm, settings, "fontWeight")
        .ok()
        .map(|v| v.as_i32())
        .transpose()?
        .unwrap_or(400);
    let (selection, face) = asset::select(
        engine,
        get_field(vm, settings, "fontAsset")?.as_native_int()?,
        &text,
        style,
        weight,
    )?;
    // TextGenerator.ToFixedPoint scales pixels by 64.
    let size = get_field(vm, settings, "fontSize")?.as_i32()? as f32 / 64.;
    let basic = get_field(vm, settings, "disableAdvancedFontFeatures")
        .ok()
        .map(|v| v.as_i32())
        .transpose()?
        .unwrap_or(0)
        != 0;
    if basic {
        return Err(host("TextCore basic font feature mode is not supported"));
    }
    let glyphs = face
        .shape_utf16(&text, size, rtl, &[])
        .map_err(|e| host(format!("TextCore shaping: {e}")))?;
    Ok((
        Display {
            text,
            glyphs,
            selection,
            links,
            records,
            breaks,
            rtl,
            ..Display::default()
        },
        Some(face),
    ))
}

// TextLib::GetInstance creates a handle even when ICU cannot be loaded.
// TryLoadICUData allows another attempt until the first successful package.
// The flag and tables belong to the guest, never to the host process.
impl Infos {
    fn try_load_breaks(&mut self, vm: &mut Runtime, data: &Value) -> R<bool> {
        if self.breaks.is_some() {
            return Ok(true);
        }
        let n = get_field(vm, data, "length")?.as_i32()?;
        if n <= 0 {
            return Ok(false);
        }
        let ptr = get_field(vm, data, "begin")?.as_native_int()? as usize;
        vm.check_owned_guest_range(ptr, n as usize)?;
        let bytes = vm.read_native(ptr, n as usize)?;
        let Ok(data) = BreakData::load(&bytes) else {
            return Ok(false);
        };
        self.breaks = Some(Arc::new(data));
        Ok(true)
    }
}

fn signatures(vm: &mut Runtime, asm: usize) -> Option<(TypeSig, TypeHandle, TypeHandle, bool)> {
    use TypeSig::{I, Void};
    let init = vm.find_method(asm, LIB, "GetInstance_Injected", 1).ok()?;
    let method = vm.assembly(asm).ok()?.method(init.token).ok()?;
    let init_param = method.signature.params.first()?.clone();
    if !matches_static_icall(method, std::slice::from_ref(&init_param), &I) {
        return None;
    }
    let (span, span_ty) = managed_utf16::parameter(vm, asm, &init_param)?;
    // 6000.0-2 expose MeasureText but not ShapeText. Validate the
    // actual settings signature even on those modules.
    let (raw, shaping) = match vm.find_method(asm, LIB, "ShapeText_Injected", 3) {
        Ok(id) => (id, true),
        Err(_) => (
            vm.find_method(asm, LIB, "MeasureText_Injected", 4).ok()?,
            false,
        ),
    };
    let def = vm.assembly(asm).ok()?.method(raw.token).ok()?;
    let param = def.signature.params.get(1)?.clone();
    if shaping && !matches_static_icall(def, &[I, param.clone(), I], &Void) {
        return None;
    }
    let TypeSig::ByRef(inner) = &param else {
        return None;
    };
    let ty = vm.signature_type(asm, inner, &[], &[]).ok()?;
    if ty.assembly != asm || vm.type_name(&ty).ok()? != SETTINGS {
        return None;
    }
    Some((span, span_ty, ty, shaping))
}

pub(super) fn install(
    vm: &mut Runtime,
    asm: usize,
    engine: &Shared,
    state: &Arc<Mutex<Infos>>,
    arrays: Option<&crate::native::bind::mesh::ArrayCapsule>,
    allocator: &Allocator,
) -> bool {
    use TypeSig::{Bool, I, I4};
    let Some((span, span_ty, ty, shaping)) = signatures(vm, asm) else {
        return false;
    };
    // Select the ABI from the loaded module. In particular a version
    // string alone cannot establish whether the buffer is pointer-backed.
    let Ok(module) = vm.assembly(asm) else {
        return false;
    };
    let Ok(def) = module.type_def(ty.token) else {
        return false;
    };
    let field = |name: &str, sig: &TypeSig| {
        def.fields.iter().any(|tok| {
            module
                .field(*tok)
                .is_ok_and(|f| f.name == name && &f.ty == sig)
        })
    };
    let buffer = field("textBufferPtr", &I) && field("textBufferLength", &I4);
    if buffer == field("text", &TypeSig::String)
        || !field("fontAsset", &I)
        || !field("fontSize", &I4)
    {
        return false;
    }
    let measuring_supported = measure::supported(vm, asm, &ty).is_some();
    if !shaping && !measuring_supported {
        return false;
    }
    let s = state.clone();
    let arg = span_ty.clone();
    register(
        vm,
        asm,
        LIB,
        "TryLoadICUData_Injected",
        std::slice::from_ref(&span),
        Bool,
        move |vm, a| {
            let data = managed_utf16::typed_referenced_value(vm, &a[0], &arg)?;
            let ok = lock(&s, "TextCore")?.try_load_breaks(vm, &data)?;
            Ok(Some(Value::I32(i32::from(ok))))
        },
    );
    let s = state.clone();
    register(
        vm,
        asm,
        LIB,
        "GetInstance_Injected",
        &[span],
        I,
        move |vm, a| {
            let data = managed_utf16::typed_referenced_value(vm, &a[0], &span_ty)?;
            let mut infos = lock(&s, "TextCore")?;
            infos.try_load_breaks(vm, &data)?;
            if infos.library.is_none() {
                infos.next = infos
                    .next
                    .checked_add(1)
                    .ok_or_else(|| host("TextLib handle overflow"))?;
                infos.library = Some(infos.next);
            }
            Ok(Some(Value::NativeInt(infos.library.unwrap())))
        },
    );
    for measuring in [false, true] {
        let mut args = vec![
            "System.IntPtr",
            "UnityEngine.TextCore.NativeTextGenerationSettings&",
            "System.IntPtr",
        ];
        let name = if measuring {
            if !measuring_supported {
                continue;
            }
            args.push("UnityEngine.Vector2&");
            "MeasureText_Injected"
        } else {
            if !shaping {
                continue;
            }
            "ShapeText_Injected"
        };
        let s = state.clone();
        let e = engine.clone();
        let ty = ty.clone();
        vm.bind(MethodKey::new(LIB, name, &args, true), move |vm, a| {
            let lib = a[0].as_native_int()?;
            let id = a[2].as_native_int()?;
            let breaks = {
                let infos = lock(&s, "TextCore")?;
                if Some(lib) != infos.library || !infos.entries.contains_key(&id) {
                    return Err(host("invalid TextLib or TextGenerationInfo"));
                }
                infos.breaks.clone()
            };
            let settings = managed_utf16::typed_referenced_value(vm, &a[1], &ty)?;
            let (mut display, face) = shape(&e, vm, &settings, buffer, breaks)?;
            if measuring {
                let metrics = face.as_ref().map(|f| f.metrics());
                let size = measure::measure(vm, &settings, &mut display, metrics.as_ref())?;
                e.layouts.put_vec2(vm, &a[3], size)?;
            }
            let mut infos = lock(&s, "TextCore")?;
            let editor = infos
                .entries
                .get_mut(&id)
                .ok_or_else(|| host("expired TextGenerationInfo"))?;
            editor.display.release(vm)?;
            editor.display = display;
            Ok(None)
        });
    }

    mesh::install(vm, asm, engine, state, buffer, ty, shaping);
    mesh::install_selection(vm, asm, state, arrays);
    mesh::install_links(vm, asm, engine, state, arrays, allocator);
    if buffer {
        rich::install(vm, asm, engine, state);
    }
    navigation::install(vm, asm, state, engine);
    for name in ["GetParsedTextBuffer", "GetWordsBuffer"] {
        let s = state.clone();
        register(
            vm,
            asm,
            INFO,
            name,
            &[I, TypeSig::ByRef(Box::new(I4))],
            I,
            move |vm, a| {
                let Value::ByRef(out) = &a[1] else {
                    return Err(host("TextCore requires a length reference"));
                };
                let id = a[0].as_native_int()?;
                if id == 0 {
                    vm.write_byref(out, Value::I32(0))?;
                    return Ok(Some(Value::NativeInt(0)));
                }
                let mut infos = lock(&s, "TextCore")?;
                let display = &mut infos
                    .entries
                    .get_mut(&id)
                    .ok_or_else(|| host("invalid TextGenerationInfo"))?
                    .display;
                let (ptr, count) = if name == "GetWordsBuffer" {
                    display.words_ptr(vm)?
                } else {
                    (display.parsed_ptr(vm)?, display.text.len() as i32)
                };
                vm.write_byref(out, Value::I32(count))?;
                Ok(Some(Value::NativeInt(ptr as isize)))
            },
        );
    }
    // 6000.7 Linux 1a3c230 reads display length, 1a3d150 sums the
    // glyph runs and 1a3d570 returns -1 outside them.
    for (owner, name, args, ret) in [
        (LIB, "GetCharacterCount", &[I][..], I4),
        (LIB, "IsMainDirectionRTL", &[I], Bool),
        (INFO, "GetGlyphCount", &[I], I4),
        (INFO, "GetLineCount", &[I], I4),
        (LIB, "GetNumCharactersThatFitWithinWidth", &[I, I4], I4),
        (INFO, "GetLogicalIndexFromGlyphIndex", &[I, I4], I4),
        (SELECT, "GetGlyphIndex", &[I, I4], I4),
    ] {
        let s = state.clone();
        register(vm, asm, owner, name, args, ret, move |_, a| {
            let id = a[0].as_native_int()?;
            if id == 0 && (owner == LIB || owner == SELECT) {
                return Ok(Some(Value::I32(0)));
            }
            let infos = lock(&s, "TextCore")?;
            let display = &infos
                .entries
                .get(&id)
                .ok_or_else(|| host("invalid TextGenerationInfo"))?
                .display;
            Ok(Some(Value::I32(match name {
                "GetCharacterCount" => display.text.len() as i32,
                "IsMainDirectionRTL" => i32::from(display.rtl),
                "GetGlyphCount" => display.glyphs.len() as i32,
                "GetLineCount" => display.line_count,
                "GetNumCharactersThatFitWithinWidth" => display.fitting_units(a[1].as_i32()?),
                "GetGlyphIndex" => display.glyph_index(a[1].as_i32()?),
                "GetLogicalIndexFromGlyphIndex" => display
                    .glyphs
                    .get(a[1].as_i32()? as usize)
                    .map_or(-1, |g| g.logical as i32),
                _ => unreachable!(),
            })))
        });
    }
    shaping
}

// Reuse the original FontAsset.Create wrapper and published face in
// original_font_system_catalogue. Invoke the real instance wrapper, including
// object marshalling and the generated byref conversion.
#[cfg(test)]
pub(in crate::native::bind) fn verify_shape(
    e: &Engine,
    vm: &mut Runtime,
    asm: usize,
    face: Value,
) -> anyhow::Result<()> {
    use crate::native::bind::{collections, extras::put_fields};
    use crysirror_dotnet::clr::value::ManagedByRef;
    let call = |vm: &mut Runtime,
                owner: &str,
                name: &str,
                args: &[Value]|
     -> anyhow::Result<Option<Value>> {
        let m = vm.find_method(asm, owner, name, args.len())?;
        vm.invoke(m, args)
            .map_err(|err| anyhow::anyhow!("{owner}::{name}: {err}"))
    };
    let ty = e.managed_type(vm, LIB)?;
    let lib = Value::Object(vm.new_object(&ty)?);
    let ctor = vm.find_method(asm, LIB, ".ctor", 1)?;
    vm.invoke(ctor, &[lib.clone(), Value::Null])?;
    let shaping = vm.find_method(asm, LIB, "ShapeText_Injected", 3).is_ok();
    let id = if shaping {
        call(vm, INFO, "Create", &[Value::I32(1)])?
    } else {
        call(vm, INFO, "Create", &[])?
    }
    .unwrap();
    let st = e.managed_type(vm, SETTINGS)?;
    let initial = vm.default_value(&st)?;
    let boxed = vm.box_value(initial, &st)?.as_object()?;
    let settings = Value::ByRef(ManagedByRef::Boxed(boxed));
    put_fields(
        vm,
        &settings,
        &[("fontAsset", face.clone()), ("fontSize", Value::I32(28 * 64))],
    )?;
    let reuse = std::cell::Cell::new(false);
    let send =
        |vm: &mut Runtime, text: &str, rtl: bool, name: &str| -> anyhow::Result<Option<Value>> {
            put_fields(
                vm,
                &settings,
                &[("languageDirection", Value::I32(i32::from(rtl)))],
            )?;
            let mut p = 0;
            if e.since(6000, 6) {
                let data: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
                if !data.is_empty() {
                    p = collections::persistent_bytes(e, vm, &data)?;
                }
                put_fields(
                    vm,
                    &settings,
                    &[
                        ("textBufferPtr", Value::NativeInt(p as isize)),
                        ("textBufferLength", Value::I32((data.len() / 2) as i32)),
                    ],
                )?;
            } else {
                let s = Value::Object(vm.string(text)?);
                put_fields(vm, &settings, &[("text", s)])?;
            }
            let val = managed_utf16::typed_referenced_value(vm, &settings, &st)?;
            let mut args = vec![lib.clone(), val, id.clone()];
            let uv = if shaping && name == "GenerateTextInternal" {
                let ty = vm.builtin("System.Boolean");
                let flag = vm.new_array(ty, vec![Value::I32(-1)])?;
                let addr = ManagedByRef::ArrayElement {
                    array: flag,
                    index: 0,
                };
                args.push(Value::ByRef(addr.clone()));
                Some((addr, vm.root(flag)?))
            } else {
                None
            };
            let method = vm.find_method(asm, LIB, name, args.len() - 1)?;
            let result = vm.invoke(method, &args);
            if let Some((addr, _root)) = uv
                && result.is_ok()
            {
                assert_eq!(vm.read_byref(&addr)?.as_i32()?, i32::from(reuse.get()));
            }
            if p != 0 {
                collections::release_bytes(e, vm, p)?;
            }
            Ok(result?)
        };
    let submit =
        |vm: &mut Runtime, text: &str, rtl: bool| send(vm, text, rtl, "ShapeText").map(|_| ());
    let op = |vm: &mut Runtime, owner: &str, name: &str, arg: Option<i32>| -> anyhow::Result<i32> {
        let mut a = vec![id.clone()];
        a.extend(arg.map(Value::I32));
        Ok(call(vm, owner, name, &a)?.unwrap().as_i32()?)
    };
    let measure =
        |vm: &mut Runtime, text: &str, width: i32, wrap: bool| -> anyhow::Result<glam::Vec2> {
            put_fields(
                vm,
                &settings,
                &[
                    ("screenWidth", Value::I32(width)),
                    ("screenHeight", Value::I32(-1)),
                    if shaping {
                        ("wordWrapEnabled", Value::I32(i32::from(wrap)))
                    } else {
                        ("wordWrap", Value::I32(if wrap { 3 } else { 2 }))
                    },
                ],
            )?;
            let out = send(vm, text, false, "MeasureText")?.unwrap();
            Ok(e.layouts.vec2(vm, &out)?)
        };
    let lines = vm.find_method(asm, INFO, "GetLineCount", 1).is_ok();
    let owner = "UnityEngine.TextCore.Text.FontAsset";
    if let Ok(spacing) = vm.find_method(asm, owner, "UpdateNormalSpacingOffset", 2) {
        // Two glyphs leave one tracking gap, measured by the original
        // TextLib wrapper in pixels, after the 26.6 fixed-point conversion.
        let plain = measure(vm, "xx", -1, false)?;
        vm.invoke(spacing.clone(), &[face.clone(), Value::I32(100)])?;
        let spaced = measure(vm, "xx", -1, false)?;
        assert_eq!(spaced.x - plain.x, 28. / 64.);
        vm.invoke(spacing, &[face.clone(), Value::I32(0)])?;
        assert_eq!(measure(vm, "xx", -1, false)?, plain);
        let tabs = vm.find_method(asm, owner, "UpdateTabMultiple", 2)?;
        let wide = measure(vm, "\tx", -1, false)?;
        vm.invoke(tabs.clone(), &[face.clone(), Value::I32(1)])?;
        let narrow = measure(vm, "\tx", -1, false)?;
        assert!(wide.x > narrow.x);
        vm.invoke(tabs, &[face.clone(), Value::I32(4)])?;
        assert_eq!(measure(vm, "\tx", -1, false)?, wide);
    }
    let one = measure(vm, "x", -1, false)?;
    assert!(one.x > 0. && one.y > 0.);
    let fit = "GetNumCharactersThatFitWithinWidth";
    if vm.find_method(asm, LIB, fit, 2).is_ok() {
        let exact = (one.x * 64.) as i32;
        assert_eq!(op(vm, LIB, fit, Some(exact - 1))?, 0);
        assert_eq!(op(vm, LIB, fit, Some(exact))?, 1);
        measure(vm, "xx", 1, true)?;
        assert_eq!(op(vm, LIB, fit, Some(exact))?, 2);
        measure(vm, "xx", -1, false)?;
        assert_eq!(op(vm, LIB, fit, Some(exact))?, 1);
        eprintln!("TextCore fit width OK");
    }
    let wide = measure(vm, "x x", 1, false)?;
    assert!(wide.x > one.x * 2.);
    assert_eq!(wide.y, one.y);
    let narrow = measure(vm, "x x", 1, true)?;
    assert_eq!(narrow.x, one.x);
    assert!(narrow.y > one.y);
    if lines {
        assert_eq!(op(vm, INFO, "GetLineCount", None)?, 2);
    }
    assert_eq!(measure(vm, "x\r\nx", -1, false)?, narrow);
    assert_eq!(measure(vm, "", -1, true)?, glam::Vec2::ZERO);
    if lines {
        assert_eq!(op(vm, INFO, "GetLineCount", None)?, 0);
        submit(vm, "abc", false)?;
        assert_eq!(op(vm, INFO, "GetLineCount", None)?, 0);
        eprintln!("TextCore layout count OK");
    }
    eprintln!("TextCore measure ABI OK");
    put_fields(
        vm,
        &settings,
        &[
            ("screenWidth", Value::I32((one.x * 64.) as i32)),
            ("vertexPadding", Value::I32(64)),
        ],
    )?;
    let generated = send(vm, "x x", false, "GenerateTextInternal")?.unwrap();
    let (ptr, words) = mesh::verify(e, vm, asm, &id, &generated, one, narrow)?;
    if shaping {
        reuse.set(true);
        let second = send(vm, "x x", false, "GenerateTextInternal")?.unwrap();
        assert_eq!(
            get_field(vm, &second, "m_MeshInfosPtr")?.as_native_int()? as usize,
            ptr
        );
        reuse.set(false);
        let first_element =
            u64::from_le_bytes(vm.read_native(ptr, 8)?.try_into().unwrap()) as usize;
        assert_eq!(
            vm.read_native(first_element + 20, 4)?,
            0.25f32.to_le_bytes()
        );
        if e.since(6000, 6) {
            super::tests::write_edit(vm, e, asm, &id, "SetText_Injected", "x x")?;
            for (name, c, a, mask, x, y) in [
                ("MoveGraphicalLineStart", 3, 3, 3, 2, 2),
                ("MoveGraphicalLineEnd", 0, 0, 3, 1, 1),
                ("SelectGraphicalLineStart", 3, 0, 1, 2, 0),
                ("SelectGraphicalLineEnd", 0, 2, 1, 1, 2),
                ("ExpandSelectGraphicalLineStart", 3, 1, 3, 0, 3),
                ("ExpandSelectGraphicalLineEnd", 1, 2, 3, 3, 1),
            ] {
                op(vm, SELECT, "SetCursorIndex", Some(c))?;
                op(vm, SELECT, "SetSelectIndex", Some(a))?;
                assert_eq!(op(vm, SELECT, name, None)?, mask, "{name}");
                assert_eq!(
                    op(vm, SELECT, "GetCursorIndexNoValidation", None)?,
                    x,
                    "{name}"
                );
                assert_eq!(
                    op(vm, SELECT, "GetSelectIndexNoValidation", None)?,
                    y,
                    "{name}"
                );
            }
            op(vm, SELECT, "SetCursorIndex", Some(3))?;
            op(vm, SELECT, "SetSelectIndex", Some(3))?;
            assert_eq!(op(vm, EDIT, "DeleteLineBack", None)?, 11);
            let text = call(vm, EDIT, "GetText", std::slice::from_ref(&id))?.unwrap();
            assert_eq!(String::from_utf16(&vm.string_value(&text)?)?, "x ");
            // The following selection tests start with a blank edit buffer.
            super::tests::write_edit(vm, e, asm, &id, "SetText_Injected", "")?;
            eprintln!("TextCore wrapped editing OK");
        }
        let empty = send(vm, "", false, "GenerateTextInternal")?.unwrap();
        assert_eq!(get_field(vm, &empty, "meshInfoCount")?.as_i32()?, 0);
        assert_eq!(vm.domain_storage_length(ptr), None);
        if let Some(w) = words {
            assert_eq!(vm.domain_storage_length(w), None);
        }
    }
    let rects = |vm: &mut Runtime| -> anyhow::Result<()> {
        if e.since(6000, 5) {
            let array = call(vm, LIB, "GetHyperlinkRects", std::slice::from_ref(&id))?
                .unwrap()
                .as_object()?;
            let _root = vm.root(array)?;
            let mut ys = Vec::new();
            for index in 0..2 {
                let rect = vm.read_byref(&ManagedByRef::ArrayElement { array, index })?;
                let Value::Struct(s) = &rect else {
                    anyhow::bail!("expected link Rect")
                };
                let bytes = vm.native_value_image(&s.ty, &rect)?;
                let f = |at: usize| f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
                assert!(f(8) > 0.);
                assert_eq!(f(12), one.y);
                ys.push(f(4));
            }
            assert_eq!(ys[1] - ys[0], narrow.y - one.y);
            assert!(
                vm.read_byref(&ManagedByRef::ArrayElement { array, index: 2 })
                    .is_err()
            );
            eprintln!("TextCore hyperlink rectangles OK");
        }
        Ok(())
    };
    if !e.since(6000, 6) {
        // Use the installed managed constructor so the span has exactly the
        // font, colour, alignment and unit defaults from this release.
        let make = vm.find_method(asm, SETTINGS, "CreateTextSpan", 0)?;
        let span = vm.invoke(make, std::slice::from_ref(&settings))?.unwrap();
        let ty = e.managed_type(vm, "UnityEngine.TextCore.TextSpan")?;
        let box_id = vm.box_value(span, &ty)?.as_object()?;
        let span = Value::ByRef(ManagedByRef::Boxed(box_id));
        let mut spans = Vec::new();
        for (start, len, link) in [(0, 1, -1), (1, 2, 37)] {
            put_fields(
                vm,
                &span,
                &[
                    ("startIndex", Value::I32(start)),
                    ("length", Value::I32(len)),
                    ("linkID", Value::I32(link)),
                ],
            )?;
            spans.push(managed_utf16::typed_referenced_value(vm, &span, &ty)?);
        }
        let ar = vm.new_array(ty, spans)?;
        put_fields(vm, &settings, &[("textSpans", Value::Object(ar))])?;
        send(vm, "x x", false, "GenerateTextInternal")?;
        let pos = |vm: &mut Runtime, i| {
            call(
                vm,
                SELECT,
                "GetCursorPositionFromLogicalIndex",
                &[id.clone(), Value::I32(i)],
            )
            .map(|v| v.unwrap())
        };
        let hit = |vm: &mut Runtime, point: Value| -> anyhow::Result<i32> {
            Ok(call(vm, LIB, "FindIntersectingLink", &[point, id.clone()])?
                .unwrap()
                .as_i32()?)
        };
        let edge = pos(vm, 1)?;
        assert_eq!(hit(vm, edge)?, -1);
        let target = pos(vm, 2)?;
        assert_eq!(hit(vm, target.clone())?, 37);
        rects(vm)?;
        assert!(send(vm, "x", false, "GenerateTextInternal").is_err());
        assert_eq!(hit(vm, target.clone())?, 37);
        put_fields(vm, &settings, &[("textSpans", Value::Null)])?;
        send(vm, "x x", false, "GenerateTextInternal")?;
        assert_eq!(hit(vm, target)?, -1);
        eprintln!("TextCore span links OK");
    } else {
        let parser = "UnityEngine.TextCore.NativeRichTextParser";
        put_fields(vm, &settings, &[("richTextEnabled", Value::I32(1))])?;
        for (tag, value, hyper) in [
            ("x<link=\"tag\"> x</link>", "tag", 0),
            ("x<link=changed> x</link>", "changed", 0),
            ("x<a href='address'> x</a>", "address", 1),
        ] {
            send(vm, tag, false, "GenerateTextInternal")?;
            assert_eq!(
                call(vm, parser, "GetLinkCount", std::slice::from_ref(&id))?
                    .unwrap()
                    .as_i32()?,
                1
            );
            let array = call(vm, parser, "GetAllLinks", std::slice::from_ref(&id))?
                .unwrap()
                .as_object()?;
            let _root = vm.root(array)?;
            let record = vm.read_byref(&ManagedByRef::ArrayElement { array, index: 0 })?;
            assert_eq!(get_field(vm, &record, "id")?.as_i32()?, 0);
            assert_eq!(get_field(vm, &record, "isHyperlink")?.as_i32()?, hyper);
            assert_eq!(
                String::from_utf16(&vm.string_value(&get_field(vm, &record, "value")?)?)?,
                value
            );
            for (i, want, body) in [(0, -1, ""), (2, 0, " x")] {
                let pos = call(
                    vm,
                    SELECT,
                    "GetCursorPositionFromLogicalIndex",
                    &[id.clone(), Value::I32(i)],
                )?
                .unwrap();
                assert_eq!(
                    call(vm, LIB, "FindIntersectingLink", &[pos.clone(), id.clone()])?
                        .unwrap()
                        .as_i32()?,
                    want
                );
                if e.since(6000, 7) {
                    let ty = vm.builtin("System.Int32");
                    let array = vm.new_array(ty, vec![Value::I32(-9)])?;
                    let _root = vm.root(array)?;
                    let out = ManagedByRef::ArrayElement { array, index: 0 };
                    let shown = call(
                        vm,
                        LIB,
                        "GetIntersectingLinkText",
                        &[pos, id.clone(), Value::ByRef(out.clone())],
                    )?
                    .unwrap();
                    assert_eq!(vm.read_byref(&out)?.as_i32()?, want);
                    assert_eq!(String::from_utf16(&vm.string_value(&shown)?)?, body);
                }
            }
        }
        rects(vm)?;
        if e.since(6000, 7) {
            eprintln!("TextCore link text OK");
        }
        put_fields(vm, &settings, &[("richTextEnabled", Value::I32(0))])?;
        send(vm, "x x", false, "GenerateTextInternal")?;
        assert_eq!(
            call(vm, parser, "GetLinkCount", std::slice::from_ref(&id))?
                .unwrap()
                .as_i32()?,
            0
        );
        eprintln!("TextCore parsed links OK");
    }
    eprintln!("TextCore mesh ABI OK");
    if !shaping {
        call(vm, INFO, "Destroy", std::slice::from_ref(&id))?;
        return Ok(());
    }
    let parsed = vm.find_method(asm, INFO, "GetParsedTextBuffer", 2).is_ok();
    let borrow = |vm: &mut Runtime, expected: &str| -> anyhow::Result<usize> {
        let ty = vm.builtin("System.Int32");
        let array = vm.new_array(ty, vec![Value::I32(-1)])?;
        let _root = vm.root(array)?;
        let r = ManagedByRef::ArrayElement { array, index: 0 };
        let ptr = call(
            vm,
            INFO,
            "GetParsedTextBuffer",
            &[id.clone(), Value::ByRef(r.clone())],
        )?
        .unwrap()
        .as_native_int()? as usize;
        let units = expected.encode_utf16().count();
        assert_eq!(vm.read_byref(&r)?.as_i32()?, units as i32);
        if units == 0 {
            assert_eq!(ptr, 0);
        } else {
            assert_eq!(vm.domain_storage_length(ptr), Some(2 * units));
            assert_eq!(
                vm.read_native(ptr, 2 * units)?,
                expected
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes)
                    .collect::<Vec<_>>()
            );
        }
        let s = call(vm, INFO, "GetParsedText", std::slice::from_ref(&id))?.unwrap();
        assert_eq!(String::from_utf16(&vm.string_value(&s)?)?, expected);
        if vm.find_method(asm, INFO, "GetParsedTextLength", 1).is_ok() {
            assert_eq!(op(vm, INFO, "GetParsedTextLength", None)?, units as i32);
        }
        Ok(ptr)
    };
    submit(vm, "A🚲BC", false)?;
    let old = if parsed {
        Some(borrow(vm, "A🚲BC")?)
    } else {
        None
    };
    assert_eq!(op(vm, LIB, "GetCharacterCount", None)?, 5);
    assert_eq!(op(vm, INFO, "GetGlyphCount", None)?, 4);
    if e.since(6000, 6) {
        for (g, want) in [(-1, -1), (0, 0), (1, 1), (2, 3), (3, 4), (4, -1)] {
            assert_eq!(
                op(vm, INFO, "GetLogicalIndexFromGlyphIndex", Some(g))?,
                want
            );
        }
        for (logical, want) in (-1..=6).zip([0, 0, 1, 1, 2, 3, 4, 4]) {
            assert_eq!(op(vm, SELECT, "GetGlyphIndex", Some(logical))?, want);
        }
        assert_eq!(op(vm, SELECT, "SetCursorIndex", Some(99))?, 1);
        assert_eq!(op(vm, SELECT, "SetSelectIndex", Some(1))?, 1);
        assert_eq!(op(vm, SELECT, "GetHasSelection", None)?, 1);
        assert_eq!(op(vm, SELECT, "GetCursorIndexNoValidation", None)?, 5);
        assert_eq!(op(vm, SELECT, "GetCursorIndex", None)?, 0);
        let strval = call(vm, SELECT, "GetSelectedText", std::slice::from_ref(&id))?.unwrap();
        assert_eq!(String::from_utf16(&vm.string_value(&strval)?)?, "🚲BC");
        assert_eq!(op(vm, SELECT, "SelectNone", None)?, 2);
        assert_eq!(op(vm, SELECT, "GetHasSelection", None)?, 0);
        assert_eq!(op(vm, SELECT, "MoveTextStart", None)?, 3);
        assert_eq!(op(vm, SELECT, "SelectTextEnd", None)?, 1);
        assert_eq!(op(vm, SELECT, "MoveTextEnd", None)?, 2);
        assert_eq!(op(vm, SELECT, "SetRevealCursor", Some(1))?, 1);
        call(
            vm,
            EDIT,
            "EnableCursorPreviewState",
            &[id.clone(), Value::I32(2)],
        )?;
        assert_eq!(op(vm, EDIT, "OnBlur", None)?, 7);
        assert_eq!(op(vm, SELECT, "GetCursorIndexNoValidation", None)?, 5);
        assert_eq!(op(vm, SELECT, "GetRevealCursor", None)?, 0);
        // Shape failure must preserve both the selection and the last glyph run.
        for n in [5, -1, i32::MAX] {
            put_fields(
                vm,
                &settings,
                &[
                    ("textBufferPtr", Value::NativeInt(1)),
                    ("textBufferLength", Value::I32(n)),
                ],
            )?;
            let method = vm.find_method(asm, LIB, "ShapeText", 2)?;
            let val = managed_utf16::typed_referenced_value(vm, &settings, &st)?;
            assert!(vm.invoke(method, &[lib.clone(), val, id.clone()]).is_err());
            assert_eq!(op(vm, INFO, "GetGlyphCount", None)?, 4);
        }
    }
    if let Some(ptr) = old {
        assert_eq!(borrow(vm, "A🚲BC")?, ptr);
    }
    submit(vm, "A\u{301}B", false)?;
    if let Some(ptr) = old {
        assert!(vm.domain_storage_length(ptr).is_none());
        borrow(vm, "A\u{301}B")?;
    }
    assert_eq!(op(vm, LIB, "GetCharacterCount", None)?, 3);
    assert_eq!(op(vm, INFO, "GetGlyphCount", None)?, 2);
    if e.since(6000, 6) {
        for (logical, want) in (-1..=4).zip([0, 0, 0, 1, 2, 2]) {
            assert_eq!(op(vm, SELECT, "GetGlyphIndex", Some(logical))?, want);
        }
    }
    submit(vm, "אבג", true)?;
    if vm.find_method(asm, LIB, "IsMainDirectionRTL", 1).is_ok() {
        assert_eq!(op(vm, LIB, "IsMainDirectionRTL", None)?, 1);
    }
    assert_eq!(op(vm, INFO, "GetGlyphCount", None)?, 3);
    if e.since(6000, 6) {
        assert_eq!(op(vm, INFO, "GetLogicalIndexFromGlyphIndex", Some(0))?, 2);
        for (logical, want) in (-1..=4).zip([2, 2, 1, 0, 1, 1]) {
            assert_eq!(op(vm, SELECT, "GetGlyphIndex", Some(logical))?, want);
        }
    }
    assert_eq!(op(vm, SELECT, "NextCodePointIndex", Some(2))?, 1);
    assert_eq!(op(vm, SELECT, "PreviousCodePointIndex", Some(2))?, 3);
    submit(vm, "日🚲A\u{301}本", false)?;
    for (start, end) in [(0, 1), (1, 3), (3, 5), (5, 6)] {
        assert_eq!(op(vm, SELECT, "NextCodePointIndex", Some(start))?, end);
        assert_eq!(op(vm, SELECT, "PreviousCodePointIndex", Some(end))?, start);
    }
    if e.since(6000, 5) {
        assert_eq!(op(vm, SELECT, "GetValidPointIndex", Some(2))?, 3);
        assert_eq!(op(vm, SELECT, "GetValidPointIndex", Some(4))?, 5);
    }
    submit(vm, "a\r\nb\nc", false)?;
    if e.since(6000, 6) {
        op(vm, SELECT, "MoveTextStart", None)?;
        for (name, mask, cursor, anchor) in [
            ("MoveRight", 3, 1, 1),
            ("SelectRight", 1, 3, 1),
            ("MoveLeft", 1, 1, 1),
            ("SelectLeft", 1, 0, 1),
            ("MoveParagraphForward", 3, 3, 3),
            ("SelectParagraphForward", 1, 5, 3),
            ("SelectParagraphBackward", 1, 3, 3),
            ("MoveParagraphBackward", 3, 0, 0),
            ("SelectToEndOfParagraph", 1, 1, 0),
            ("SelectToNextParagraph", 1, 3, 0),
            ("SelectToPreviousParagraph", 1, 0, 0),
            ("SelectCurrentParagraph", 1, 3, 0),
            ("SelectToStartOfParagraph", 0, 3, 0),
            ("MoveLineEnd", 3, 4, 4),
            ("MoveLineStart", 3, 3, 3),
            ("MoveParagraphBackward", 3, 0, 0),
            ("MoveLineEnd", 3, 1, 1),
        ] {
            assert_eq!(op(vm, SELECT, name, None)?, mask, "{name}");
            assert_eq!(
                op(vm, SELECT, "GetCursorIndexNoValidation", None)?,
                cursor,
                "{name}"
            );
            assert_eq!(
                op(vm, SELECT, "GetSelectIndexNoValidation", None)?,
                anchor,
                "{name}"
            );
        }
    } else {
        let ty = vm.builtin("System.Int32");
        let array = vm.new_array(ty, vec![Value::I32(1), Value::I32(1)])?;
        let _root = vm.root(array)?;
        let cursor = ManagedByRef::ArrayElement { array, index: 0 };
        let anchor = ManagedByRef::ArrayElement { array, index: 1 };
        call(
            vm,
            SELECT,
            "SelectCurrentParagraph",
            &[
                id.clone(),
                Value::ByRef(cursor.clone()),
                Value::ByRef(anchor.clone()),
            ],
        )?;
        assert_eq!(vm.read_byref(&cursor)?.as_i32()?, 3);
        assert_eq!(vm.read_byref(&anchor)?.as_i32()?, 0);
        for (name, expected) in [
            ("SelectToEndOfParagraph", 4),
            ("SelectToStartOfParagraph", 3),
            ("SelectToNextParagraph", 5),
            ("SelectToPreviousParagraph", 3),
        ] {
            call(
                vm,
                SELECT,
                name,
                &[id.clone(), Value::ByRef(cursor.clone())],
            )?;
            assert_eq!(vm.read_byref(&cursor)?.as_i32()?, expected, "{name}");
        }
    }
    if e.since(6000, 6) {
        let original = "月🚲海";
        submit(vm, original, false)?;
        let read = |vm: &mut Runtime| -> anyhow::Result<String> {
            let result = call(vm, EDIT, "GetText", std::slice::from_ref(&id))?.unwrap();
            Ok(String::from_utf16(&vm.string_value(&result)?)?)
        };
        let gui = || crate::native::bind::imgui::state::gui(e);
        gui()?.copy_buffer = "previous".to_string();
        for (method, cursor, anchor, mask) in [
            ("Delete", 1, 1, 8),
            ("Backspace", 3, 3, 11),
            ("Cut", 3, 1, 9),
        ] {
            super::tests::write_edit(vm, e, asm, &id, "SetText_Injected", original)?;
            op(vm, SELECT, "SetCursorIndex", Some(cursor))?;
            op(vm, SELECT, "SetSelectIndex", Some(anchor))?;
            assert_eq!(op(vm, EDIT, method, None)?, mask, "{method}");
            assert_eq!(read(vm)?, "月海");
            assert_eq!(op(vm, SELECT, "GetCursorIndexNoValidation", None)?, 1);
            assert_eq!(op(vm, SELECT, "GetSelectIndexNoValidation", None)?, 1);
            assert_eq!(
                gui()?.copy_buffer,
                if method == "Cut" { "🚲" } else { "previous" }
            );
        }
        assert_eq!(op(vm, EDIT, "Cut", None)?, 0);
        assert_eq!(gui()?.copy_buffer, "🚲");
        eprintln!("TextCore deletion and isolated copy buffer OK");
    }
    eprintln!("TextCore caret and paragraph motion OK");
    let line = "ab  cd! e";
    submit(vm, line, false)?;
    assert_eq!(op(vm, SELECT, "GetStartOfNextWord", Some(0))?, 4);
    assert_eq!(op(vm, SELECT, "GetEndOfPreviousWord", Some(4))?, 0);
    let bounds = if e.since(6000, 6) {
        "ComputeWordBounds"
    } else {
        "SelectCurrentWord"
    };
    let ty = vm.builtin("System.Int32");
    let array = vm.new_array(ty, vec![Value::I32(-7); 2])?;
    let _root = vm.root(array)?;
    let start = ManagedByRef::ArrayElement { array, index: 0 };
    let end = ManagedByRef::ArrayElement { array, index: 1 };
    for (pos, left, right) in [(1, 0, 2), (3, -1, 4), (5, 4, 6), (6, 6, 7), (9, 8, 9)] {
        call(
            vm,
            SELECT,
            bounds,
            &[
                id.clone(),
                Value::I32(pos),
                Value::ByRef(start.clone()),
                Value::ByRef(end.clone()),
            ],
        )?;
        assert_eq!(
            (
                vm.read_byref(&start)?.as_i32()?,
                vm.read_byref(&end)?.as_i32()?
            ),
            (left, right),
            "{bounds} index={pos}"
        );
    }
    if e.since(6000, 6) {
        super::tests::write_edit(vm, e, asm, &id, "SetText_Injected", line)?;
        op(vm, SELECT, "MoveTextStart", None)?;
        for (name, mask, cursor, anchor) in [
            ("MoveWordRight", 3, 4, 4),
            ("SelectCurrentWord", 1, 6, 4),
            ("MoveWordLeft", 3, 0, 0),
            ("SelectToStartOfNextWord", 1, 4, 0),
            ("MoveToStartOfNextWord", 2, 4, 4),
            ("SelectWordRight", 1, 6, 4),
            ("SelectWordLeft", 1, 4, 4),
            ("SelectToEndOfPreviousWord", 1, 0, 4),
            ("MoveToEndOfPreviousWord", 2, 0, 0),
        ] {
            assert_eq!(op(vm, SELECT, name, None)?, mask, "{name}");
            assert_eq!(
                (
                    op(vm, SELECT, "GetCursorIndexNoValidation", None)?,
                    op(vm, SELECT, "GetSelectIndexNoValidation", None)?
                ),
                (cursor, anchor),
                "{name}"
            );
        }
        for (method, pos, mask, want) in [
            ("DeleteWordBack", 4, 11, "cd! e"),
            ("DeleteWordForward", 4, 8, "ab  ! e"),
        ] {
            super::tests::write_edit(vm, e, asm, &id, "SetText_Injected", line)?;
            op(vm, SELECT, "SetCursorIndex", Some(pos))?;
            op(vm, SELECT, "SetSelectIndex", Some(pos))?;
            assert_eq!(op(vm, EDIT, method, None)?, mask, "{method}");
            let result = call(vm, EDIT, "GetText", std::slice::from_ref(&id))?.unwrap();
            assert_eq!(
                String::from_utf16(&vm.string_value(&result)?)?,
                want,
                "{method}"
            );
        }
        eprintln!("TextCore word deletion OK");
    }
    for (sample, first, second) in [
        ("今日は晴れ", 2, 3),
        ("中文文本", 2, 4),
        ("ประเทศไทย", 9, 9),
    ] {
        submit(vm, sample, false)?;
        assert_eq!(
            op(vm, SELECT, "GetStartOfNextWord", Some(0))?,
            first,
            "{sample}"
        );
        assert_eq!(
            op(vm, SELECT, "GetStartOfNextWord", Some(first))?,
            second,
            "{sample}"
        );
        assert_eq!(
            op(vm, SELECT, "GetEndOfPreviousWord", Some(first))?,
            0,
            "{sample}"
        );
    }
    eprintln!("TextCore dictionary boundaries OK");
    eprintln!("TextCore word motion and bounds OK");
    if e.since(6000, 5) {
        let load = |vm: &mut Runtime, data: Vec<u8>| -> anyhow::Result<bool> {
            let bytes = vm.new_byte_array(data)?;
            let _root = vm.root(bytes)?;
            Ok(call(vm, LIB, "TryLoadICUData", &[Value::Object(bytes)])?
                .unwrap()
                .as_i32()?
                != 0)
        };
        assert!(!load(vm, Vec::new())?);
        assert!(!load(vm, vec![0; 64])?);
        if let Some(path) = std::env::var_os("UNITY_ICU_POSIX") {
            // The icudt73l word_POSIX rules split periods inside words.
            // Only a new shape may replace the existing display's table.
            let get_start = |vm: &mut Runtime| -> anyhow::Result<i32> {
                call(
                    vm,
                    SELECT,
                    bounds,
                    &[
                        id.clone(),
                        Value::I32(1),
                        Value::ByRef(start.clone()),
                        Value::ByRef(end.clone()),
                    ],
                )?;
                Ok(vm.read_byref(&start)?.as_i32()?)
            };
            submit(vm, "a.b", false)?;
            assert_eq!(get_start(vm)?, 0);
            let mut data = vec![0; 8];
            data.extend(std::fs::read(path)?);
            assert!(load(vm, data)?);
            assert_eq!(get_start(vm)?, 0);
            assert!(load(vm, vec![0; 64])?);
            submit(vm, "a.b", false)?;
            assert_eq!(get_start(vm)?, 1);
            eprintln!("TextCore external ICU POSIX OK");
        }
    }
    submit(vm, "", false)?;
    assert_eq!(op(vm, SELECT, "NextCodePointIndex", Some(0))?, 0);
    assert_eq!(op(vm, INFO, "GetGlyphCount", None)?, 0);
    let owned = if parsed {
        borrow(vm, "")?;
        submit(vm, "abc\0xyz", false)?;
        Some(borrow(vm, "abc\0xyz")?)
    } else {
        None
    };
    call(vm, INFO, "Destroy", std::slice::from_ref(&id))?;
    if let Some(ptr) = owned {
        assert!(vm.domain_storage_length(ptr).is_none());
        eprintln!("TextCore original parsed text and borrowed view retirement OK");
    }
    assert!(op(vm, LIB, "GetCharacterCount", None).is_err());
    eprintln!("TextLib shaped UTF-16 and RTL, empty update and retirement OK");
    Ok(())
}

#[cfg(test)]
#[test]
fn textcore_edit_display_and_preview_boundaries() {
    // 6000.7.0f1 Linux x64, TextSelectionService and OnBlur with one
    // shaped display and a longer uncommitted edit. Include reversed
    // and out-of-range selections, and a saved cursor past the end.
    for n in [0, 3, 5] {
        for (cursor, anchor) in [(-1, 3), (1, 5), (3, 8), (5, 5), (0, 0), (1, 0), (7, 7)] {
            let create = || Editor {
                text: vec![0; 9],
                display: Display {
                    text: "ABCDE".encode_utf16().take(n as usize).collect(),
                    ..Display::default()
                },
                cursor,
                anchor,
                alternate: Some(9),
                horizontal: true,
                ..Editor::default()
            };
            let (a, b) = (cursor.clamp(0, n), anchor.clamp(0, n));
            let changed = |x, y| i32::from(x != cursor) | (i32::from(y != anchor) << 1);
            for (name, pair, mask) in [
                ("GetHasSelection", (a, b), i32::from(a != b)),
                ("SelectNone", (a, a), changed(a, a)),
                ("SelectTextEnd", (n, anchor), changed(n, anchor)),
                ("MoveTextEnd", (n, n), changed(n, n)),
            ] {
                let mut ed = create();
                assert_eq!(ed.display_operation(name), mask);
                assert_eq!(ed.endpoints(), pair);
                assert_eq!(ed.horizontal, name != "SelectNone");
                assert_eq!(ed.alternate, (name != "SelectNone").then_some(9));
            }
            for saved in [None, Some(2), Some(5)] {
                for reveal in [false, true] {
                    let mut ed = create();
                    ed.reveal = reveal;
                    ed.preview = saved.map(|x| (x, 2));
                    let x = saved.unwrap_or(cursor).clamp(0, n);
                    assert_eq!(
                        ed.display_operation("OnBlur"),
                        changed(x, x) | (i32::from(reveal) << 2)
                    );
                    assert_eq!(ed.endpoints(), (x, x));
                    assert!(
                        !ed.reveal
                            && !ed.horizontal
                            && ed.alternate.is_none()
                            && ed.preview.is_none()
                    );
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn textcore_edit_visual_to_logical_clusters() {
    // Original 6000.7 GetGlyphIndex with authored cluster runs, including
    // a split cluster and an end caret whose position differs from glyph count.
    for (pos, units, want) in [
        (&[0, 1, 3, 4][..], 5, &[0, 0, 1, 1, 2, 3, 4, 4][..]),
        (&[0, 2], 3, &[0, 0, 0, 1, 2, 2]),
        (&[2, 1, 0], 3, &[2, 2, 1, 0, 1, 1]),
        (&[0, 0, 2], 3, &[0, 0, 0, 2, 3, 3]),
        (&[0, 1, 1], 2, &[0, 0, 1, 2, 2]),
    ] {
        let d = Display {
            text: vec![0; units],
            glyphs: pos
                .iter()
                .map(|&logical| Utf16Glyph {
                    id: 1,
                    logical,
                    offset: [0.; 2],
                    advance: [1., 0.],
                })
                .collect(),
            ..Display::default()
        };
        for (logical, &expected) in (-1..=units as i32 + 1).zip(want) {
            assert_eq!(d.glyph_index(logical), expected);
        }
    }
}
