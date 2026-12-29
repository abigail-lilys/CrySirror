// SPDX-License-Identifier: MPL-2.0
//! TextCore GPOS SinglePos uses unscaled font design units. The native
//! marshalling list belongs to the engine and is consumed by the copy call.
use super::*;

pub(super) const INVALID_HANDLE: i32 = 102;
pub(super) const LOOKUP_MISMATCH: i32 = 116;
const CURRENT: &str = "PopulateSingleAdjustmentRecordMarshallingArray_from_GlyphIndexes_Injected";
const EXPLICIT: &str =
    "PopulateSingleAdjustmentRecordMarshallingArray_from_GlyphIndexes_FontFaceHandle_Injected";
const COPY: &str = "GetSingleAdjustmentRecordsFromMarshallingArray_Injected";

fn span(e: &Engine, vm: &mut Runtime, v: &Value) -> R<(usize, usize)> {
    let ty = e.managed_type(vm, "UnityEngine.Bindings.ManagedSpanWrapper")?;
    let s = super::super::managed_utf16::typed_referenced_value(vm, v, &ty)?;
    let n = usize::try_from(get_field(vm, &s, "length")?.as_i32()?)
        .map_err(|_| host("negative glyph span length"))?;
    Ok((get_field(vm, &s, "begin")?.as_native_int()? as usize, n))
}

pub(super) fn glyph_span(e: &Engine, vm: &mut Runtime, value: &Value) -> R<Vec<u16>> {
    let (address, len) = span(e, vm, value)?;
    let mut glyphs = Vec::new();
    if len > 0 {
        let size = len
            .checked_mul(4)
            .ok_or_else(|| host("glyph span overflow"))?;
        vm.check_owned_guest_range(address, size)?;
        let data = vm.read_native(address, size)?;
        glyphs.extend(
            data.chunks_exact(4)
                .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                .take_while(|&g| g != 0)
                .filter_map(|g| u16::try_from(g).ok()),
        );
    }
    Ok(glyphs)
}

fn populate(e: &Engine, vm: &mut Runtime, args: &[Value], managed_array: bool) -> R<Option<Value>> {
    let (font, args) = if args.len() == 4 {
        let id = get_field(vm, &args[0], "fontInstanceID")?.as_i64()?;
        (state(e)?.open.get(&id).cloned(), &args[1..])
    } else {
        (state(e)?.face.clone(), args)
    };
    let Some(font) = font else {
        return Ok(Some(Value::I32(INVALID_HANDLE)));
    };
    let Ok(index) = u16::try_from(args[1].as_i32()?) else {
        return Ok(Some(Value::I32(LOOKUP_MISMATCH)));
    };
    let glyphs = if managed_array {
        indexes(vm, &args[0])?
    } else {
        glyph_span(e, vm, &args[0])?
    };
    let Some(records) = font.single_adjustments(index, &glyphs) else {
        return Ok(Some(Value::I32(LOOKUP_MISMATCH)));
    };
    let mut s = state(e)?;
    let count = s
        .singles
        .len()
        .checked_add(records.len())
        .and_then(|n| i32::try_from(n).ok())
        .ok_or_else(|| host("glyph record count overflow"))?;
    put(vm, &args[2], Value::I32(count))?;
    s.singles.extend(records);
    Ok(Some(Value::I32(SUCCESS)))
}

