// SPDX-License-Identifier: MPL-2.0
//! TextCore system fonts are the outline faces published to this client.
//! Paths are virtual selectors. A path is always rechecked against the live
//! catalogue, never opened as a host file. Only the selected face is copied.
use super::*;
use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};

const REFERENCE: &str = "UnityEngine.TextCore.LowLevel.FontReference";
const ROOT: &str = "C:/Windows/Fonts/";

struct Entry {
    family: String,
    style: String,
    index: i32,
    path: String,
}

impl Entry {
    fn value(&self, e: &Engine, vm: &mut Runtime) -> R<Value> {
        let fields = [
            ("familyName", Value::Object(vm.string(&self.family)?)),
            ("styleName", Value::Object(vm.string(&self.style)?)),
            ("faceIndex", Value::I32(self.index)),
            ("filePath", Value::Object(vm.string(&self.path)?)),
        ];
        make_struct(e, vm, REFERENCE, &fields)
    }
}

pub(in crate::native::bind) fn is_path(path: &str) -> bool {
    path.replace('\\', "/")
        .get(..ROOT.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(ROOT))
}

fn visit(e: &Engine, mut f: impl FnMut(Entry, &[u8]) -> bool) -> R<()> {
    let Some((library, _)) = e.fonts()?.host.clone() else {
        return Ok(());
    };
    let result = library.visit_outlines(&mut |alias, bytes, index| {
        let Some((family, style)) = FontFace::source_names(bytes, index) else {
            return true;
        };
        if family.is_empty() {
            return true;
        }
        let Ok(index) = i32::try_from(index) else {
            return true;
        };
        let mut hash = DefaultHasher::new();
        alias.hash(&mut hash);
        let extension = match bytes.get(..4) {
            Some(b"ttcf") => "ttc",
            Some(b"OTTO") => "otf",
            _ => "ttf",
        };
        let path = format!("{ROOT}{:016x}.{extension}", hash.finish());
        f(
            Entry {
                family,
                style,
                index,
                path,
            },
            bytes,
        )
    });
    match result {
        Ok(()) | Err(crysirror_core::Error::Unsupported(_)) => Ok(()),
        Err(err) => Err(host(format!("published outline catalogue: {err}"))),
    }
}

pub(in crate::native::bind) fn names(
    e: &Engine,
    vm: &mut Runtime,
    paths: bool,
) -> R<Option<Value>> {
    let mut values = BTreeSet::new();
    visit(e, |entry, _| {
        values.insert(if paths { entry.path } else { entry.family });
        true
    })?;
    Ok(Some(crate::player_bindings::string_array(
        vm,
        values.into_iter(),
    )?))
}

fn lookup(e: &Engine, vm: &Runtime, a: &[Value], copy: bool) -> R<Option<(Entry, Vec<u8>)>> {
    let read = |v: &Value| {
        if v.is_null() {
            Ok(String::new())
        } else {
            crate::native::text(vm, v)
        }
    };
    let family = read(&a[0])?;
    let style = read(&a[1])?;
    let mut found = None;
    visit(e, |entry, data| {
        if entry.family.eq_ignore_ascii_case(&family) && entry.style.eq_ignore_ascii_case(&style) {
            found = Some((entry, if copy { data.to_vec() } else { Vec::new() }));
            return false;
        }
        true
    })?;
    Ok(found)
}

pub(in crate::native::bind) fn source(
    e: &Engine,
    path: &str,
    index: Option<i32>,
) -> R<Option<(Vec<u8>, i32)>> {
    let path = path.replace('\\', "/");
    let mut result = None;
    visit(e, |entry, data| {
        if entry.path.eq_ignore_ascii_case(&path) && index.is_none_or(|i| i == entry.index) {
            result = Some((data.to_vec(), entry.index));
            return false;
        }
        true
    })?;
    Ok(result)
}

