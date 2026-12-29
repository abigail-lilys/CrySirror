// SPDX-License-Identifier: MPL-2.0
use super::*;
use std::collections::HashSet;

// Linux TextCoreTextEngineModule, exact managed signatures. The render-only
// Create variant shipped on the 6000.4 branch, not the 6000.3 LTS branch.
const BUILDS: &[(&str, u128, usize)] = &[
    ("6000.0.85f2", 0xb78ef80b27675e43b8b4f12f64c6ee13, 8),
    ("6000.1.17f1", 0x6fe068315805a840be4df24577c89709, 8),
    ("6000.2.15f1", 0x592b892190d36848aa4fa03e87f9bc59, 8),
    ("6000.3.30f1", 0xc15cf658b4c59243af5bfedde404b52c, 13),
    ("6000.4.12f1", 0x9960b67b4737484b8d15f0560b29401f, 10),
    ("6000.5.11f1", 0xc76bb7e22498214395a83b13a2d71062, 13),
    ("6000.6.12f1", 0x3b69bbbbebf80446a2fb025579e0cbce, 13),
    ("6000.7.0f1", 0x0806d74703569344bd6d05fb57403a81, 15),
];

#[derive(Default)]
pub(super) struct Table {
    fallbacks: Vec<isize>,
    weights: [Vec<isize>; 2],
    style: Style,
}

// FontAsset::Update* Linux x64 6000.7, 0x1a35a40..0x1a35bbc.
// Registering a mutation also invalidates the TextLib mesh/atlas reuse key.
#[derive(Default, Clone, Copy, PartialEq, Debug)]
struct Style {
    render: i32,
    italic: u8,
    bold: f32,
    bold_spacing: i32,
    tab: Option<u8>,
    spacing: i32,
}

const FIELDS: &[(&str, usize)] = &[
    ("UpdateRenderMode", 10),
    ("UpdateItalicAngle", 13),
    ("UpdateBoldWeight", 13),
    ("UpdateBoldSpacing", 13),
    ("UpdateTabMultiple", 15),
    ("UpdateNormalSpacingOffset", 15),
];

impl Style {
    fn set(&mut self, name: &str, arg: &Value) -> R<()> {
        match name {
            "UpdateRenderMode" => self.render = arg.as_i32()?,
            "UpdateItalicAngle" => self.italic = arg.as_i32()? as u8,
            "UpdateBoldWeight" => self.bold = f32_arg(arg)?,
            "UpdateBoldSpacing" => self.bold_spacing = arg.as_i32()?,
            "UpdateTabMultiple" => self.tab = Some(arg.as_i32()? as u8),
            "UpdateNormalSpacingOffset" => self.spacing = arg.as_i32()?,
            _ => unreachable!(),
        }
        Ok(())
    }
}

// UpdateWeightFallbacks in the original DLL uses spans of IntPtr. Preserve
// null slots and ordering. Copy all data before the pin is released.
fn handles(e: &Engine, vm: &mut Runtime, arg: &Value) -> R<Vec<isize>> {
    let ty = e.managed_type(vm, managed_utf16::SPAN)?;
    let s = managed_utf16::typed_referenced_value(vm, arg, &ty)?;
    let count = usize::try_from(get_field(vm, &s, "length")?.as_i32()?)
        .map_err(|_| host("negative font fallback count"))?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let addr = get_field(vm, &s, "begin")?.as_native_int()? as usize;
    let size = count
        .checked_mul(std::mem::size_of::<isize>())
        .ok_or_else(|| host("font fallback length overflow"))?;
    vm.check_owned_guest_range(addr, size)?;
    Ok(vm
        .read_native(addr, size)?
        .chunks_exact(std::mem::size_of::<isize>())
        .map(|c| isize::from_le_bytes(c.try_into().unwrap()))
        .collect())
}

