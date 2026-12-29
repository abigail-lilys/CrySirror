// SPDX-License-Identifier: MPL-2.0
//! TextCore GPOS type 5. Each returned pair owns a managed array with one
//! placement per component of the base ligature, in design units.
use super::*;
use crysirror_dotnet::clr::runtime::MethodKey;
use crysirror_text::font_face::layout::LigatureAttachment;

const HANDLE: &str = "UnityEngine.TextCore.LowLevel.FontFaceHandle&";
const SPAN: &str = "UnityEngine.Bindings.ManagedSpanWrapper&";
const RECORD: &str = "UnityEngine.TextCore.LowLevel.MarkToLigatureAdjustmentRecord";
const ITEM: &str = "UnityEngine.TextCore.LowLevel.MarkAdjustmentRecord";
const QUERY: &str = "GetMarkToLigatureAdjustmentRecords";
const ALL: &str = "GetAllMarkToLigatureAdjustmentRecords";
const PAIR: &str = "GetMarkToLigatureAdjustmentRecord";
const FILL: &str = "PopulateMarkToLigatureAdjustmentRecordMarshallingArray";
const COPY: &str = "GetMarkToLigatureAdjustmentRecordsFromMarshallingArray";

fn record(e: &Engine, vm: &mut Runtime, r: &LigatureAttachment) -> R<Value> {
    let mut items = Vec::with_capacity(r.anchors.len());
    let [x, y] = r.mark_anchor.map(|v| Value::F32(v.into()));
    let mark = make_struct(
        e,
        vm,
        "UnityEngine.TextCore.LowLevel.MarkPositionAdjustment",
        &[("m_XPositionAdjustment", x), ("m_YPositionAdjustment", y)],
    )?;
    for a in &r.anchors {
        // An absent attachment has no usable position. Never interpret
        // offset zero as an anchor pointing into the component header.
        let [x, y] = a
            .ok_or_else(|| host("missing mark anchor for ligature component"))?
            .map(|v| Value::F32(v.into()));
        let anchor = make_struct(
            e,
            vm,
            "UnityEngine.TextCore.LowLevel.GlyphAnchorPoint",
            &[("m_XCoordinate", x), ("m_YCoordinate", y)],
        )?;
        items.push(make_struct(
            e,
            vm,
            ITEM,
            &[
                ("m_AnchorPoint", anchor),
                ("m_MarkPositionAdjustment", mark.clone()),
            ],
        )?);
    }
    let array = open_type::array(e, vm, ITEM, items)?;
    make_struct(
        e,
        vm,
        RECORD,
        &[
            ("m_LigatureGlyphID", Value::I32(i32::from(r.ligature))),
            ("m_CombiningMarkGlyphID", Value::I32(i32::from(r.mark))),
            ("m_CombiningMarkAdjustmentRecords", array),
        ],
    )
}

pub(super) fn current<'a>(
    e: &Engine,
    vm: &Runtime,
    args: &'a [Value],
    has_handle: bool,
) -> R<(Option<FontFace>, &'a [Value])> {
    if has_handle {
        let id = get_field(vm, &args[0], "fontInstanceID")?.as_i64()?;
        Ok((state(e)?.open.get(&id).cloned(), &args[1..]))
    } else {
        Ok((state(e)?.face.clone(), args))
    }
}

fn records(f: &FontFace, glyphs: Option<&[u16]>, mark: Option<u16>) -> R<Vec<LigatureAttachment>> {
    f.ligature_attachments(None, glyphs, mark)
        .ok_or_else(|| host("invalid GPOS ligature attachment table"))
}