pub(super) fn load_path(e: &Engine, path: &str, size: Option<i32>, index: i32) -> R<i32> {
    let Some((bytes, index)) = source(e, path, Some(index))? else {
        return Ok(INVALID_FILE_PATH);
    };
    load(e, bytes, size, index)
}

fn publish(e: &Engine, vm: &mut Runtime, out: &Value, entry: Option<Entry>) -> R<Option<Value>> {
    let value = if let Some(ref entry) = entry {
        entry.value(e, vm)?
    } else {
        let ty = e.managed_type(vm, REFERENCE)?;
        vm.default_value(&ty)?
    };
    put(vm, out, value)?;
    Ok(boolean(entry.is_some()))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // 6000.7 TextSettings forwards the unsigned code point as an Int64.
    // Search in catalogue order without swapping the active FontEngine face.
    on(
        vm,
        e,
        "UnityEngine.TextCore.Text.OSFontFallbackBindings",
        &["TryGetFontReferenceForUnicode"],
        2,
        true,
        |e, vm, a| {
            let unicode = u32::try_from(a[0].as_i64()?).ok().and_then(char::from_u32);
            let mut found = None;
            if let Some(ch) = unicode {
                visit(e, |entry, bytes| {
                    if FontFace::source_has_char(bytes, entry.index as u32, ch) {
                        found = Some(entry);
                        return false;
                    }
                    true
                })?;
            }
            publish(e, vm, &a[1], found)
        },
    );
    for (name, arity) in [
        ("LoadFontFace_by_FamilyName_and_StyleName_Internal", 2),
        (
            "LoadFontFace_With_Size_by_FamilyName_and_StyleName_Internal",
            3,
        ),
    ] {
        on(vm, e, OWNER, &[name], arity, true, |e, vm, a| {
            // UnityPlayer 6000.7 x64 0x1a514c0 returns InvalidFace after
            // a failed lookup, without replacing the active face.
            let Some((entry, data)) = lookup(e, vm, a, true)? else {
                return Ok(Some(Value::I32(INVALID_FACE)));
            };
            let size = a.get(2).map(Value::as_i32).transpose()?;
            Ok(Some(Value::I32(load(e, data, size, entry.index)?)))
        });
    }
    on(
        vm,
        e,
        OWNER,
        &["GetSystemFontNames_Internal"],
        0,
        true,
        |e, vm, _| names(e, vm, false),
    );
    on(
        vm,
        e,
        OWNER,
        &["GetSystemFontReferences"],
        0,
        true,
        |e, vm, _| {
            let mut entries = Vec::new();
            visit(e, |entry, _| {
                entries.push(entry);
                true
            })?;
            let values = entries
                .iter()
                .map(|entry| entry.value(e, vm))
                .collect::<R<Vec<_>>>()?;
            let ty = e.managed_type(vm, REFERENCE)?;
            Ok(Some(Value::Object(vm.new_array(ty, values)?)))
        },
    );
    on(
        vm,
        e,
        OWNER,
        &["TryGetSystemFontReference_Internal"],
        3,
        true,
        |e, vm, a| {
            let entry = lookup(e, vm, a, false)?.map(|(entry, _)| entry);
            publish(e, vm, &a[2], entry)
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use crysirror_core::Result as HostResult;
    use crysirror_core::service::{
        FontHandle, FontInfo, FontJob, FontLibrary, FontLoadSpec, FontLoadState,
    };
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{env, fs, path::PathBuf};

    struct Published(crysirror_text::TextSystem);
    impl FontLibrary for Published {
        fn visit_outlines(&self, f: &mut dyn FnMut(&str, &[u8], u32) -> bool) -> HostResult<()> {
            self.0.visit_outlines(f).unwrap();
            Ok(())
        }
        fn begin(&self, _: FontLoadSpec) -> HostResult<FontJob> {
            unreachable!()
        }
        fn status(&self, _: FontJob) -> HostResult<FontLoadState> {
            unreachable!()
        }
        fn release_job(&self, _: FontJob) -> HostResult<()> {
            unreachable!()
        }
        fn release_font(&self, _: FontHandle) -> HostResult<()> {
            unreachable!()
        }
        fn resolve(&self, _: &str) -> HostResult<Option<FontInfo>> {
            unreachable!()
        }
        fn is_loaded(&self, _: &str) -> HostResult<bool> {
            unreachable!()
        }
    }

    #[test]
    #[ignore = "requires original TextCore managed modules and a local font"]
    fn original_font_system_catalogue() -> anyhow::Result<()> {
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "mscorlib",
            "netstandard",
            "Unity.Scripting",
            "UnityEngine.ScriptingModule",
            "UnityEngine.CoreModule",
            "UnityEngine.TextRenderingModule",
        ] {
            let file = dir.join(format!("{name}.dll"));
            if file.is_file() {
                vm.load_assembly(&fs::read(file)?)?;
            }
        }
        let asm = vm.load_assembly(&fs::read(
            dir.join("UnityEngine.TextCoreFontEngineModule.dll"),
        )?)?;
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let font_assets = vm.load_assembly(&fs::read(
            dir.join("UnityEngine.TextCoreTextEngineModule.dll"),
        )?)?;
        let settings = version.starts_with("6000.7.").then_some(font_assets);
        let e = session::empty_engine_for_target(
            &env::var("UNITY_FRAMEWORK_VERSION")?,
            [800, 600],
            Some(24),
        );
        bind::install(&mut vm, &e);
        let bytes = fs::read(env::var("UNITY_TEST_FONT")?)?;
        let metrics = FontFace::parse(Arc::new(bytes.clone()), 0, 28)?.metrics();
        let mut catalog = crysirror_text::TextSystem::default();
        catalog.add_font("qa", bytes)?;
        e.fonts()?
            .set_host(Some((Arc::new(Published(catalog)), "qa".into())));
        macro_rules! invoke {
            ($name:expr $(, $v:expr)*)=>{{
                let args:&[Value]=&[$($v.clone()),*];
                let m=vm.find_method(asm,OWNER,$name,args.len())?;
                vm.invoke(m,args)?.unwrap()
            }}
        }
        let one = |vm: &Runtime, v: Value| -> R<Value> {
            let ObjectData::Array { elements, .. } = vm.heap.get(v.as_object()?)? else {
                panic!()
            };
            assert_eq!(elements.len(), 1);
            Ok(elements.get(0).unwrap())
        };
        let names = invoke!("GetSystemFontNames");
        let family = one(&vm, names)?;
        assert_eq!(crate::native::text(&vm, &family)?, metrics.family);
        let refs = invoke!("GetSystemFontReferences");
        let entry = one(&vm, refs)?;
        let style = get_field(&vm, &entry, "styleName")?;
        assert_eq!(crate::native::text(&vm, &style)?, metrics.style);
        let path = get_field(&vm, &entry, "filePath")?;
        let filename = crate::native::text(&vm, &path)?;
        assert!(filename.starts_with(ROOT));
        assert_eq!(get_field(&vm, &entry, "faceIndex")?.as_i32()?, 0);
        let ty = e.managed_type(&mut vm, REFERENCE)?;
        let blank = vm.default_value(&ty)?;
        let boxed = vm.box_value(blank, &ty)?.as_object()?;
        let output = Value::ByRef(ManagedByRef::Boxed(boxed));
        assert_eq!(
            invoke!("TryGetSystemFontReference", family, style, output).as_i32()?,
            1
        );
        assert_eq!(
            crate::native::text(&vm, &get_field(&vm, &output, "filePath")?)?,
            filename
        );
        assert_eq!(
            invoke!(
                "LoadFontFace_by_FamilyName_and_StyleName_Internal",
                family,
                style
            )
            .as_i32()?,
            SUCCESS
        );
        assert_eq!(face(&e)?.point_size(), DEFAULT_POINT_SIZE);
        assert_eq!(
            invoke!(
                "LoadFontFace_With_Size_by_FamilyName_and_StyleName_Internal",
                family,
                style,
                Value::I32(28)
            )
            .as_i32()?,
            SUCCESS
        );
        let info = invoke!("GetFaceInfo");
        assert_eq!(get_field(&vm, &info, "m_PointSize")?, Value::F32(28.0));
        let getter = vm.find_method(asm, "UnityEngine.TextCore.FaceInfo", "get_pointSize", 0)?;
        let Value::Struct(record) = &info else {
            panic!()
        };
        let boxed = vm.box_value(info.clone(), &record.ty)?.as_object()?;
        assert_eq!(
            vm.invoke(getter, &[Value::ByRef(ManagedByRef::Boxed(boxed))])?,
            Some(Value::F32(28.0))
        );
        assert_eq!(
            crate::native::text(&vm, &get_field(&vm, &info, "m_FamilyName")?)?,
            metrics.family
        );
        if let Some(settings) = settings {
            let method = vm.find_method(
                settings,
                "UnityEngine.TextCore.Text.TextSettings",
                "TryGetOSFallbackFontReference",
                2,
            )?;
            for (ch, expected) in [(65, 1), (0x10ffff, 0), (0xd800, 0), (0x110000, 0), (66, 1)] {
                let value = vm
                    .invoke(method.clone(), &[Value::I32(ch), output.clone()])?
                    .unwrap();
                assert_eq!(value.as_i32()?, expected);
                let path = get_field(&vm, &output, "filePath")?;
                if expected == 0 {
                    assert!(path.is_null())
                } else {
                    assert_eq!(crate::native::text(&vm, &path)?, filename)
                }
                assert_eq!(face(&e)?.point_size(), 28);
            }
        }
        let rendering = e.managed_type(&vm, "UnityEngine.Font")?.assembly;
        for (op, expected) in [
            ("GetOSInstalledFontNames", &metrics.family),
            ("GetPathsToOSFonts", &filename),
        ] {
            let m = vm.find_method(rendering, "UnityEngine.Font", op, 0)?;
            let value = vm.invoke(m, &[])?.unwrap();
            assert_eq!(&crate::native::text(&vm, &one(&vm, value)?)?, expected);
        }
        if vm.find_method(asm, OWNER, "IsColorFontFace", 0).is_ok() {
            assert_eq!(invoke!("IsColorFontFace").as_i32()?, 0);
        }
        if vm.find_method(asm, OWNER, "IsVariableFontFace", 0).is_ok() {
            assert_eq!(invoke!("IsVariableFontFace").as_i32()?, 0);
        }
        fn verify_map(e: &Engine, vm: &Runtime, array: &Value) -> anyhow::Result<()> {
            let pairs = vm.array_values(array)?;
            let expected = face(e)?.glyph_index(65).unwrap();
            let mut last = None;
            let mut hit = false;
            for pair in pairs {
                let ch = get_field(vm, &pair, "unicode")?.as_i32()?;
                if let Some(prev) = last {
                    assert!(prev < ch)
                }
                last = Some(ch);
                if ch == 65 {
                    assert_eq!(
                        get_field(vm, &pair, "glyphIndex")?.as_i32()?,
                        i32::from(expected)
                    );
                    hit = true;
                }
            }
            assert!(hit);
            Ok(())
        }
        if vm
            .find_method(asm, OWNER, "GetFontCharacterMap_Internal", 0)
            .is_ok()
        {
            let array = invoke!("GetFontCharacterMap_Internal");
            verify_map(&e, &vm, &array)?;
            eprintln!("TextCore current character map OK");
        }
        if let Some(ty) =
            e.managed_type_if_loaded(&vm, "UnityEngine.TextCore.LowLevel.FontFaceHandle")?
        {
            let blank = vm.default_value(&ty)?;
            let boxed = vm.box_value(blank, &ty)?.as_object()?;
            let handle = Value::ByRef(ManagedByRef::Boxed(boxed));
            let result = invoke!(
                "LoadFontFace_With_Size_by_FamilyName_and_StyleName_FontFaceHandle_Internal",
                family,
                style,
                Value::I32(32),
                handle
            );
            assert_eq!(result.as_i32()?, SUCCESS);
            assert_eq!(get_field(&vm, &handle, "pointSize")?.as_i32()?, 32);
            assert_eq!(face(&e)?.point_size(), 28);
            let value = crate::native::math::deref(&vm, &handle)?;
            assert_eq!(invoke!("IsColorFontFace", value).as_i32()?, 0);
            assert_eq!(invoke!("IsVariableFontFace", value).as_i32()?, 0);
            super::super::single::verify_render(&e, &mut vm, asm, &handle)?;
            let array = invoke!("GetFontCharacterMap_FontFaceHandle_Internal", handle);
            verify_map(&e, &vm, &array)?;
            assert_eq!(
                invoke!("UnloadFontFace_FontFaceHandle_Internal", handle).as_i32()?,
                SUCCESS
            );
            assert_eq!(invoke!("IsVariableFontFace", value).as_i32()?, 0);
        }
        super::super::single::verify(&e, &mut vm, asm)?;
        super::super::ligature::verify(&e, &mut vm, asm)?;
        super::super::context::verify(&e, &mut vm, asm)?;
        super::super::asset::verify(&e, &mut vm, font_assets, &info, &path)?;
        let unknown = Value::Object(vm.string("missing-style-42")?);
        assert_eq!(
            invoke!("TryGetSystemFontReference", family, unknown, output).as_i32()?,
            0
        );
        assert!(get_field(&vm, &output, "filePath")?.is_null());
        assert_eq!(
            invoke!(
                "LoadFontFace_by_FamilyName_and_StyleName_Internal",
                family,
                unknown
            )
            .as_i32()?,
            INVALID_FACE
        );
        assert_eq!(face(&e)?.point_size(), 28);
        assert_eq!(
            invoke!(
                "LoadFontFace_With_Size_And_FaceIndex_Internal",
                path,
                Value::I32(21),
                Value::I32(0)
            )
            .as_i32()?,
            0
        );
        assert_eq!(face(&e)?.point_size(), 21);
        e.fonts()?.set_host(None);
        assert_eq!(
            invoke!("LoadFontFace_Internal", path).as_i32()?,
            INVALID_FILE_PATH
        );
        let refs = invoke!("GetSystemFontReferences");
        assert_eq!(array_len(&vm, &refs)?, 0);
        Ok(())
    }

    #[test]
    #[ignore = "requires a variable font, a color font and Unity 6000.7 original modules"]
    fn original_textcore_capabilities() -> anyhow::Result<()> {
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "mscorlib",
            "netstandard",
            "UnityEngine.ScriptingModule",
            "UnityEngine.CoreModule",
        ] {
            let path = dir.join(format!("{name}.dll"));
            if path.is_file() {
                vm.load_assembly(&fs::read(path)?)?;
            }
        }
        let asm = vm.load_assembly(&fs::read(
            dir.join("UnityEngine.TextCoreFontEngineModule.dll"),
        )?)?;
        let e = session::empty_engine_for_target(
            &env::var("UNITY_FRAMEWORK_VERSION")?,
            [800, 600],
            Some(24),
        );
        bind::install(&mut vm, &e);
        let variable = vm.find_method(asm, OWNER, "IsVariableFontFace", 0)?;
        assert_eq!(vm.invoke(variable.clone(), &[])?.unwrap().as_i32()?, 0);
        for (var, is_variable, is_color) in [
            ("UNITY_TEST_VARIABLE_FONT", 1, 0),
            ("UNITY_TEST_COLOR_FONT", 0, 1),
        ] {
            let bytes = fs::read(env::var(var)?)?;
            assert_eq!(load(&e, bytes, Some(32), 0)?, SUCCESS);
            assert_eq!(
                vm.invoke(variable.clone(), &[])?.unwrap().as_i32()?,
                is_variable
            );
            let loaded = face(&e)?;
            let (_, opened) = with_face(&e, None, || {
                state(&e)?.face = Some(loaded);
                Ok(())
            })?;
            let id = opened.unwrap().id;
            let handle = make_struct(
                &e,
                &mut vm,
                "UnityEngine.TextCore.LowLevel.FontFaceHandle",
                &[
                    ("fontInstanceID", Value::I64(id)),
                    ("faceIndex", Value::I32(0)),
                    ("pointSize", Value::I32(32)),
                ],
            )?;
            let color = vm.find_method(asm, OWNER, "IsColorFontFace", 1)?;
            let var = vm.find_method(asm, OWNER, "IsVariableFontFace", 1)?;
            assert_eq!(
                vm.invoke(color.clone(), &[handle.clone()])?
                    .unwrap()
                    .as_i32()?,
                is_color
            );
            assert_eq!(
                vm.invoke(var.clone(), &[handle.clone()])?
                    .unwrap()
                    .as_i32()?,
                is_variable
            );
            close_face(&e, id)?;
            for m in [color, var] {
                assert_eq!(vm.invoke(m, &[handle.clone()])?.unwrap().as_i32()?, 0);
            }
        }
        Ok(())
    }
}

