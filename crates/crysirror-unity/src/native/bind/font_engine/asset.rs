// SPDX-License-Identifier: MPL-2.0
//! FontAsset owns a shaping face, independent of FontEngine's current
//! rasterization face. Unity 6000.7 TryGetGlyphIndex / TryGetGlyphMetrics
//! (Linux x64 0x1a35bd0, 0x1a35c80) prepare it lazily and clear both out
//! values even for a missing face. Metrics are 26.6, not atlas rectangles.
//! TextLib uses fallback tables. Direct glyph queries target one face.
use super::*;
use crate::native::bind::{managed_utf16, register, text};
use crate::native::math::f32_arg;
use std::collections::HashMap;

mod fallback;
pub(crate) use fallback::{Selection, select};

const ASSET: &str = "UnityEngine.TextCore.Text.FontAsset";
#[derive(Default)]
pub(crate) struct Faces {
    next: isize,
    revision: u64,
    live: HashMap<isize, Asset>,
}

struct Asset {
    text_id: u64,
    table: fallback::Table,
    source: i32,
    path: String,
    index: i32,
    size: f32,
    face: Option<FontFace>,
}

fn faces(e: &Engine) -> R<std::sync::MutexGuard<'_, Faces>> {
    e.text_faces
        .try_lock()
        .map_err(|_| host("reentrant TextCore font asset access"))
}

fn info(vm: &Runtime, v: &Value) -> R<(i32, f32)> {
    let index = get_field(vm, v, "m_FaceIndex")?.as_i32()?;
    let size = f32_arg(&get_field(vm, v, "m_PointSize")?)?;
    Ok((index, size))
}

fn source(e: &Engine, value: &Value) -> R<i32> {
    let ptr = value.as_native_int()?;
    let id = i32::try_from(ptr).map_err(|_| host("invalid Font source pointer"))?;
    if id != 0 && e.world()?.obj(id)?.class != text::CLASS_FONT {
        return Err(host("FontAsset source is not a Font"));
    }
    Ok(id)
}

impl Asset {
    fn prepare(&mut self, e: &Engine) -> R<Option<FontFace>> {
        if !self.size.is_finite() || self.size <= 0. || self.size > 4096. || self.index < 0 {
            return Ok(None);
        }
        if let Some(face) = &self.face {
            return Ok(Some(face.clone()));
        }
        let bytes = if self.source != 0 {
            text::font_bytes(e, self.source)?
        } else {
            Vec::new()
        };
        let data = if !bytes.is_empty() {
            bytes
        } else if system::is_path(&self.path) {
            let Some((bytes, _)) = system::source(e, &self.path, Some(self.index))? else {
                return Ok(None);
            };
            bytes
        } else if !self.path.is_empty() {
            let Some(bytes) = file_bytes(e, &self.path)? else {
                return Ok(None);
            };
            bytes
        } else {
            return Ok(None);
        };
        let face = FontFace::parse(
            Arc::new(data),
            self.index as u32,
            self.size.round().max(1.) as u32,
        )
        .map_err(anyhow_err)?;
        self.face = Some(face.clone());
        Ok(Some(face))
    }
}

fn create(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let (index, size) = info(vm, &a[0])?;
    let source = source(e, &a[1])?;
    let span = e.managed_type(vm, managed_utf16::SPAN)?;
    let path = managed_utf16::read(vm, &a[3], &span, 32768)?.unwrap_or_default();
    // Atlas lookup uses the managed ID, not the FontAsset lifetime token.
    let value = crate::native::math::deref(vm, &a[4])?;
    let text_id = match &value {
        Value::I32(id) => *id as u32 as u64,
        Value::I64(id) => *id as u64,
        Value::Struct(s) => {
            let bytes = vm.native_value_image(&s.ty, &value)?;
            let mut buf = [0; 8];
            if !matches!(bytes.len(), 4 | 8) {
                return Err(host("unexpected FontAsset EntityId width"));
            }
            buf[..bytes.len()].copy_from_slice(&bytes);
            u64::from_le_bytes(buf)
        }
        _ => return Err(host("invalid FontAsset EntityId")),
    };
    let table = fallback::Table::read(e, vm, a)?;
    let mut state = faces(e)?;
    state.next = state
        .next
        .checked_add(1)
        .ok_or_else(|| host("FontAsset handle exhaustion"))?;
    let id = state.next;
    state.live.insert(
        id,
        Asset {
            text_id,
            table,
            source,
            path,
            index,
            size,
            face: None,
        },
    );
    Ok(Some(Value::NativeInt(id)))
}