pub(super) fn install(vm: &mut Runtime, engine: &Shared) {
    for has_handle in [false, true] {
        let params = |rest: &[&'static str]| {
            let mut p = Vec::new();
            if has_handle {
                p.push(HANDLE);
            }
            p.extend_from_slice(rest);
            p
        };
        let suffix = if has_handle {
            "_FontFaceHandle_Internal"
        } else {
            ""
        };
        for (name, extra) in [(ALL, &[][..]), (QUERY, &["System.UInt32"][..])] {
            let e = engine.clone();
            vm.bind(
                MethodKey::new(OWNER, &format!("{name}{suffix}"), &params(extra), true),
                move |vm, args| {
                    let (face, a) = current(&e, vm, args, has_handle)?;
                    let mut result = Vec::new();
                    if let Some(f) = face {
                        let ids = if let Some(g) = a.first() {
                            Some(u16::try_from(g.as_i32()?).into_iter().collect::<Vec<_>>())
                        } else {
                            None
                        };
                        for r in records(&f, ids.as_deref(), None)? {
                            result.push(record(&e, vm, &r)?);
                        }
                    }
                    Ok(Some(open_type::array(&e, vm, RECORD, result)?))
                },
            );
        }
        let e = engine.clone();
        let key = MethodKey::new(
            OWNER,
            &format!("{PAIR}{suffix}_Injected"),
            &params(&[
                "System.UInt32",
                "System.UInt32",
                "UnityEngine.TextCore.LowLevel.MarkToLigatureAdjustmentRecord&",
            ]),
            true,
        );
        vm.bind(key, move |vm, args| {
            let (f, a) = current(&e, vm, args, has_handle)?;
            let row = match (
                f,
                u16::try_from(a[0].as_i32()?),
                u16::try_from(a[1].as_i32()?),
            ) {
                (Some(f), Ok(id), Ok(mark)) => {
                    records(&f, Some(&[id]), Some(mark))?.into_iter().next()
                }
                _ => None,
            };
            let value = record(&e, vm, &row.unwrap_or_default())?;
            put(vm, &a[2], value)?;
            Ok(None)
        });
        for indexed in [false, true] {
            let mut signature = params(&[SPAN]);
            if indexed {
                signature.push("System.Int32");
            }
            signature.push("System.Int32&");
            let form = if indexed { "_for_LookupIndex" } else { "" };
            let suffix = if has_handle { "_FontFaceHandle" } else { "" };
            let key = MethodKey::new(
                OWNER,
                &format!("{FILL}{form}{suffix}_Injected"),
                &signature,
                true,
            );
            let e = engine.clone();
            vm.bind(key, move |vm, args| {
                let (face, a) = current(&e, vm, args, has_handle)?;
                let Some(face) = face else {
                    return Ok(Some(Value::I32(single::INVALID_HANDLE)));
                };
                let ids = single::glyph_span(&e, vm, &a[0])?;
                let found = if indexed {
                    let Some(rows) = u16::try_from(a[1].as_i32()?)
                        .ok()
                        .and_then(|i| face.ligature_attachments(Some(i), Some(&ids), None))
                    else {
                        return Ok(Some(Value::I32(single::LOOKUP_MISMATCH)));
                    };
                    rows
                } else {
                    records(&face, Some(&ids), None)?
                };
                let mut s = state(&e)?;
                let count = s
                    .ligatures
                    .len()
                    .checked_add(found.len())
                    .and_then(|n| i32::try_from(n).ok())
                    .ok_or_else(|| host("ligature record count overflow"))?;
                put(vm, a.last().unwrap(), Value::I32(count))?;
                s.ligatures.extend(found);
                Ok(Some(Value::I32(SUCCESS)))
            });
        }
    }
    let e = engine.clone();
    vm.bind(
        MethodKey::new(
            OWNER,
            COPY,
            &["UnityEngine.TextCore.LowLevel.MarkToLigatureAdjustmentRecord[]"],
            true,
        ),
        move |vm, args| {
            let mut s = state(&e)?;
            if array_len(vm, &args[0])? < s.ligatures.len() {
                return Err(host("short ligature adjustment array"));
            }
            let values = s
                .ligatures
                .iter()
                .map(|row| record(&e, vm, row))
                .collect::<R<Vec<_>>>()?;
            write_elements(vm, &args[0], &values)?;
            s.ligatures.clear();
            Ok(Some(Value::I32(SUCCESS)))
        },
    );
}