fn copy(e: &Engine, vm: &mut Runtime, args: &[Value]) -> R<Option<Value>> {
    let (address, len) = span(e, vm, &args[0])?;
    let mut s = state(e)?;
    if s.singles.len() > len {
        return Err(host("short single positioning output span"));
    }
    if !s.singles.is_empty() {
        let size = s
            .singles
            .len()
            .checked_mul(20)
            .ok_or_else(|| host("glyph output overflow"))?;
        vm.check_owned_guest_range(address, size)?;
        let mut data = Vec::with_capacity(size);
        for &(id, values) in &s.singles {
            data.extend_from_slice(&u32::from(id).to_le_bytes());
            for v in values {
                data.extend_from_slice(&f32::from(v).to_le_bytes());
            }
        }
        vm.write_native(address, &data)?;
        s.singles.clear();
    }
    Ok(Some(Value::I32(SUCCESS)))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // Run the ManagedSpanWrapper conversions in the original CIL. The
    // general generated-wrapper adapter would pass a managed array here.
    use crysirror_dotnet::clr::runtime::MethodKey;
    // Older TextCore passes a terminated uint[] and a managed output
    // array directly. Keep the public CIL wrappers in control of resizing.
    if let Ok(owner) = e.managed_type(vm, OWNER) {
        let input = CURRENT.trim_end_matches("_Injected");
        let output = COPY.trim_end_matches("_Injected");
        if super::super::native_entry(vm, owner.assembly, OWNER, input, 3).is_some()
            && super::super::native_entry(vm, owner.assembly, OWNER, output, 1).is_some()
        {
            let engine = e.clone();
            vm.bind(MethodKey::new(OWNER, input, &["System.UInt32[]", "System.Int32", "System.Int32&"], true),
                move |vm, a| populate(&engine, vm, a, true));
            let engine = e.clone();
            vm.bind(MethodKey::new(OWNER, output, &["UnityEngine.TextCore.LowLevel.GlyphAdjustmentRecord[]"], true),
                move |vm, a| {
                    let mut state = state(&engine)?;
                    if array_len(vm, &a[0])? < state.singles.len() {
                        return Err(host("short single positioning output array"));
                    }
                    let out = state.singles.iter().map(|&(id, v)| {
                        adjustment_record(&engine, vm, id, v.map(f32::from))
                    }).collect::<R<Vec<_>>>()?;
                    write_elements(vm, &a[0], &out)?;
                    state.singles.clear();
                    Ok(Some(Value::I32(SUCCESS)))
                });
        }
    }
    const SPAN: &str = "UnityEngine.Bindings.ManagedSpanWrapper&";
    const HANDLE: &str = "UnityEngine.TextCore.LowLevel.FontFaceHandle&";
    for (name, sig) in [
        (CURRENT, &[SPAN, "System.Int32", "System.Int32&"][..]),
        (
            EXPLICIT,
            &[HANDLE, SPAN, "System.Int32", "System.Int32&"][..],
        ),
    ] {
        let e = e.clone();
        vm.bind(MethodKey::new(OWNER, name, sig, true), move |vm, a| {
            populate(&e, vm, a, false)
        });
    }
    let e = e.clone();
    vm.bind(MethodKey::new(OWNER, COPY, &[SPAN], true), move |vm, a| {
        copy(&e, vm, a)
    });
}

#[cfg(test)]
const FIRST: &[u16] = &[
    1, 4, 1, 0, 1, 8, 1, 14, 15, 0xfffd, 5, 6, 0xfff9, 1, 4, 12, 15, 18, 21,
];
#[cfg(test)]
const SECOND: &[u16] = &[
    1, 4, 1, 0, 1, 8, 2, 16, 5, 2, 11, 22, 0xfffb, 44, 1, 2, 15, 18,
];
#[cfg(test)]
const IDS: [i32; 7] = [15, 18, 27, 15, 0, 21, 0];
#[cfg(test)]
fn expected(lookup: &[u16]) -> [(u32, [f32; 4]); 3] {
    [15, 18, 15].map(|id| {
        (
            id,
            if lookup == FIRST {
                [-3., 5., 6., -7.]
            } else if id == 15 {
                [11., 0., 22., 0.]
            } else {
                [-5., 0., 44., 0.]
            },
        )
    })
}

#[cfg(test)]
pub(super) fn test_face(lookup: &[u16]) -> anyhow::Result<FontFace> {
    test_layout_face(lookup, b"GPOS")
}

#[cfg(test)]
pub(super) fn test_layout_face(lookup: &[u16], tag: &[u8; 4]) -> anyhow::Result<FontFace> {
    // Substitute a tiny authored table in a private memory buffer.
    let mut b = std::fs::read(std::env::var("UNITY_TEST_FONT")?)?;
    let start = b.len().next_multiple_of(4);
    b.resize(start, 0);
    b.extend(
        [1u16, 0, 10, 12, 14, 0, 0]
            .iter()
            .chain(lookup)
            .flat_map(|x| x.to_be_bytes()),
    );
    let n = u16::from_be_bytes([b[4], b[5]]) as usize;
    let len = b.len() - start;
    let rec = b[12..]
        .chunks_exact_mut(16)
        .take(n)
        .find(|r| &r[..4] == tag)
        .expect("test font with requested layout table");
    rec[8..12].copy_from_slice(&(start as u32).to_be_bytes());
    rec[12..].copy_from_slice(&(len as u32).to_be_bytes());
    FontFace::parse(Arc::new(b), 0, 28)
}

