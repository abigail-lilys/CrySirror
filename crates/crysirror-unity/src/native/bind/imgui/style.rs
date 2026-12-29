// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::bind::values::NativeValue;

#[derive(Clone, Copy)]
enum Child {
    Offset,
    State,
}

impl Child {
    fn table(self, bags: &mut Bags) -> &mut HashMap<(isize, i32), isize> {
        match self {
            Self::Offset => &mut bags.offsets,
            Self::State => &mut bags.states,
        }
    }

    fn get(self, e: &Engine, style: isize, index: i32) -> R<isize> {
        let mut bags = e.bags()?;
        let key = (style, index);
        if let Some(&p) = self.table(&mut bags).get(&key) {
            return Ok(p);
        }
        let p = match self {
            Self::Offset => e.native_new(NativeValue::Offset([0; 4]))?,
            Self::State => bags.allocate(),
        };
        self.table(&mut bags).insert(key, p);
        Ok(p)
    }

    fn assign(self, e: &Engine, vm: &mut Runtime, from: isize, to: isize) -> R<()> {
        match self {
            Self::Offset => {
                let NativeValue::Offset(offset) = e.native_get(from)? else {
                    return Err(host("expected GUIStyle RectOffset"));
                };
                e.native_set(to, NativeValue::Offset(offset))
            }
            Self::State => copy_properties(e, vm, from, to),
        }
    }
}

fn copy_properties(e: &Engine, vm: &mut Runtime, from: isize, to: isize) -> R<()> {
    if from == to {
        return Ok(());
    }
    let mut bags = e.bags()?;
    let mut copied = Vec::new();
    for ((owner, name), (value, _)) in &bags.values {
        if *owner == from {
            let root = match value {
                Value::Object(o) => Some(vm.root(*o)?),
                _ => None,
            };
            copied.push(((to, name.clone()), (value.clone(), root)));
        }
    }
    bags.values.retain(|(owner, _), _| *owner != to);
    bags.values.extend(copied);
    Ok(())
}

fn copy_style(e: &Engine, vm: &mut Runtime, source: isize) -> R<isize> {
    let target = new_ptr(e)?;
    copy_properties(e, vm, source, target)?;
    for child in [Child::Offset, Child::State] {
        let children: Vec<_> = {
            let mut bags = e.bags()?;
            child
                .table(&mut bags)
                .iter()
                .filter_map(|(&(owner, index), &handle)| {
                    (owner == source).then_some((index, handle))
                })
                .collect()
        };
        for (index, handle) in children {
            child.assign(e, vm, handle, child.get(e, target, index)?)?;
        }
    }
    Ok(target)
}

pub(crate) fn destroy(e: &Engine, style: isize) -> R<()> {
    let mut bags = e.bags()?;
    let mut removed = vec![style];
    bags.states.retain(|(owner, _), state| {
        if *owner == style {
            removed.push(*state);
        }
        *owner != style
    });
    bags.values.retain(|(owner, _), _| !removed.contains(owner));
    bags.offsets.retain(|(owner, _), offset| {
        if *owner == style {
            e.native_drop(*offset);
        }
        *owner != style
    });
    e.native_drop(style);
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const STYLE: &str = "UnityEngine.GUIStyle";
    const STATE: &str = "UnityEngine.GUIStyleState";
    // 4.5.5 RVA 35a3a0 marks the native style for pointer scanning.
    // Setters already root new references. Include values imported before
    // registration and each child style state until destroy() releases them.
    on(vm,e,STYLE,&["RegisterObjectForAssetGarbageCollection"],0,false,|e,vm,a|{
        let p=ptr(vm,&a[0])?;
        let mut bags=e.bags()?;
        let children:Vec<_>=bags.states.iter().filter_map(|(&(owner,_),&id)|(owner==p).then_some(id)).collect();
        for ((id,_),(value,root)) in &mut bags.values {
            if (*id==p||children.contains(id)) && root.is_none() && let Value::Object(o)=value {
                *root=Some(vm.root(*o)?);
            }
        }
        Ok(None)
    });
    on(
        vm,
        e,
        STATE,
        &[
            "GetBackgroundInternal",
            "GetBackgroundInternalFromDeserialization",
        ],
        0,
        false,
        |e, vm, a| {
            let state = ptr(vm, &a[0])?;
            let key = (state, "background".to_owned());
            Ok(Some(
                e.bags()?
                    .values
                    .get(&key)
                    .map_or(Value::Null, |(v, _)| v.clone()),
            ))
        },
    );
    on(
        vm,
        e,
        STATE,
        &["SetBackgroundInternal"],
        1,
        false,
        |e, vm, a| {
            let state = ptr(vm, &a[0])?;
            let root = match a[1] {
                Value::Object(o) => Some(vm.root(o)?),
                _ => None,
            };
            e.bags()?
                .values
                .insert((state, "background".to_owned()), (a[1].clone(), root));
            Ok(None)
        },
    );
    on(vm, e, STYLE, &["Internal_Copy"], 2, true, |e, vm, a| {
        let p = ptr(vm, &a[1])?;
        Ok(Some(Value::NativeInt(copy_style(e, vm, p)?)))
    });
    on(vm, e, STYLE, &["InitCopy"], 1, false, |e, vm, a| {
        let src = ptr(vm, &a[1])?;
        let p = copy_style(e, vm, src)?;
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
        Ok(None)
    });
    on(vm, e, STYLE, &["Internal_Destroy"], 1, true, |e, _, a| {
        destroy(e, a[0].as_native_int()?)?;
        Ok(None)
    });
    on(vm, e, STYLE, &["Cleanup"], 0, false, |e, vm, a| {
        destroy(e, ptr(vm, &a[0])?)?;
        Ok(None)
    });
    for (child, getter, getter_out, setter) in [
        (
            Child::Offset,
            "GetRectOffsetPtr",
            "INTERNAL_CALL_GetRectOffsetPtr",
            "AssignRectOffset",
        ),
        (
            Child::State,
            "GetStyleStatePtr",
            "INTERNAL_CALL_GetStyleStatePtr",
            "AssignStyleState",
        ),
    ] {
        on(vm, e, STYLE, &[getter], 1, false, move |e, vm, a| {
            Ok(Some(Value::NativeInt(child.get(
                e,
                ptr(vm, &a[0])?,
                a[1].as_i32()?,
            )?)))
        });
        on(vm, e, STYLE, &[getter_out], 3, true, move |e, vm, a| {
            let p = child.get(e, ptr(vm, &a[0])?, a[1].as_i32()?)?;
            put(vm, &a[2], Value::NativeInt(p))?;
            Ok(None)
        });
        on(vm, e, STYLE, &[setter], 2, false, move |e, vm, a| {
            let dest = child.get(e, ptr(vm, &a[0])?, a[1].as_i32()?)?;
            child.assign(e, vm, a[2].as_native_int()?, dest)?;
            Ok(None)
        });
    }
}