#[cfg(test)]
const LOOKUP: &[u16] = &[
    1, 4, 5, 0, 1, 8, 1, 12, 20, 1, 26, 48, 1, 2, 15, 17, 1, 1, 18, 2, 0, 10, 0, 16, 1, 65531, 11,
    1, 22, 33, 1, 4, 2, 6, 12, 1, 31, 45, 1, 57, 69,
];

#[cfg(test)]
fn check_record(vm: &Runtime, row: &Value, id: i32) -> R<()> {
    assert_eq!(get_field(vm, row, "m_LigatureGlyphID")?.as_i32()?, 18);
    assert_eq!(get_field(vm, row, "m_CombiningMarkGlyphID")?.as_i32()?, id);
    let parts = vm.array_values(&get_field(vm, row, "m_CombiningMarkAdjustmentRecords")?)?;
    assert_eq!(parts.len(), 2);
    for (p, [x, y]) in parts.iter().zip([[31., 45.], [57., 69.]]) {
        let a = get_field(vm, p, "m_AnchorPoint")?;
        assert_eq!(get_field(vm, &a, "m_XCoordinate")?.as_f32()?, x);
        assert_eq!(get_field(vm, &a, "m_YCoordinate")?.as_f32()?, y);
        let mark = get_field(vm, p, "m_MarkPositionAdjustment")?;
        let [x, y] = if id == 15 { [-5., 11.] } else { [22., 33.] };
        assert_eq!(get_field(vm, &mark, "m_XPositionAdjustment")?.as_f32()?, x);
        assert_eq!(get_field(vm, &mark, "m_YPositionAdjustment")?.as_f32()?, y);
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn verify(e: &Engine, vm: &mut Runtime, asm: usize) -> anyhow::Result<()> {
    let explicit = vm.find_method(asm, OWNER, ALL, 1).is_ok();
    if !explicit && vm.find_method(asm, OWNER, ALL, 0).is_err() {
        return Ok(());
    }
    let owner = e.managed_type(vm, OWNER)?;
    let f = single::test_face(LOOKUP)?;
    let saved = state(e)?.face.clone();
    let mut base = Vec::new();
    let mut sig = Vec::new();
    let mut close = None;
    if explicit {
        let (_, opened) = with_face(e, None, || {
            state(e)?.face = Some(f);
            Ok(())
        })?;
        let id = opened.unwrap().id;
        close = Some(id);
        let name = HANDLE.trim_end_matches('&');
        sig.push(e.managed_type(vm, name)?);
        base.push(make_struct(
            e,
            vm,
            name,
            &[
                ("fontInstanceID", Value::I64(id)),
                ("faceIndex", Value::I32(0)),
                ("pointSize", Value::I32(28)),
            ],
        )?);
    } else {
        state(e)?.face = Some(f);
    }
    let uint = vm.builtin("System.UInt32");
    let int = vm.builtin("System.Int32");
    let ids = Value::Object(vm.new_array(
        uint.clone(),
        vec![
            Value::I32(18),
            Value::I32(18),
            Value::I32(0),
            Value::I32(18),
        ],
    )?);
    let arr = vm.runtime_type(&ids)?;
    // The 6000.4 and 6000.5 array overloads read the shared scratch
    // buffer. The List overload is the original caller that fills it.
    let mut list_ty = vm.builtin("System.Collections.Generic.List`1");
    list_ty.generic_args = vec![uint.clone()].into();
    let list = vm.new_list(&list_ty, vec![Value::I32(18), Value::I32(18)])?;
    let _held = vm.root(list)?;
    if !explicit {
        let query = vm.find_method_by_signature(&owner, QUERY, std::slice::from_ref(&arr))?;
        assert!(
            vm.invoke(query, std::slice::from_ref(&ids))?
                .unwrap()
                .is_null()
        );
    }
    for (name, types, values, n) in [
        (ALL, vec![], vec![], 2),
        (QUERY, vec![uint.clone()], vec![Value::I32(18)], 2),
        (QUERY, vec![uint.clone()], vec![Value::I32(15)], 0),
        (QUERY, vec![list_ty.clone()], vec![Value::Object(list)], 4),
        (
            QUERY,
            vec![int.clone(), list_ty],
            vec![Value::I32(0), Value::Object(list)],
            4,
        ),
        (QUERY, vec![arr.clone()], vec![ids.clone()], 4),
        (QUERY, vec![int, arr], vec![Value::I32(0), ids], 4),
    ] {
        let m = vm.find_method_by_signature(&owner, name, &[sig.clone(), types].concat())?;
        let result = vm.invoke(m, &[base.clone(), values].concat())?.unwrap();
        let rows = vm.array_values(&result)?;
        if n == 4 {
            assert_eq!(get_field(vm, &rows[n], "m_LigatureGlyphID")?.as_i32()?, 0);
        } else {
            assert_eq!(rows.len(), n);
        }
        for i in 0..n {
            check_record(vm, &rows[i], if i % 2 == 0 { 15 } else { 17 })?;
        }
        assert!(state(e)?.ligatures.is_empty());
    }
    let m = vm.find_method_by_signature(&owner, PAIR, &[sig, vec![uint.clone(), uint]].concat())?;
    for (id, mark) in [(18, 17), (15, 18)] {
        let row = vm
            .invoke(
                m.clone(),
                &[base.clone(), vec![Value::I32(id), Value::I32(mark)]].concat(),
            )?
            .unwrap();
        if id == 18 {
            check_record(vm, &row, 17)?;
        } else {
            assert_eq!(get_field(vm, &row, "m_LigatureGlyphID")?.as_i32()?, 0);
            assert!(
                vm.array_values(&get_field(vm, &row, "m_CombiningMarkAdjustmentRecords")?)?
                    .is_empty()
            );
        }
    }
    let mut s = state(e)?;
    if let Some(id) = close {
        s.open.remove(&id);
    }
    s.face = saved;
    eprintln!("TextCore MarkToLigature OK, explicit handle {explicit}");
    Ok(())
}

#[cfg(all(test, feature = "il2cpp-guest"))]
#[test]
#[ignore = "requires Linux x64 UnityPlayer.so 6000.7.0f1"]
fn original_ligature_positioning() -> Result<(), Box<dyn std::error::Error>> {
    for indexed in [false, true] {
        let (mut m, base, p, root) = single::gpos_machine(LOOKUP)?;
        m.w64(base + 0x3173f00, p + 0x2100)?;
        m.w32(p + 0x2808, 4)?;
        for (k, id) in [18, 18, 0, 18].into_iter().enumerate() {
            m.w32(p + 0x2900 + k as u64 * 4, id)?;
        }
        m.set(7, root);
        m.set(6, p + 0x2800);
        let result = if indexed {
            m.set(2, 0);
            m.set(1, p + 0x3000);
            m.call(base + 0x1a868b0, &[])?
        } else {
            m.set(2, p + 0x3000);
            m.call(base + 0x1a863e0, &[])?
        };
        assert_eq!((result, m.r32(p + 0x3000)?), (0, 4));
        for k in 0..4 {
            let q = p + 0x2200 + k * 40;
            let t = m.r64(q + 8)?;
            let (id, x, y) = if k % 2 == 0 {
                (15, -5f32, 11f32)
            } else {
                (17, 22., 33.)
            };
            assert_eq!((m.r32(q)?, m.r32(q + 4)?, m.r64(q + 24)?), (18, id, 2));
            for (j, v) in [31., 45., x, y, 57., 69., x, y].into_iter().enumerate() {
                assert_eq!(f32::from_bits(m.r32(t + 4 * j as u64)?), v);
            }
        }
    }
    Ok(())
}
