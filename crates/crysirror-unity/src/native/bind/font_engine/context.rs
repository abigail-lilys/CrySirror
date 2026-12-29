// SPDX-License-Identifier: MPL-2.0
//! TextCore GSUB context queries. Unchained and chained records have
//! different element layouts and independent marshalling queues.
use super::*;
use crysirror_dotnet::clr::runtime::MethodKey;
use crysirror_text::font_face::layout::ContextRule;

const SEQUENCE: &str = "UnityEngine.TextCore.LowLevel.GlyphIDSequence";
const ACTION: &str = "UnityEngine.TextCore.LowLevel.SequenceLookupRecord";
const HANDLE: &str = "UnityEngine.TextCore.LowLevel.FontFaceHandle&";
const SPAN: &str = "UnityEngine.Bindings.ManagedSpanWrapper&";
const KINDS: [&str; 2] = ["ContextualSubstitution", "ChainingContextualSubstitution"];

fn sequences(e: &Engine, vm: &mut Runtime, items: &[Vec<u16>]) -> R<Value> {
    let mut result = Vec::with_capacity(items.len());
    for ids in items {
        let glyphs = open_type::ids(vm, ids)?;
        result.push(make_struct(e, vm, SEQUENCE, &[("m_GlyphIDs", glyphs)])?);
    }
    open_type::array(e, vm, SEQUENCE, result)
}

fn values(
    e: &Engine,
    vm: &mut Runtime,
    ty: &str,
    chained: bool,
    rules: &[ContextRule],
) -> R<Vec<Value>> {
    let mut output = Vec::with_capacity(rules.len());
    for r in rules {
        let mut items = Vec::with_capacity(r.actions.len());
        for &(index, lookup) in &r.actions {
            items.push(make_struct(
                e,
                vm,
                ACTION,
                &[
                    ("m_GlyphSequenceIndex", Value::I32(i32::from(index))),
                    ("m_LookupListIndex", Value::I32(i32::from(lookup))),
                ],
            )?);
        }
        let mut fields = vec![
            ("m_InputGlyphSequences", sequences(e, vm, &r.input)?),
            (
                "m_SequenceLookupRecords",
                open_type::array(e, vm, ACTION, items)?,
            ),
        ];
        if chained {
            fields.push(("m_BacktrackGlyphSequences", sequences(e, vm, &r.backtrack)?));
            fields.push(("m_LookaheadGlyphSequences", sequences(e, vm, &r.lookahead)?));
        }
        output.push(make_struct(e, vm, ty, &fields)?);
    }
    Ok(output)
}

pub(super) fn install(vm: &mut Runtime, engine: &Shared) {
    for (kind, name) in KINDS.into_iter().enumerate() {
        let chained = kind == 1;
        let ty = format!("UnityEngine.TextCore.LowLevel.{name}Record");
        for explicit in [false, true] {
            let suffix = if explicit {
                "_FontFaceHandle_Internal"
            } else {
                ""
            };
            let mut signature = Vec::new();
            if explicit {
                signature.push(HANDLE);
            }
            let key = MethodKey::new(
                OWNER,
                &format!("GetAll{name}Records{suffix}"),
                &signature,
                true,
            );
            let e = engine.clone();
            let t = ty.clone();
            vm.bind(key, move |vm, args| {
                let (font, _) = ligature::current(&e, vm, args, explicit)?;
                let rows = match font {
                    Some(f) => f
                        .contextual_rules(None, chained, None)
                        .ok_or_else(|| host("invalid GSUB context lookup"))?,
                    None => Vec::new(),
                };
                let out = values(&e, vm, &t, chained, &rows)?;
                Ok(Some(open_type::array(&e, vm, &t, out)?))
            });
            let mut populate = format!("Populate{name}RecordMarshallingArray_from_GlyphIndexes");
            let managed_array = !explicit && engine.managed_type(vm, OWNER).is_ok_and(|owner|
                super::super::native_entry(vm, owner.assembly, OWNER, &populate, 3).is_some());
            if !managed_array {
                if explicit {
                    populate.push_str("_FontFaceHandle");
                }
                populate.push_str("_Injected");
            }
            signature.extend([if managed_array { "System.UInt32[]" } else { SPAN }, "System.Int32", "System.Int32&"]);
            let key = MethodKey::new(
                OWNER,
                &populate,
                &signature,
                true,
            );
            let e = engine.clone();
            vm.bind(key, move |vm, args| {
                let (font, a) = ligature::current(&e, vm, args, explicit)?;
                let Some(f) = font else {
                    return Ok(Some(Value::I32(single::INVALID_HANDLE)));
                };
                let ids = if managed_array {
                    indexes(vm, &a[0])?
                } else {
                    single::glyph_span(&e, vm, &a[0])?
                }.into_iter().collect();
                let Some(rows) = u16::try_from(a[1].as_i32()?)
                    .ok()
                    .and_then(|i| f.contextual_rules(Some(i), chained, Some(&ids)))
                else {
                    return Ok(Some(Value::I32(single::LOOKUP_MISMATCH)));
                };
                let mut state = state(&e)?;
                let pending = &mut state.contexts[kind];
                let total = pending
                    .len()
                    .checked_add(rows.len())
                    .and_then(|n| i32::try_from(n).ok())
                    .ok_or_else(|| host("context record count overflow"))?;
                put(vm, &a[2], Value::I32(total))?;
                pending.extend(rows);
                Ok(Some(Value::I32(SUCCESS)))
            });
        }
        let e = engine.clone();
        let key = MethodKey::new(
            OWNER,
            &format!("Get{name}RecordsFromMarshallingArray"),
            &[&format!("{ty}[]")],
            true,
        );
        vm.bind(key, move |vm, a| {
            let mut state = state(&e)?;
            let rows = &mut state.contexts[kind];
            if array_len(vm, &a[0])? < rows.len() {
                return Err(host("short GSUB context array"));
            }
            let output = values(&e, vm, &ty, chained, rows)?;
            write_elements(vm, &a[0], &output)?;
            rows.clear();
            Ok(Some(Value::I32(SUCCESS)))
        });
    }
}