pub(super) fn state_ptr(e: &Engine, style: isize, index: i32) -> R<isize> {
    Child::State.get(e, style, index)
}

pub(super) fn offset_ptr(e: &Engine, style: isize, index: i32) -> R<isize> {
    Child::Offset.get(e, style, index)
}

/// Serialized GUIStyleState fields, in GetStyleStatePtr index order, and the
/// RectOffsets in GetRectOffsetPtr order (both verified in the managed
/// getters of the 2017.4, 2018.2 and 2019.4 IMGUI modules).
const STATES: [&str; 8] = ["m_Normal", "m_Hover", "m_Active", "m_Focused", "m_OnNormal", "m_OnHover", "m_OnActive", "m_OnFocused"];
const OFFSETS: [&str; 4] = ["m_Border", "m_Margin", "m_Padding", "m_Overflow"];

/// Object references of a serialized GUIStyle: "font" and each state's
/// background by state index.
pub(crate) fn style_references(f: &crate::managed::Fields) -> Vec<(String, crate::PPtr)> {
    let mut out = Vec::new();
    if let Some(p) = f.pptr("m_Font") {
        out.push(("font".to_owned(), p));
    }
    for (i, name) in STATES.iter().enumerate() {
        if let Some(p) = f.fields(name).and_then(|s| s.pptr("m_Background")) {
            out.push((i.to_string(), p));
        }
    }
    out
}

/// Write a deserialized GUIStyle into its style, state and offset bags.
pub(crate) fn restore_style(e: &Engine, vm: &mut Runtime, obj: crysirror_dotnet::clr::ObjectRef, f: &crate::managed::Fields, refs: Vec<(String, Value)>) -> R<()> {
    let style = ptr(vm, &Value::Object(obj))?;
    let put = |e: &Engine, vm: &mut Runtime, owner: isize, name: &str, v: Value| -> R<()> {
        let root = match &v {
            Value::Object(o) => Some(vm.root(*o)?),
            _ => None,
        };
        e.bags()?.values.insert((owner, name.to_owned()), (v, root));
        Ok(())
    };
    if let Some(name) = f.string("m_Name") {
        let v = e.string(vm, name)?.unwrap_or(Value::Null);
        put(e, vm, style, "name", v.clone())?;
        put(e, vm, style, "rawName", v)?;
    }
    for (field, prop) in [("m_FontSize", "fontSize"), ("m_FontStyle", "fontStyle"), ("m_Alignment", "alignment"), ("m_TextClipping", "clipping"), ("m_ImagePosition", "imagePosition"),
        ("m_WordWrap", "wordWrap"), ("m_RichText", "richText"), ("m_StretchWidth", "stretchWidth"), ("m_StretchHeight", "stretchHeight")] {
        if let Some(v) = f.int(field) {
            put(e, vm, style, prop, Value::I32(v as i32))?;
        }
    }
    for (field, prop) in [("m_FixedWidth", "fixedWidth"), ("m_FixedHeight", "fixedHeight")] {
        if let Some(v) = f.float(field) {
            put(e, vm, style, prop, Value::F32(v as f32))?;
        }
    }
    if let Some(c) = f.components("m_ContentOffset") {
        let v = e.layouts.new_vec2(vm, glam::Vec2::new(c.first().copied().unwrap_or(0.0), c.get(1).copied().unwrap_or(0.0)))?;
        put(e, vm, style, "contentOffset", v)?;
    }
    for (i, name) in STATES.iter().enumerate() {
        let state = Child::State.get(e, style, i as i32)?;
        if let Some(c) = f.fields(name).and_then(|s| s.components("m_TextColor")) {
            let v = e.layouts.new_color(vm, [0, 1, 2, 3].map(|k| c.get(k).copied().unwrap_or(0.0)))?;
            put(e, vm, state, "textColor", v)?;
        }
    }
    for (i, name) in OFFSETS.iter().enumerate() {
        let Some(o) = f.fields(name) else { continue };
        let side = |n: &str| o.int(n).unwrap_or(0) as i32;
        let p = Child::Offset.get(e, style, i as i32)?;
        e.native_set(p, NativeValue::Offset([side("m_Left"), side("m_Right"), side("m_Top"), side("m_Bottom")]))?;
    }
    for (key, v) in refs {
        if key == "font" {
            put(e, vm, style, "font", v)?;
        } else if let Ok(i) = key.parse::<i32>() {
            let state = Child::State.get(e, style, i)?;
            put(e, vm, state, "background", v)?;
        }
    }
    Ok(())
}