impl Table {
    pub(super) fn read(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Self> {
        let mut style = Style::default();
        for (i, &(name, arity)) in FIELDS.iter().enumerate() {
            if a.len() >= arity {
                style.set(name, &a[8 + i])?;
            }
        }
        Ok(Self {
            fallbacks: handles(e, vm, &a[5])?,
            weights: [handles(e, vm, &a[6])?, handles(e, vm, &a[7])?],
            style,
        })
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some((_, _, arity)) = BUILDS.iter().copied().find(|&(version, id, _)| {
        e.unity_version == version
            && vm.assemblies().any(|(_, m)| {
                m.name == "UnityEngine.TextCoreTextEngineModule"
                    && u128::from_be_bytes(m.module_version_id) == id
            })
    }) else {
        return;
    };
    for &(name, min) in FIELDS {
        if arity < min {
            continue;
        }
        register(
            vm,
            e,
            ASSET,
            name,
            2,
            true,
            Arc::new(move |e, _, a| {
                let mut st = faces(e)?;
                let f = st
                    .live
                    .get_mut(&a[0].as_native_int()?)
                    .ok_or_else(|| host("unknown FontAsset"))?;
                let prev = f.table.style;
                f.table.style.set(name, &a[1])?;
                if name != "UpdateRenderMode" || prev.render != f.table.style.render {
                    st.revision = st.revision.wrapping_add(1);
                }
                Ok(None)
            }),
        );
    }
    for (name, n) in [
        ("UpdateFallbacks_Injected", 2),
        ("UpdateWeightFallbacks_Injected", 3),
    ] {
        register(
            vm,
            e,
            ASSET,
            name,
            n,
            true,
            Arc::new(move |e, vm, a| {
                let first = handles(e, vm, &a[1])?;
                let second = if n == 3 {
                    Some(handles(e, vm, &a[2])?)
                } else {
                    None
                };
                let mut st = faces(e)?;
                let f = st
                    .live
                    .get_mut(&a[0].as_native_int()?)
                    .ok_or_else(|| host("unknown FontAsset"))?;
                if let Some(second) = second {
                    f.table.weights = [first, second]
                } else {
                    f.table.fallbacks = first
                }
                st.revision = st.revision.wrapping_add(1);
                Ok(None)
            }),
        );
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Selection {
    pub handle: isize,
    pub revision: u64,
    pub spacing: i32,
    pub tab: Option<u8>,
    pub alternate: bool,
}

fn covers(face: &FontFace, ch: u32) -> bool {
    face.glyph_index(ch).is_some_and(|g| g != 0)
}

// FontAssetUtilities.GetCharacterFromFontAsset_Internal checks a weight
// pair before the source, then walks fallbackFontAssetTable in list order.
// A visited set keeps cycles local to this lookup, not to later characters.
fn lookup(
    e: &Engine,
    st: &mut Faces,
    id: isize,
    ch: u32,
    slot: Option<(usize, usize)>,
) -> R<Option<(isize, bool)>> {
    let mut pending = vec![id];
    let mut seen = HashSet::new();
    while let Some(key) = pending.pop() {
        if key == 0 || !seen.insert(key) {
            continue;
        }
        let Some(f) = st.live.get(&key) else { continue };
        let alt = slot
            .and_then(|(i, j)| f.table.weights[i].get(j))
            .copied()
            .unwrap_or(0);
        if alt != 0
            && alt != key
            && let Some(target) = st.live.get_mut(&alt)
            && let Some(face) = target.prepare(e)?
            && covers(&face, ch)
        {
            return Ok(Some((alt, true)));
        }
        let f = st.live.get_mut(&key).unwrap();
        if let Some(face) = f.prepare(e)?
            && covers(&face, ch)
        {
            return Ok(Some((key, false)));
        }
        pending.extend(f.table.fallbacks.iter().rev().copied());
    }
    Ok(None)
}

pub(crate) fn select(
    e: &Engine,
    id: isize,
    text: &[u16],
    style: i32,
    weight: i32,
) -> R<(Selection, FontFace)> {
    let mut st = faces(e)?;
    let base = st
        .live
        .get(&id)
        .ok_or_else(|| host("unknown FontAsset for shaping"))?;
    let italic = usize::from(style & 2 != 0);
    // TextUtilities.GetTextFontWeightIndex: unmapped values select Regular.
    let index = match weight {
        100 | 200 | 300 | 400 | 500 | 600 | 700 | 800 | 900 => (weight / 100) as usize,
        _ => 4,
    };
    let slot = (italic != 0 || index != 4).then_some((italic, index));
    let mut selected = None;
    if !base.table.fallbacks.is_empty() || slot.is_some() {
        let mut seen = HashSet::new();
        for ch in char::decode_utf16(text.iter().copied())
            .map(|x| x.unwrap_or(char::REPLACEMENT_CHARACTER))
        {
            if ch.is_control() || !seen.insert(ch) {
                continue;
            }
            let Some(hit) = lookup(e, &mut st, id, ch as u32, slot)? else {
                continue;
            };
            if selected.is_some_and(|old| old != hit) {
                return Err(host(
                    "TextCore mixed-font runs require separate atlas meshes",
                ));
            }
            selected = Some(hit);
        }
    }
    let (handle, alternate) = selected.unwrap_or((id, false));
    let revision = st.revision;
    let f = st
        .live
        .get_mut(&handle)
        .ok_or_else(|| host("expired fallback FontAsset"))?;
    let face = f
        .prepare(e)?
        .ok_or_else(|| host("FontAsset has no readable shaping face"))?;
    Ok((
        Selection {
            handle,
            revision,
            spacing: f.table.style.spacing,
            tab: f.table.style.tab,
            alternate,
        },
        face,
    ))
}

#[cfg(test)]
pub(super) fn verify(
    e: &Engine,
    vm: &mut Runtime,
    asm: usize,
    args: &[Value],
    face: &Value,
) -> anyhow::Result<()> {
    let invoke = |vm: &mut Runtime, name: &str, params: &[Value]| -> R<Option<Value>> {
        let m = vm.find_method(asm, ASSET, name, params.len())?;
        vm.invoke(m, params)
    };
    let array = |vm: &mut Runtime, items: Vec<Value>| -> R<Value> {
        let ty = vm.builtin("System.IntPtr");
        Ok(Value::Object(vm.new_array(ty, items)?))
    };
    let zero = Value::NativeInt(0);
    let key = face.as_native_int()?;
    let mut create = args.to_vec();
    create[3] = Value::Object(vm.string("")?);
    create[5] = array(vm, vec![zero.clone(), face.clone()])?;
    let proxy = invoke(vm, "Create", &create)?.unwrap();
    let slot = proxy.as_native_int()?;
    let pick = |style, weight| select(e, slot, &[65, 66], style, weight);
    // Empty primary resolves real glyphs through the original Create array.
    let (selection, actual) = pick(0, 400)?;
    assert_eq!(selection.handle, key);
    assert!(!selection.alternate);
    assert!(
        actual
            .shape_utf16(&[65, 66], 28., false, &[])?
            .iter()
            .all(|g| g.id != 0)
    );
    let cycle = array(vm, vec![proxy.clone()])?;
    invoke(vm, "UpdateFallbacks", &[proxy.clone(), cycle])?;
    assert!(pick(0, 400).is_err());
    let fallback = array(vm, vec![proxy.clone(), zero.clone(), face.clone()])?;
    invoke(vm, "UpdateFallbacks", &[proxy.clone(), fallback])?;
    assert_eq!(pick(0, 400)?.0.handle, key);
    // Distinct regular and italic slots, including a deliberately empty
    // regular table entry. A missing weight must fall back to the source.
    let mut regular = vec![zero.clone(); 10];
    regular[7] = face.clone();
    let mut italic = vec![zero.clone(); 10];
    italic[4] = face.clone();
    let weights = array(vm, regular)?;
    let slants = array(vm, italic)?;
    let empty = array(vm, vec![])?;
    invoke(vm, "UpdateFallbacks", &[proxy.clone(), empty.clone()])?;
    invoke(
        vm,
        "UpdateWeightFallbacks",
        &[proxy.clone(), weights, slants],
    )?;
    assert!(pick(0, 400).is_err());
    assert!(pick(2, 700).is_err());
    assert!(pick(2, 400)?.0.alternate);
    assert!(pick(0, 700)?.0.alternate);
    invoke(
        vm,
        "UpdateWeightFallbacks",
        &[proxy.clone(), empty.clone(), empty],
    )?;
    assert!(pick(2, 400).is_err());
    assert!(pick(0, 700).is_err());
    let mut destroy = vec![proxy.clone()];
    if args.len() > 8 {
        destroy.push(zero)
    }
    invoke(vm, "Destroy", &destroy)?;
    assert!(pick(0, 400).is_err());

    // Invoke the shipped scalar MethodDefs and check the selected style,
    // not the managed property that sent the update.
    let mut expected = Style::default();
    if args.len() >= 10 {
        expected.render = 0x1015;
    }
    if args.len() >= 13 {
        expected.italic = 35;
        expected.bold = 0.5;
        expected.bold_spacing = 1;
    }
    if args.len() >= 15 {
        expected.tab = Some(4);
    }
    assert_eq!(faces(e)?.live[&key].table.style, expected);
    for ((name, min), arg) in FIELDS.iter().copied().zip([
        Value::I32(0x1016),
        Value::I32(24),
        Value::F32(0.75),
        Value::I32(-5),
        Value::I32(3),
        Value::I32(125),
    ]) {
        if args.len() < min {
            continue;
        }
        let before = faces(e)?.revision;
        invoke(vm, name, &[face.clone(), arg.clone()])?;
        assert_ne!(before, faces(e)?.revision);
        if name == "UpdateRenderMode" {
            let now = faces(e)?.revision;
            invoke(vm, name, &[face.clone(), arg])?;
            assert_eq!(now, faces(e)?.revision);
            expected.render = 0x1016;
        } else {
            match name {
                "UpdateItalicAngle" => expected.italic = 24,
                "UpdateBoldWeight" => expected.bold = 0.75,
                "UpdateBoldSpacing" => expected.bold_spacing = -5,
                "UpdateTabMultiple" => expected.tab = Some(3),
                "UpdateNormalSpacingOffset" => expected.spacing = 125,
                _ => unreachable!(),
            }
        }
        assert_eq!(faces(e)?.live[&key].table.style, expected);
    }
    let (result, _) = select(e, key, &[65], 0, 400)?;
    assert_eq!(result.spacing, expected.spacing);
    assert_eq!(result.tab, expected.tab);
    Ok(())
}