#[cfg(test)]
const TABLES: [&[u16]; 6] = [
    &[
        1, 4, 5, 0, 1, 8, 1, 8, 1, 14, 1, 1, 15, 1, 4, 2, 1, 18, 1, 7,
    ],
    &[
        1, 4, 5, 0, 1, 8, 2, 12, 18, 2, 0, 30, 1, 1, 15, 1, 15, 3, 1, 0, 1, 1, 4, 2, 1, 1, 1, 7,
    ],
    &[
        1, 4, 5, 0, 1, 8, 3, 2, 1, 14, 22, 1, 7, 1, 2, 15, 17, 1, 1, 18,
    ],
    &[
        1, 4, 6, 0, 1, 8, 1, 8, 1, 14, 1, 1, 15, 1, 4, 1, 9, 2, 18, 1, 21, 1, 1, 7,
    ],
    &[
        1, 4, 6, 0, 1, 8, 2, 16, 22, 22, 22, 2, 0, 54, 1, 1, 15, 1, 9, 13, 2, 0, 0, 0, 0, 0, 1, 0,
        1, 3, 0, 0, 4, 1, 4, 1, 2, 2, 3, 1, 4, 1, 1, 7,
    ],
    &[
        1, 4, 6, 0, 1, 8, 3, 1, 22, 2, 28, 34, 1, 40, 1, 1, 7, 1, 1, 9, 1, 1, 15, 1, 1, 18, 1, 1,
        21,
    ],
];

#[cfg(test)]
fn wanted(n: usize) -> ContextRule {
    let mut row = ContextRule {
        input: vec![vec![15], vec![18]],
        actions: vec![(1, 7)],
        ..Default::default()
    };
    if matches!(n, 1 | 2 | 4) {
        row.input[0].push(17);
    }
    if n == 1 {
        row.input[1] = vec![15, 17];
    }
    if n >= 3 {
        row.backtrack = vec![vec![9]];
        row.lookahead = vec![vec![21]];
    }
    row
}

#[cfg(test)]
fn verify_row(vm: &Runtime, r: &Value, want: &ContextRule) -> R<()> {
    for (key, seq) in [
        ("m_InputGlyphSequences", &want.input),
        ("m_BacktrackGlyphSequences", &want.backtrack),
        ("m_LookaheadGlyphSequences", &want.lookahead),
    ] {
        if seq.is_empty() {
            continue;
        }
        let fields = vm.array_values(&get_field(vm, r, key)?)?;
        assert_eq!(fields.len(), seq.len());
        for (a, b) in fields.iter().zip(seq) {
            let ids = vm.array_values(&get_field(vm, a, "m_GlyphIDs")?)?;
            assert_eq!(
                ids,
                b.iter()
                    .map(|&v| Value::I32(i32::from(v)))
                    .collect::<Vec<_>>()
            );
        }
    }
    let actions = vm.array_values(&get_field(vm, r, "m_SequenceLookupRecords")?)?;
    assert_eq!(actions.len(), 1);
    assert_eq!(
        get_field(vm, &actions[0], "m_GlyphSequenceIndex")?.as_i32()?,
        1
    );
    assert_eq!(
        get_field(vm, &actions[0], "m_LookupListIndex")?.as_i32()?,
        7
    );
    Ok(())
}