pub(crate) fn text_id(e: &Engine, handle: isize) -> R<u64> {
    faces(e)?.live.get(&handle).map(|asset| asset.text_id)
        .ok_or_else(|| host("unknown TextCore font asset"))
}

fn query(e: &Engine, vm: &mut Runtime, a: &[Value], metrics: bool) -> R<Option<Value>> {
    let handle = a[0].as_native_int()?;
    let key = a[1].as_i32()? as u32;
    let current = {
        let mut state = faces(e)?;
        if let Some(asset) = state.live.get_mut(&handle) {
            asset.prepare(e)?.map(|face| (face, asset.size))
        } else {
            None
        }
    };
    if metrics {
        let m = current.and_then(|(f, size)| f.shaping_metrics(u16::try_from(key).ok()?, size));
        let output = metrics_value(e, vm, m.unwrap_or_default())?;
        put(vm, &a[2], output)?;
        Ok(boolean(m.is_some()))
    } else {
        let index = current
            .and_then(|(f, _)| f.glyph_index(key))
            .filter(|&g| g != 0);
        put(vm, &a[2], Value::I32(i32::from(index.unwrap_or_default())))?;
        Ok(boolean(index.is_some()))
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    fallback::install(vm, e);
    // Bind the raw signatures. Generated wrappers marshal Font references
    // to native IDs and file paths to UTF-16 spans before entering here.
    for arity in [8, 10, 13, 15] {
        register(
            vm,
            e,
            ASSET,
            "Create_Injected",
            arity,
            true,
            Arc::new(create),
        );
    }
    for arity in [1, 2] {
        register(
            vm,
            e,
            ASSET,
            "Destroy",
            arity,
            true,
            Arc::new(|e, _, a| {
                faces(e)?.live.remove(&a[0].as_native_int()?);
                Ok(None)
            }),
        );
    }
    register(
        vm,
        e,
        ASSET,
        "UpdateFaceInfo_Injected",
        2,
        true,
        Arc::new(|e, vm, a| {
            let (index, size) = info(vm, &a[1])?;
            let mut state = faces(e)?;
            let f = state
                .live
                .get_mut(&a[0].as_native_int()?)
                .ok_or_else(|| host("unknown FontAsset"))?;
            if f.index != index {
                f.face = None;
            }
            f.index = index;
            f.size = size;
            Ok(None)
        }),
    );
    register(
        vm,
        e,
        ASSET,
        "UpdateSourceFontFile_Injected",
        2,
        true,
        Arc::new(|e, _, a| {
            let id = source(e, &a[1])?;
            let mut state = faces(e)?;
            let f = state
                .live
                .get_mut(&a[0].as_native_int()?)
                .ok_or_else(|| host("unknown FontAsset"))?;
            f.source = id;
            f.face = None;
            Ok(None)
        }),
    );
    register(
        vm,
        e,
        ASSET,
        "CreateHbFaceIfNeeded",
        0,
        true,
        Arc::new(|e, _, _| {
            for f in faces(e)?.live.values_mut() {
                f.prepare(e)?;
            }
            Ok(None)
        }),
    );
    for (name, metrics) in [("TryGetGlyphIndex", false), ("TryGetGlyphMetrics", true)] {
        register(
            vm,
            e,
            ASSET,
            name,
            3,
            true,
            Arc::new(move |e, vm, a| query(e, vm, a, metrics)),
        );
    }
}

#[cfg(test)]
pub(super) fn verify(
    e: &Engine,
    vm: &mut Runtime,
    asm: usize,
    face_info: &Value,
    path: &Value,
) -> anyhow::Result<()> {
    use crate::native::math::deref;
    use crysirror_dotnet::clr::value::ManagedByRef;
    let (arity, create) = [8, 10, 13, 15]
        .into_iter()
        .find_map(|n| vm.find_method(asm, ASSET, "Create", n).ok().map(|m| (n, m)))
        .unwrap();
    let id = if arity == 8 {
        Value::I32(42)
    } else {
        let ty = e.managed_type(vm, "UnityEngine.EntityId")?;
        let size = vm.unmanaged_size(&ty)?.unwrap();
        vm.native_value_from_image(&ty, &0x123456780000002au64.to_le_bytes()[..size])?
    };
    let intptr = vm.builtin("System.IntPtr");
    let empty = Value::Object(vm.new_array(intptr, Vec::new())?);
    let mut args = vec![
        face_info.clone(),
        Value::Null,
        Value::Null,
        path.clone(),
        id,
        empty.clone(),
        empty.clone(),
        empty,
    ];
    if arity >= 10 {
        args.push(Value::I32(0x1015));
        if arity >= 13 {
            args.extend([Value::I32(35), Value::F32(0.5), Value::I32(1)]);
        }
        if arity >= 15 {
            args.extend([Value::I32(4), Value::I32(0)]);
        }
        args.push(Value::NativeInt(0));
    }
    let handle = vm.invoke(create, &args)?.unwrap();
    let key = handle.as_native_int()?;
    assert_ne!(key, 0);
    assert!(faces(e)?.live[&key].face.is_none());
    let prepare = vm.find_method(asm, ASSET, "CreateHbFaceIfNeeded", 0)?;
    vm.invoke(prepare, &[])?;
    let first = faces(e)?.live[&key].face.clone().expect("prepared face");
    if vm.find_method(asm, "UnityEngine.TextCore.Text.TextLib", "MeasureText_Injected", 4).is_ok() {
        crate::native::bind::text_edit::verify_shape(e, vm, asm, handle.clone())?;
    }
    let expected = first.glyph_index(65).unwrap();
    assert_eq!(first.point_size(), 28);
    let out = |vm: &mut Runtime, ty: &str| -> anyhow::Result<Value> {
        let ty = if ty.starts_with("System.") {
            vm.builtin(ty)
        } else {
            e.managed_type(vm, ty)?
        };
        let default = vm.default_value(&ty)?;
        let obj = vm.box_value(default, &ty)?.as_object()?;
        Ok(Value::ByRef(ManagedByRef::Boxed(obj)))
    };
    let mut advance = None;
    let metrics = out(vm, "UnityEngine.TextCore.GlyphMetrics")?;
    let index = out(vm, "System.UInt32")?;
    let query = vm.find_method(asm, ASSET, "TryGetGlyphIndex", 3).ok();
    if let Some(get) = query.clone() {
        for (ch, idx) in [(65, expected), (0x10ffff, 0)] {
            let ok = vm
                .invoke(
                    get.clone(),
                    &[handle.clone(), Value::I32(ch), index.clone()],
                )?
                .unwrap();
            assert_eq!(ok.as_i32()?, i32::from(idx != 0));
            assert_eq!(deref(vm, &index)?.as_i32()?, i32::from(idx));
        }
        let m = vm.find_method(asm, ASSET, "TryGetGlyphMetrics", 3)?;
        assert_eq!(
            vm.invoke(
                m,
                &[
                    handle.clone(),
                    Value::I32(i32::from(expected)),
                    metrics.clone()
                ]
            )?
            .unwrap()
            .as_i32()?,
            1
        );
        let width = get_field(vm, &metrics, "m_HorizontalAdvance")?.as_f32()?;
        assert!(width > 0. && (width * 64.).fract() == 0.);
        advance = Some(width);
    }
    let ty = e.managed_type(vm, "UnityEngine.TextCore.FaceInfo")?;
    let obj = vm.box_value(face_info.clone(), &ty)?.as_object()?;
    let updated = Value::ByRef(ManagedByRef::Boxed(obj));
    put_fields(vm, &updated, &[("m_PointSize", Value::F32(14.))])?;
    let update = vm.find_method(asm, ASSET, "UpdateFaceInfo", 2)?;
    let updated = deref(vm, &updated)?;
    vm.invoke(update, &[handle.clone(), updated])?;
    assert_eq!(faces(e)?.live[&key].size, 14.);
    if let Some(width) = advance {
        let m = vm.find_method(asm, ASSET, "TryGetGlyphMetrics", 3)?;
        assert_eq!(
            vm.invoke(
                m,
                &[
                    handle.clone(),
                    Value::I32(i32::from(expected)),
                    metrics.clone()
                ]
            )?
            .unwrap()
            .as_i32()?,
            1
        );
        let scaled = get_field(vm, &metrics, "m_HorizontalAdvance")?.as_f32()?;
        assert!((scaled * 2. - width).abs() <= 1. / 64.);
    }
    fallback::verify(e, vm, asm, &args, &handle)?;
    let mut args = vec![handle.clone()];
    if arity > 8 {
        args.push(Value::NativeInt(0));
    }
    let destroy = vm.find_method(asm, ASSET, "Destroy", args.len())?;
    vm.invoke(destroy, &args)?;
    assert!(!faces(e)?.live.contains_key(&key));
    if query.is_some() {
        let m = vm.find_method(asm, ASSET, "TryGetGlyphMetrics", 3)?;
        assert_eq!(
            vm.invoke(
                m,
                &[handle, Value::I32(i32::from(expected)), metrics.clone()]
            )?
            .unwrap()
            .as_i32()?,
            0
        );
        assert_eq!(
            get_field(vm, &metrics, "m_HorizontalAdvance")?.as_f32()?,
            0.
        );
    }
    Ok(())
}
