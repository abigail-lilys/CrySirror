// SPDX-License-Identifier: MPL-2.0
//! 6000.0–5: the managed parser sends resolved UTF-16 spans. A link id is
//! local to the caller. Preserve it across wrapped lines and repeated links.
use super::*;
use crysirror_dotnet::clr::value::ObjectData;

#[derive(Debug, PartialEq, Eq)]
pub(in super::super) struct Link {
    pub(in super::super) range: std::ops::Range<i32>,
    pub(in super::super) id: i32,
    pub(in super::super) tint: Option<[u8; 4]>,
}

pub(in super::super) fn read_links(
    vm: &mut Runtime,
    settings: &Value,
    text: &[u16],
) -> R<Vec<Link>> {
    let array = get_field(vm, settings, "textSpans")?;
    if array == Value::Null {
        return Ok(Vec::new());
    }
    let handle = array.as_object()?;
    let ty = match vm.heap.get(handle)? {
        ObjectData::Array { elements, .. } => match elements.first() {
            None => return Ok(Vec::new()),
            Some(Value::Struct(s)) => s.ty.clone(),
            _ => return Err(host("invalid TextCore text span")),
        },
        _ => return Err(host("expected TextCore span array")),
    };
    let zero = vm.default_value(&ty)?;
    let ObjectData::Array { elements, .. } = vm.heap.get(handle)? else {
        unreachable!()
    };
    let mut links = Vec::new();
    let mut prev = 0;
    for span in elements.iter() {
        let span = &span;
        let Value::Struct(s) = span else {
            return Err(host("invalid TextCore text span"));
        };
        let start = get_field(vm, span, "startIndex")?.as_i32()?;
        let len = get_field(vm, span, "length")?.as_i32()?;
        let id = get_field(vm, span, "linkID")?.as_i32()?;
        let end = start
            .checked_add(len)
            .ok_or_else(|| host("TextCore span overflow"))?;
        if start < prev || len < 0 || end as usize > text.len() {
            return Err(host("invalid TextCore span range"));
        }
        prev = end;
        if get_field(vm, span, "fontStyle")?.as_i32()? & 0x200 != 0 {
            return Err(host("TextCore highlight styling is not supported"));
        }
        // Keep rejecting independent style overrides. Unit selectors on
        // zero spacing, margins etc. do not affect layout.
        let mut tint = None;
        for (f, value) in s.fields.iter() {
            let key = &vm.assembly(f.assembly)?.field(f.token)?.name;
            let expected = match key.as_str() {
                "startIndex" | "length" | "linkID" => continue,
                "fontAsset" | "fontSize" | "color" | "fontWeight" | "fontStyle" => {
                    get_field(vm, settings, key)?
                }
                "alignment" => get_field(vm, settings, "horizontalAlignment")?,
                "spriteColor" => get_field(vm, settings, "color")?,
                // CreateTextSpan sets a palette colour even with Highlight off.
                "highlightColor" => continue,
                k if k.ends_with("UnitType") => continue,
                _ => get_field(vm, &zero, key)?,
            };
            if id >= 0 && key == "color" && value != &expected {
                let channel = |name| -> R<u8> { Ok(get_field(vm, value, name)?.as_i32()? as u8) };
                tint = Some([channel("r")?, channel("g")?, channel("b")?, channel("a")?]);
                continue;
            }
            if value != &expected {
                return Err(host(format!("unsupported TextCore span override: {key}")));
            }
        }
        if id >= 0 && len > 0 {
            links.push(Link {
                range: start..end,
                id,
                tint,
            });
        }
    }
    Ok(links)
}

impl Display {
    // 1a27ae0 takes the first containing advance, including both edges.
    // 1a3bfc0 then looks up that cluster in the span table. A caret hit
    // (nearest stop, clamped outside the text) would give different answers.
    pub(super) fn link_at(&self, point: glam::Vec2) -> i32 {
        let Some(data) = &self.generated else {
            return -1;
        };
        for row in &data.lines {
            let top = row.baseline - row.ascent;
            if !(top..=top + row.height).contains(&point.y) {
                continue;
            }
            if let Some(g) = row
                .stops
                .iter()
                .find(|g| (g.left..=g.right).contains(&point.x))
            {
                return self.link_at_index(g.cluster.start).map_or(-1, |s| s.id);
            }
        }
        -1
    }
}
pub(in super::super) fn install_links(
    vm: &mut Runtime,
    asm: usize,
    e: &Shared,
    state: &Arc<Mutex<Infos>>,
    arrays: Option<&crate::native::bind::mesh::ArrayCapsule>,
    allocator: &Allocator,
) {
    install_queries(vm, asm, e, state, arrays, allocator);
    let name = "FindIntersectingLink_Injected";
    let args = ["UnityEngine.Vector2&", "System.IntPtr"];
    if signature_with_return(vm, asm, LIB, name, &args, &TypeSig::I4).is_none() {
        return;
    }
    let e = e.clone();
    let s = state.clone();
    vm.bind(MethodKey::new(LIB, name, &args, true), move |vm, a| {
        let point = e.layouts.vec2(vm, &a[0])?;
        let id = a[1].as_native_int()?;
        if id == 0 {
            return Ok(Some(Value::I32(-1)));
        }
        let infos = lock(&s, "TextCore")?;
        let ed = infos
            .entries
            .get(&id)
            .ok_or_else(|| host("invalid TextGenerationInfo"))?;
        Ok(Some(Value::I32(ed.display.link_at(point))))
    });
}