#[cfg(test)]
pub(super) fn verify(e: &Engine, vm: &mut Runtime, asm: usize) -> anyhow::Result<()> {
    if !e.since(6000, 0) && super::super::native_entry(
        vm, asm, OWNER, "PopulateContextualSubstitutionRecordMarshallingArray_from_GlyphIndexes", 3,
    ).is_none() {
        return Ok(());
    }
    let explicit = vm
        .find_method(asm, OWNER, "GetAllContextualSubstitutionRecords", 1)
        .is_ok();
    let owner = e.managed_type(vm, OWNER)?;
    let saved = state(e)?.face.clone();
    let uint = vm.builtin("System.UInt32");
    let int = vm.builtin("System.Int32");
    for (n, words) in TABLES.into_iter().enumerate() {
        let f = single::test_layout_face(words, b"GSUB")?;
        let mut sig = Vec::new();
        let mut args = Vec::new();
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
            args.push(make_struct(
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
        let kind = n / 3;
        let name = KINDS[kind];
        let all = vm.find_method_by_signature(&owner, &format!("GetAll{name}Records"), &sig)?;
        let rows = vm.invoke(all, &args)?.unwrap();
        let entries = vm.array_values(&rows)?;
        assert_eq!(entries.len(), 1);
        verify_row(vm, &entries[0], &wanted(n))?;
        sig.extend([int.clone(), vm.sz_array_type(&uint)?]);
        let m = vm.find_method_by_signature(&owner, &format!("Get{name}Records"), &sig)?;
        for id in [15, 18, 17] {
            let ids = vm.new_array(
                uint.clone(),
                vec![
                    Value::I32(id),
                    Value::I32(id),
                    Value::I32(0),
                    Value::I32(15),
                ],
            )?;
            let rows = vm
                .invoke(
                    m.clone(),
                    &[args.clone(), vec![Value::I32(0), Value::Object(ids)]].concat(),
                )?
                .unwrap();
            if !wanted(n).input[0].contains(&(id as u16)) {
                assert!(rows.is_null());
            } else {
                let entries = vm.array_values(&rows)?;
                verify_row(vm, &entries[0], &wanted(n))?;
                assert!(get_field(vm, &entries[1], "m_InputGlyphSequences")?.is_null());
            }
        }
        let mut s = state(e)?;
        assert!(s.contexts[kind].is_empty());
        if let Some(id) = close {
            s.open.remove(&id);
        }
    }
    state(e)?.face = saved;
    eprintln!("TextCore GSUB contextual and chaining formats 1-3 OK, explicit handle {explicit}");
    Ok(())
}

#[cfg(all(test, feature = "il2cpp-guest"))]
#[test]
#[ignore = "requires Linux x64 UnityPlayer.so 6000.7.0f1"]
fn original_contextual_substitution() -> Result<(), Box<dyn std::error::Error>> {
    for (n, words) in TABLES.into_iter().enumerate() {
        let (mut m, base, p, root) = single::layout_machine(words, true)?;
        let chain = n >= 3;
        let want = wanted(n);
        m.w64(base + if chain { 0x3174500 } else { 0x3174400 }, p + 0x2100)?;
        m.w32(p + 0x2808, 4)?;
        for (j, g) in [15, 15, 0, 18].into_iter().enumerate() {
            m.w32(p + 0x2900 + j as u64 * 4, g)?;
        }
        m.set(7, root);
        m.set(6, p + 0x2800);
        m.set(2, 0);
        m.set(1, p + 0x3000);
        let ret = m.call(base + if chain { 0x1a7eef0 } else { 0x1a7d4b0 }, &[])?;
        assert_eq!((ret, m.r32(p + 0x3000)?), (0, 1));
        let mut q = p + 0x2200;
        for seq in [&want.backtrack, &want.input, &want.lookahead] {
            if seq.is_empty() {
                continue;
            }
            assert_eq!(m.r64(q + 16)?, seq.len() as u64);
            let mut ptr = m.r64(q)?;
            for field in seq {
                assert_eq!(m.r64(ptr + 16)?, field.len() as u64);
                let start = m.r64(ptr)?;
                for (j, &g) in field.iter().enumerate() {
                    assert_eq!(m.r32(start + 4 * j as u64)?, u32::from(g));
                }
                ptr += 32;
            }
            q += 32;
        }
        let a = m.r64(q)?;
        assert_eq!((m.r64(q + 16)?, m.r32(a)?, m.r32(a + 4)?), (1, 1, 7));
    }
    Ok(())
}