#[cfg(test)]
pub(super) fn verify(e: &Engine, vm: &mut Runtime, asm: usize) -> anyhow::Result<()> {
    if !e.since(6000, 0) && super::super::native_entry(
        vm, asm, OWNER, "PopulateSingleAdjustmentRecordMarshallingArray_from_GlyphIndexes", 3,
    ).is_none() {
        return Ok(());
    }
    let explicit = vm.find_method(asm, OWNER, EXPLICIT, 4).is_ok();
    let owner = e.managed_type(vm, OWNER)?;
    let int = vm.builtin("System.Int32");
    let uint = vm.builtin("System.UInt32");
    let face_name = "UnityEngine.TextCore.LowLevel.FontFaceHandle";
    let previous = state(e)?.face.clone();
    for lookup in [FIRST, SECOND] {
        let face = test_face(lookup)?;
        let mut args = Vec::new();
        let mut sig = Vec::new();
        let id = if explicit {
            let (_, opened) = with_face(e, None, || {
                state(e)?.face = Some(face);
                Ok(())
            })?;
            let id = opened.unwrap().id;
            sig.push(e.managed_type(vm, face_name)?);
            args.push(make_struct(
                e,
                vm,
                face_name,
                &[
                    ("fontInstanceID", Value::I64(id)),
                    ("faceIndex", Value::I32(0)),
                    ("pointSize", Value::I32(28)),
                ],
            )?);
            Some(id)
        } else {
            state(e)?.face = Some(face);
            None
        };
        let ids = Value::Object(vm.new_array(uint.clone(), IDS.map(Value::I32).to_vec())?);
        sig.extend([int.clone(), vm.runtime_type(&ids)?]);
        args.extend([Value::I32(0), ids]);
        let m = vm.find_method_by_signature(&owner, "GetSingleAdjustmentRecords", &sig)?;
        let out = vm.invoke(m.clone(), &args)?.unwrap();
        let rows = vm.array_values(&out)?;
        for (row, (glyph, values)) in rows.iter().zip(expected(lookup)) {
            assert_eq!(get_field(vm, row, "m_GlyphIndex")?.as_i32()?, glyph as i32);
            let v = get_field(vm, row, "m_GlyphValueRecord")?;
            for (name, want) in ["m_XPlacement", "m_YPlacement", "m_XAdvance", "m_YAdvance"]
                .iter()
                .zip(values)
            {
                assert_eq!(get_field(vm, &v, name)?.as_f32()?, want);
            }
        }
        assert_eq!(get_field(vm, &rows[3], "m_GlyphIndex")?.as_i32()?, 0);
        assert!(state(e)?.singles.is_empty());
        let i = usize::from(explicit);
        for index in [-1, 1] {
            args[i] = Value::I32(index);
            assert!(vm.invoke(m.clone(), &args)?.unwrap().is_null());
        }
        args[i] = Value::I32(0);
        if let Some(id) = id {
            state(e)?.open.remove(&id);
            assert!(vm.invoke(m, &args)?.unwrap().is_null());
        } else {
            args[1] =
                Value::Object(vm.new_array(uint.clone(), vec![Value::I32(65551), Value::I32(0)])?);
            assert!(vm.invoke(m, &args)?.unwrap().is_null());
        }
    }
    state(e)?.face = previous;
    eprintln!("TextCore SinglePos formats 1+2 OK, explicit handle {explicit}");
    Ok(())
}