impl Display {
    pub(super) fn link_at_index(&self, i: i32) -> Option<&Link> {
        let k = self.links.partition_point(|s| s.range.end <= i);
        self.links.get(k).filter(|s| s.range.contains(&i))
    }

    // 1a3c3d0 groups by membership, not id. Adjacent anchors share a
    // rectangle, but a soft wrap always starts a new one.
    pub(super) fn hyperlink_rects(&self) -> Vec<i32> {
        let mut words = Vec::new();
        if self.links.is_empty() {
            return words;
        }
        let Some(data) = &self.generated else {
            return words;
        };
        for row in &data.lines {
            let mut run: Option<(f32, f32)> = None;
            let mut emit = |(l, r): (f32, f32)| {
                words.extend(
                    [l, row.baseline - row.ascent, r - l, row.height].map(|x| x.to_bits() as i32),
                )
            };
            for stop in &row.stops {
                if self.link_at_index(stop.cluster.start).is_some() {
                    run.get_or_insert((stop.left, stop.right)).1 = stop.right;
                } else if let Some(pair) = run.take() {
                    emit(pair);
                }
            }
            if let Some(pair) = run {
                emit(pair);
            }
        }
        words
    }
}

fn install_queries(
    vm: &mut Runtime,
    asm: usize,
    e: &Shared,
    state: &Arc<Mutex<Infos>>,
    arrays: Option<&crate::native::bind::mesh::ArrayCapsule>,
    allocator: &Allocator,
) {
    let name = "GetHyperlinkRects_Injected";
    let args = [
        "System.IntPtr",
        "UnityEngine.Bindings.BlittableArrayWrapper&",
    ];
    if let Some(arrays) = arrays.cloned()
        && signature(vm, asm, LIB, name, &args).is_some()
    {
        let s = state.clone();
        vm.bind(MethodKey::new(LIB, name, &args, true), move |vm, a| {
            let id = a[0].as_native_int()?;
            let words = if id == 0 {
                Vec::new()
            } else {
                lock(&s, "TextCore")?
                    .entries
                    .get(&id)
                    .ok_or_else(|| host("invalid TextGenerationInfo"))?
                    .display
                    .hyperlink_rects()
            };
            arrays.write_words(vm, &a[1], 4, &words)?;
            Ok(None)
        });
    }
    let name = "GetIntersectingLinkText_Injected";
    let args = [
        "UnityEngine.Vector2&",
        "System.IntPtr",
        "System.Int32&",
        "UnityEngine.Bindings.ManagedSpanWrapper&",
    ];
    if signature(vm, asm, LIB, name, &args).is_none() {
        return;
    }
    let Ok(method) = vm.find_method(asm, LIB, name, 4) else {
        return;
    };
    let Ok(def) = vm.assembly(asm).and_then(|a| a.method(method.token)) else {
        return;
    };
    let arg = def.signature.params[3].clone();
    let Some((_, ty)) = managed_utf16::parameter(vm, asm, &arg) else {
        return;
    };
    let s = state.clone();
    let e = e.clone();
    let allocator = allocator.clone();
    vm.bind(MethodKey::new(LIB, name, &args, true), move |vm, a| {
        let point = e.layouts.vec2(vm, &a[0])?;
        let id = a[1].as_native_int()?;
        managed_utf16::typed_referenced_value(vm, &a[3], &ty)?;
        let infos = lock(&s, "TextCore")?;
        let (hit, units) = if id == 0 {
            (-1, &[][..])
        } else {
            let d = &infos
                .entries
                .get(&id)
                .ok_or_else(|| host("invalid TextGenerationInfo"))?
                .display;
            let hit = d.link_at(point);
            let units = d
                .records
                .get(hit as usize)
                .and_then(|r| r.range.clone())
                .map_or(&[][..], |r| &d.text[r]);
            (hit, units)
        };
        crate::native::math::put(vm, &a[2], Value::I32(hit))?;
        allocator.write_units(vm, &a[3], true, units.iter().copied())?;
        Ok(None)
    });
}