pub(super) fn install_face_queries(
    vm: &mut Runtime,
    e: &Shared,
    arrays: Option<&crate::native::bind::mesh::ArrayCapsule>,
) {
    // Linux 6000.7 player 0x1a72750 reads FT_FACE_FLAG_COLOR,
    // 0x1a727f0 / 0x1a72840 read FT_FACE_FLAG_MULTIPLE_MASTERS.
    for (name, handle, variable) in [
        ("IsColorFontFace", false, false),
        ("IsVariableFontFace", false, true),
        ("IsColorFontFace_FontFaceHandle_Internal", true, false),
        ("IsVariableFontFace_FontFaceHandle_Internal", true, true),
    ] {
        on(
            vm,
            e,
            OWNER,
            &[name],
            usize::from(handle),
            true,
            move |e, vm, a| {
                let s = state(e)?;
                let face = if handle {
                    let id = get_field(vm, &a[0], "fontInstanceID")?.as_i64()?;
                    s.open.get(&id)
                } else {
                    s.face.as_ref()
                };
                Ok(boolean(face.is_some_and(|f| {
                    if variable {
                        f.is_variable()
                    } else {
                        f.is_color()
                    }
                })))
            },
        );
    }
    if let Some(arrays) = arrays {
        for (name, handle) in [
            ("GetFontCharacterMap_FontFaceHandle_Internal_Injected", true),
            ("GetFontCharacterMap_Internal_Injected", false),
        ] {
            let arrays = arrays.clone();
            crate::native::bind::register(
                vm,
                e,
                OWNER,
                name,
                1 + usize::from(handle),
                true,
                Arc::new(move |e, vm, a| {
                    let face = if handle {
                        let id = get_field(vm, &a[0], "fontInstanceID")?.as_i64()?;
                        state(e)?.open.get(&id).cloned()
                    } else {
                        state(e)?.face.clone()
                    };
                    let mut words = Vec::new();
                    if let Some(face) = face {
                        for (glyph, code) in face.character_map() {
                            words.extend([i32::from(glyph), code as i32]);
                        }
                    }
                    arrays.write_words(vm, &a[usize::from(handle)], 2, &words)?;
                    Ok(None)
                }),
            );
        }
    }
}