#[cfg(all(test, feature = "il2cpp-guest"))]
#[test]
#[ignore = "requires Linux x64 UnityPlayer.so 6000.7.0f1"]
fn original_single_positioning() -> Result<(), Box<dyn std::error::Error>> {
    for lookups in [FIRST, SECOND] {
        let (mut m, base, p, root) = gpos_machine(lookups)?;
        m.w64(base + 0x3173b00, p + 0x2100)?;
        m.w32(p + 0x2808, 7)?;
        for (k, id) in IDS.into_iter().enumerate() {
            m.w32(p + 0x2900 + k as u64 * 4, id as u32)?;
        }
        m.set(7, root);
        m.set(6, p + 0x2800);
        m.set(2, 0);
        m.set(1, p + 0x3000);
        let ret = m.call(base + 0x1a81240, &[])?;
        let n = m.r32(p + 0x3000)?;
        assert_eq!((ret, n), (0, 3));
        m.w64(p + 0x3100, p + 0x3200)?;
        m.w32(p + 0x3108, n)?;
        m.set(7, p + 0x3100);
        m.call(base + 0x1a81570, &[])?;
        assert_eq!(m.r64(p + 0x2110)?, 0);
        for (k, (id, values)) in expected(lookups).into_iter().enumerate() {
            let q = p + 0x3200 + k as u64 * 20;
            assert_eq!(m.r32(q)?, id);
            for (offset, value) in [4, 8, 12, 16].into_iter().zip(values) {
                assert_eq!(f32::from_bits(m.r32(q + offset)?), value);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn verify_render(
    e: &Engine,
    vm: &mut Runtime,
    asm: usize,
    handle: &Value,
) -> anyhow::Result<()> {
    use super::super::material::{cpu_pixels, create_texture, pixels};
    use crysirror_dotnet::clr::value::ManagedByRef;
    let id = get_field(vm, handle, "fontInstanceID")?.as_i64()?;
    let f = state(e)?.open[&id].clone();
    assert_ne!(face(e)?.point_size(), f.point_size());
    let index = f.glyph_index('R' as u32).unwrap();
    let (w, h, mask) = f.render(index, 0, GlyphRaster::Smooth)?;
    assert!(mask.iter().any(|&a| a != 0));
    let mut g = glyph_from_face(&f, index.into()).unwrap();
    g.rect = [5, 7, w as i32, h as i32];
    let glyph = glyph_value(e, vm, g)?;
    let ty = e.managed_type(vm, "UnityEngine.Texture2D")?;
    let texture = Value::Object(vm.new_object(&ty)?);
    let target = create_texture(e, vm, &texture, 64, 64, 4)?;
    let m = vm.find_method(
        asm,
        OWNER,
        "RenderGlyphToTexture_FontFaceHandle_Internal",
        5,
    )?;
    let mut args = [
        handle.clone(),
        glyph,
        Value::I32(0),
        Value::I32(4137),
        texture,
    ];
    let hty = e.managed_type(vm, "UnityEngine.TextCore.LowLevel.FontFaceHandle")?;
    let blank = vm.default_value(&hty)?;
    args[0] = Value::ByRef(ManagedByRef::Boxed(vm.box_value(blank, &hty)?.as_object()?));
    assert_eq!(
        vm.invoke(m.clone(), &args)?.unwrap().as_i32()?,
        INVALID_HANDLE
    );
    assert!(cpu_pixels(e, target)?.rgba.iter().all(|&a| a == 0));
    args[0] = handle.clone();
    assert_eq!(vm.invoke(m.clone(), &args)?.unwrap().as_i32()?, SUCCESS);
    let p = cpu_pixels(e, target)?;
    let mut want = vec![0u8; 64 * 64 * 4];
    for (i, &alpha) in mask.iter().enumerate() {
        let at = ((64 - 7 - h as usize + i / w as usize) * 64 + 5 + i % w as usize) * 4;
        want[at..at + 4].copy_from_slice(&[255, 255, 255, alpha]);
    }
    assert!(p.rgba[..] == want);
    assert!(pixels(e, target)?.unwrap().rgba.iter().all(|&a| a == 0));
    args[4] = Value::Object(vm.new_object(&ty)?);
    create_texture(e, vm, &args[4], 1, 64, 4)?;
    assert_eq!(
        vm.invoke(m, &args)?.unwrap().as_i32()?,
        INVALID_SHARED_TEXTURE
    );
    eprintln!("TextCore handle raster OK");
    Ok(())
}
#[cfg(all(test, feature = "il2cpp-guest"))]
pub(super) fn gpos_machine(
    lookups: &[u16],
) -> Result<(crysirror_guest_x64::Machine, u64, u64, u64), Box<dyn std::error::Error>> {
    layout_machine(lookups, false)
}

#[cfg(all(test, feature = "il2cpp-guest"))]
pub(super) fn layout_machine(
    lookups: &[u16],
    substitution: bool,
) -> Result<(crysirror_guest_x64::Machine, u64, u64, u64), Box<dyn std::error::Error>> {
    let (mut m, base) = crate::native::bind::textcore_guest::player_image()?;
    // Pass an already resolved test font to the native lookup routines.
    // The guest arena owns its lifetime. No FreeType files are opened.
    m.write(
        base + 0x1a50ed0,
        &[0x48, 0x89, 0x37, 0x48, 0xc7, 0x47, 0x10, 0, 0, 0, 0, 0xc3],
    )?;
    m.write(base + 0xde3ff0, &[0xc3])?;
    m.start()?;

    let p = m.alloc(0x4000)?;
    m.w64(base + 0x3175680, p + 0x2000)?;
    m.write(
        p,
        &lookups
            .iter()
            .flat_map(|i| i.to_be_bytes())
            .collect::<Vec<u8>>(),
    )?;
    let root = p + 0x1000;
    m.w64(root + 0x60, p + 0x1300)?;
    m.write(p + 0x1300, &[255; 0x100])?;
    m.w64(root + 0x40, p + 0x1800)?;
    m.w64(root + 0x58, 0x60 * 2)?;
    m.set(7, p);
    m.set(6, root);
    m.call(base + if substitution { 0x1a5a880 } else { 0x1a624b0 }, &[])?;

    let table = m.r64(root + 0x60)?;
    let idx = (0..64)
        .map(|n| table + 48 * n)
        .find(|&r| m.r32(r).unwrap() != u32::MAX)
        .unwrap();
    let gpos = m.r64(idx + 16)?;
    m.w64(root + 0x40, gpos)?;
    m.w64(
        base + if substitution { 0x3173900 } else { 0x3173a00 },
        root,
    )?;
    m.w64(base + 0x3173490, root)?;
    m.w64(base + 0x31738c0, root)?;

    m.w64(p + 0x2100, p + 0x2200)?;
    m.w64(p + 0x2118, 128)?;
    m.w64(p + 0x2800, p + 0x2900)?;
    Ok((m, base, p, root))
}

#[test]
#[ignore = "2021.3 or 2022.3 Linux Mono modules and UNITY_TEST_FONT with GSUB and GPOS"]
fn original_textcore_array_layouts() -> anyhow::Result<()> {
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in ["SharedInternals", "Core", "TextCoreFontEngine"] {
        let path = dir.join(format!("UnityEngine.{name}Module.dll"));
        vm.load_assembly(&std::fs::read(path)?)?;
    }
    let e = crate::native::session::empty_engine_for_target(&version, [64, 64], Some(24));
    crate::native::bind::install(&mut vm, &e);
    let asm = e.managed_type(&vm, OWNER)?.assembly;
    for kind in ["SingleAdjustment", "ContextualSubstitution", "ChainingContextualSubstitution"] {
        let method = format!("Populate{kind}RecordMarshallingArray_from_GlyphIndexes");
        assert!(super::super::native_entry(&vm, asm, OWNER, &method, 3).is_some());
    }
    verify(&e, &mut vm, asm)?;
    context::verify(&e, &mut vm, asm)?;
    // An undersized destination must preserve all records for a retry.
    state(&e)?.face = Some(test_face(FIRST)?);
    let uint = vm.builtin("System.UInt32");
    let ids = Value::Object(vm.new_array(uint, IDS.map(Value::I32).to_vec())?);
    let int = vm.builtin("System.Int32");
    let count = vm.new_array(int, vec![Value::I32(-1)])?;
    let out = Value::ByRef(crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array: count, index: 0 });
    vm.invoke_static(asm, OWNER, CURRENT.trim_end_matches("_Injected"), &[ids, Value::I32(0), out])?;
    assert_eq!(vm.array_values(&Value::Object(count))?, [Value::I32(3)]);
    let ty = e.managed_type(&vm, "UnityEngine.TextCore.LowLevel.GlyphAdjustmentRecord")?;
    let zero = vm.default_value(&ty)?;
    let short = Value::Object(vm.new_array(ty.clone(), vec![zero.clone()])?);
    let copy = COPY.trim_end_matches("_Injected");
    assert!(vm.invoke_static(asm, OWNER, copy, &[short.clone()]).is_err());
    assert_eq!(vm.array_values(&short)?, [zero.clone()]);
    let full = Value::Object(vm.new_array(ty, vec![zero; 3])?);
    vm.invoke_static(asm, OWNER, copy, &[full.clone()])?;
    assert_eq!(get_field(&vm, &vm.array_values(&full)?[1], "m_GlyphIndex")?.as_i32()?, 18);
    assert!(state(&e)?.singles.is_empty());
    Ok(())
}
