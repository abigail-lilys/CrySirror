// SPDX-License-Identifier: MPL-2.0
//! TextCore's edit buffer is separate from the last shaped paragraph. In
//! Linux 6000.7 SetText (0x1a36430) writes +0x138, while the glyph-based
//! navigation routines read +0x98. Never substitute the former for the latter.
use super::{binding_spans::Allocator, extras::get_field, managed_utf16, matches_static_icall};
use crate::native::{R, host, lock};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

mod shape;
#[cfg(test)]
pub(super) use shape::verify_shape;

const MODULE: &str = "UnityEngine.TextCoreTextEngineModule";
const INFO: &str = "UnityEngine.TextCore.Text.TextGenerationInfo";
const SELECT: &str = "UnityEngine.TextCore.Text.TextSelectionService";
const EDIT: &str = "UnityEngine.TextCore.Text.TextEditingService";

#[derive(Default)]
struct Infos {
    next: isize,
    entries: HashMap<isize, Editor>,
    library: Option<isize>,
    breaks: Option<Arc<crysirror_text::font_face::icu::BreakData>>,
}

#[derive(Default)]
struct Editor {
    permanent: bool,
    text: Vec<u16>,
    display: shape::Display,
    cursor: i32,
    anchor: i32,
    preview: Option<(i32, i32)>,
    alternate: Option<i32>,
    reveal: bool,
    horizontal: bool,
    snap: i32,
    word_selection: bool,
    drag: Option<(i32, i32)>,
}

impl Infos {
    fn create(&mut self, permanent: bool) -> R<isize> {
        // Tokens, not host pointers. Never let a retired token name a new edit.
        self.next = self
            .next
            .checked_add(1)
            .ok_or_else(|| host("TextCore handle overflow"))?;
        self.entries.insert(
            self.next,
            Editor {
                permanent,
                ..Editor::default()
            },
        );
        Ok(self.next)
    }

    fn destroy(&mut self, vm: &mut Runtime, id: isize) -> R<()> {
        // Create(false) belongs to the temp list, retired only by the bulk call.
        if let Some(e) = self.entries.get_mut(&id).filter(|e| e.permanent) {
            e.display.release(vm)?;
            self.entries.remove(&id);
        }
        Ok(())
    }
}

impl Editor {
    fn limit(&self) -> i32 {
        (self.text.len() as i32).wrapping_add(self.preview.map_or(0, |(_, delta)| delta))
    }
    fn range(&self) -> std::ops::Range<usize> {
        let len = self.text.len() as i32;
        self.cursor.min(self.anchor).clamp(0, len) as usize
            ..self.cursor.max(self.anchor).clamp(0, len) as usize
    }
    fn restore(&mut self) {
        if let Some((saved, _)) = self.preview.take() {
            self.cursor = saved;
            self.anchor = saved;
        }
    }
    fn preview(&mut self, delta: i32) {
        if self.preview.is_none() {
            // -1 is the player's inactive sentinel.
            if self.cursor != -1 {
                self.preview = Some((self.cursor, delta));
            }
            self.cursor = self.cursor.wrapping_add(delta);
            self.anchor = self.cursor;
        }
    }
    fn clear_position(&mut self) {
        self.horizontal = false;
        self.alternate = None;
    }
    fn endpoints(&self) -> (i32, i32) {
        (self.cursor, self.anchor)
    }
    fn changes(&self, before: (i32, i32)) -> i32 {
        i32::from(before.0 != self.cursor) | (i32::from(before.1 != self.anchor) << 1)
    }

    // ReplaceSelection (0x1a37260) restores a composition preview first.
    // DeleteSelection (0x1a1fb90) edits the current range without that step.
    fn replace(&mut self, input: Option<Vec<u16>>) -> R<i32> {
        let before = self.endpoints();
        if input.is_some() {
            self.restore();
        }
        let range = self.range();
        let units = input.unwrap_or_default();
        if range.is_empty() && units.is_empty() {
            return Ok(self.changes(before));
        }
        let new_len = self.text.len() - range.len() + units.len();
        if new_len > i32::MAX as usize {
            return Err(host("TextCore edit too long"));
        }
        let pos = (range.start + units.len()) as i32;
        self.text.splice(range, units);
        self.cursor = pos;
        self.anchor = pos;
        self.clear_position();
        Ok(self.changes(before) | 8)
    }

    // 0x1a376f0 inserts before erasing. Retain the insertion index even
    // when the erase shifts the inserted text, as in the native routine.
    fn move_to_alternate(&mut self) -> R<i32> {
        let before = self.endpoints();
        self.restore();
        let Some(to) = self.alternate else {
            return Ok(self.changes(before));
        };
        let range = self.range();
        if range.is_empty() {
            return Ok(self.changes(before));
        }
        let dest = usize::try_from(to)
            .ok()
            .filter(|&p| p <= self.text.len())
            .ok_or_else(|| host("TextCore alternate cursor outside text"))?;
        let shift = if to < self.cursor.clamp(0, self.text.len() as i32) {
            range.len()
        } else {
            0
        };
        let copy = self.text[range.clone()].to_vec();
        self.text.splice(dest..dest, copy);
        self.text.drain(range.start + shift..range.end + shift);
        self.cursor = to;
        self.anchor = to;
        self.clear_position();
        Ok(self.changes(before) | 8)
    }
}

fn read_units(vm: &mut Runtime, arg: &Value, ty: &TypeHandle) -> R<Vec<u16>> {
    let span = managed_utf16::typed_referenced_value(vm, arg, ty)?;
    let n = usize::try_from(get_field(vm, &span, "length")?.as_i32()?)
        .map_err(|_| host("negative TextCore span length"))?;
    if n == 0 {
        return Ok(Vec::new());
    }
    let p = get_field(vm, &span, "begin")?.as_native_int()? as usize;
    let bytes = n
        .checked_mul(2)
        .ok_or_else(|| host("TextCore span overflow"))?;
    vm.check_owned_guest_range(p, bytes)?;
    Ok(vm
        .read_native(p, bytes)?
        .chunks_exact(2)
        .map(|w| u16::from_le_bytes([w[0], w[1]]))
        .collect())
}

fn register(
    vm: &mut Runtime,
    asm: usize,
    owner: &str,
    name: &str,
    args: &[TypeSig],
    ret: TypeSig,
    f: impl Fn(&mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
) {
    let Ok(id) = vm.find_method(asm, owner, name, args.len()) else {
        return;
    };
    let Ok(def) = vm.assembly(asm).and_then(|a| a.method(id.token)) else {
        return;
    };
    if !matches_static_icall(def, args, &ret) {
        return;
    }
    let keys: Vec<_> = args
        .iter()
        .map(|a| match a {
            TypeSig::Bool => "System.Boolean",
            TypeSig::I => "System.IntPtr",
            TypeSig::I4 => "System.Int32",
            TypeSig::R4 => "System.Single",
            TypeSig::ByRef(ty) if **ty == TypeSig::I4 => "System.Int32&",
            TypeSig::ByRef(_) => "UnityEngine.Bindings.ManagedSpanWrapper&",
            _ => unreachable!(),
        })
        .collect();
    vm.bind(MethodKey::new(owner, name, &keys, true), f);
}

pub(super) fn install(
    vm: &mut Runtime,
    engine: &crate::native::Shared,
    allocator: &Allocator,
    arrays: Option<&super::mesh::ArrayCapsule>,
) {
    use TypeSig::{Bool, I, I4, Void};
    let Some((asm, _)) = vm.assemblies().find(|(_, m)| m.name == MODULE) else {
        return;
    };
    let state = Arc::new(Mutex::new(Infos::default()));
    let shaping = shape::install(vm, asm, engine, &state, arrays, allocator);
    for params in [&[][..], &[Bool][..]] {
        let s = state.clone();
        register(vm, asm, INFO, "Create", params, I, move |_, a| {
            let permanent = match a.first() {
                Some(x) => x.as_i32()? != 0,
                None => true,
            };
            Ok(Some(Value::NativeInt(
                lock(&s, "TextCore")?.create(permanent)?,
            )))
        });
    }
    let s = state.clone();
    register(vm, asm, INFO, "Destroy", &[I], Void, move |vm, a| {
        lock(&s, "TextCore")?.destroy(vm, a[0].as_native_int()?)?;
        Ok(None)
    });
    let s = state.clone();
    register(
        vm,
        asm,
        INFO,
        "DestroyAllTempAllocations",
        &[],
        Void,
        move |vm, _| {
            let mut infos = lock(&s, "TextCore")?;
            for e in infos.entries.values_mut().filter(|e| !e.permanent) {
                e.display.release(vm)?;
            }
            infos.entries.retain(|_, e| e.permanent);
            Ok(None)
        },
    );

    for (owner, name, param, ret) in [
        (SELECT, "GetCursorIndex", None, I4),
        (SELECT, "GetSelectIndex", None, I4),
        (SELECT, "GetCursorIndexNoValidation", None, I4),
        (SELECT, "GetSelectIndexNoValidation", None, I4),
        (SELECT, "SetCursorIndex", Some(I4), Bool),
        (SELECT, "SetSelectIndex", Some(I4), Bool),
        (SELECT, "GetIAltCursorPos", None, I4),
        (SELECT, "SetIAltCursorPos", Some(I4), Void),
        (SELECT, "GetDblClickSnap", None, I4),
        (SELECT, "SetDblClickSnap", Some(I4), Void),
        (SELECT, "GetRevealCursor", None, Bool),
        (SELECT, "SetRevealCursor", Some(Bool), Bool),
        (SELECT, "GetHasHorizontalCursorPos", None, Bool),
        (SELECT, "SetHasHorizontalCursorPos", Some(Bool), Void),
        (SELECT, "ClearCursorPos", None, Void),
        (SELECT, "SelectAll", None, I4),
        (SELECT, "SelectTextStart", None, I4),
        (SELECT, "MoveTextStart", None, I4),
        (SELECT, "GetHasSelection", None, Bool),
        (SELECT, "SelectNone", None, I4),
        (SELECT, "SelectTextEnd", None, I4),
        (SELECT, "MoveTextEnd", None, I4),
        (EDIT, "OnBlur", None, I4),
        (EDIT, "RestoreCursorState", None, Void),
        (EDIT, "EnableCursorPreviewState", Some(I4), Void),
        (EDIT, "MoveSelectionToAltCursor", None, I4),
        (EDIT, "DeleteSelection", None, I4),
    ] {
        let s = state.clone();
        if !shaping
            && matches!(
                name,
                "GetHasSelection" | "SelectNone" | "SelectTextEnd" | "MoveTextEnd" | "OnBlur"
            )
        {
            continue;
        }
        let args: Vec<_> = std::iter::once(I).chain(param).collect();
        register(vm, asm, owner, name, &args, ret.clone(), move |_, a| {
            let id = a[0].as_native_int()?;
            if id == 0 {
                return Ok(
                    (ret != Void).then_some(Value::I32(if name == "GetIAltCursorPos" {
                        -1
                    } else {
                        0
                    })),
                );
            }
            let mut infos = lock(&s, "TextCore")?;
            let e = infos
                .entries
                .get_mut(&id)
                .ok_or_else(|| host("invalid TextGenerationInfo"))?;
            let before = e.endpoints();
            let x = a.get(1).map(Value::as_i32).transpose()?.unwrap_or(0);
            let v = match name {
                "GetCursorIndex" => e.cursor.max(0).min(e.limit()),
                "GetSelectIndex" => e.anchor.max(0).min(e.limit()),
                "GetCursorIndexNoValidation" => e.cursor,
                "GetSelectIndexNoValidation" => e.anchor,
                "SetCursorIndex" => {
                    e.cursor = x;
                    i32::from(before.0 != x)
                }
                "SetSelectIndex" => {
                    e.anchor = x;
                    i32::from(before.1 != x)
                }
                "GetIAltCursorPos" => e.alternate.unwrap_or(-1),
                "SetIAltCursorPos" => {
                    e.alternate = (x != -1).then_some(x);
                    return Ok(None);
                }
                "GetDblClickSnap" => e.snap,
                "SetDblClickSnap" => {
                    e.snap = x;
                    return Ok(None);
                }
                "GetRevealCursor" => i32::from(e.reveal),
                "SetRevealCursor" => {
                    let changed = e.reveal != (x != 0);
                    e.reveal = x != 0;
                    i32::from(changed)
                }
                "GetHasHorizontalCursorPos" => i32::from(e.horizontal),
                "SetHasHorizontalCursorPos" => {
                    e.horizontal = x != 0;
                    return Ok(None);
                }
                "ClearCursorPos" => {
                    e.clear_position();
                    return Ok(None);
                }
                "SelectAll" => {
                    e.cursor = 0;
                    e.anchor = e.limit();
                    e.clear_position();
                    e.changes(before)
                }
                "SelectTextStart" => {
                    e.cursor = 0;
                    e.changes(before)
                }
                "MoveTextStart" => {
                    e.cursor = 0;
                    e.anchor = 0;
                    e.changes(before)
                }
                "GetHasSelection" | "SelectNone" | "SelectTextEnd" | "MoveTextEnd" | "OnBlur" => {
                    e.display_operation(name)
                }
                "RestoreCursorState" => {
                    e.restore();
                    return Ok(None);
                }
                "EnableCursorPreviewState" => {
                    e.preview(x);
                    return Ok(None);
                }
                "MoveSelectionToAltCursor" => e.move_to_alternate()?,
                "DeleteSelection" => e.replace(None)?,
                _ => unreachable!(),
            };
            Ok(Some(Value::I32(v)))
        });
    }
    // Before TextEditingService owned the selection, TextHandle supplied
    // both UTF-16 endpoints explicitly (start, exclusive end).
    let name = "Substring_Injected";
    if let Ok(method) = vm.find_method(asm, SELECT, name, 4)
        && let Some(p) = vm
            .assembly(asm)
            .and_then(|m| m.method(method.token))
            .ok()
            .and_then(|m| m.signature.params.get(3))
            .cloned()
        && let Some((sig, ty)) = managed_utf16::parameter(vm, asm, &p)
    {
        let s = state.clone();
        let allocator = allocator.clone();
        register(
            vm,
            asm,
            SELECT,
            name,
            &[I, I4, I4, sig],
            Void,
            move |vm, a| {
                managed_utf16::typed_referenced_value(vm, &a[3], &ty)?;
                let id = a[0].as_native_int()?;
                let infos = lock(&s, "TextCore")?;
                let units: &[u16] = if id == 0 {
                    &[]
                } else {
                    &infos
                        .entries
                        .get(&id)
                        .ok_or_else(|| host("invalid TextGenerationInfo"))?
                        .display
                        .text
                };
                let index = |x: i32| x.clamp(0, units.len() as i32) as usize;
                let l = index(a[1].as_i32()?);
                let r = index(a[2].as_i32()?);
                allocator.write_units(
                    vm,
                    &a[3],
                    true,
                    units[l.min(r)..l.max(r)].iter().copied(),
                )?;
                Ok(None)
            },
        );
    }
    for (name, ret) in [
        ("SetText_Injected", Bool),
        ("GetText_Injected", Void),
        ("GetSelectedText_Injected", Void),
        ("ReplaceSelection_Injected", I4),
    ] {
        let owner = if name == "GetSelectedText_Injected" {
            if !shaping {
                continue;
            }
            SELECT
        } else {
            EDIT
        };
        let Ok(method) = vm.find_method(asm, owner, name, 2) else {
            continue;
        };
        let Some(p) = vm
            .assembly(asm)
            .and_then(|m| m.method(method.token))
            .ok()
            .and_then(|m| m.signature.params.get(1))
            .cloned()
        else {
            continue;
        };
        let Some((sig, ty)) = managed_utf16::parameter(vm, asm, &p) else {
            continue;
        };
        let s = state.clone();
        let allocator = allocator.clone();
        register(vm, asm, owner, name, &[I, sig], ret, move |vm, a| {
            let id = a[0].as_native_int()?;
            let mut infos = lock(&s, "TextCore")?;
            let editor = if id == 0 {
                None
            } else {
                Some(
                    infos
                        .entries
                        .get_mut(&id)
                        .ok_or_else(|| host("invalid TextGenerationInfo"))?,
                )
            };
            if name == "GetSelectedText_Injected" {
                managed_utf16::typed_referenced_value(vm, &a[1], &ty)?;
                let selected = editor.map_or(&[][..], Editor::display_selection);
                allocator.write_units(vm, &a[1], true, selected.iter().copied())?;
                return Ok(None);
            }
            if name == "GetText_Injected" {
                managed_utf16::typed_referenced_value(vm, &a[1], &ty)?;
                let text = editor.map_or(&[][..], |e| e.text.as_slice());
                let text = if text.first() == Some(&0) {
                    &[][..]
                } else {
                    text
                };
                allocator.write_units(vm, &a[1], true, text.iter().copied())?;
                return Ok(None);
            }
            let Some(e) = editor else {
                return Ok(Some(Value::I32(0)));
            };
            let input = read_units(vm, &a[1], &ty)?;
            let result = if name == "SetText_Injected" {
                let changed = e.text != input;
                if changed {
                    e.text = input;
                }
                i32::from(changed)
            } else {
                e.replace(Some(input))?
            };
            Ok(Some(Value::I32(result)))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{env, fs, path::PathBuf};

    pub(super) fn write_edit(
        vm: &mut Runtime,
        engine: &crate::native::Engine,
        asm: usize,
        id: &Value,
        name: &str,
        text: &str,
    ) -> anyhow::Result<Option<Value>> {
        let m = vm.find_method(asm, EDIT, name, 2)?;
        let param = vm.assembly(asm)?.method(m.token)?.signature.params[1].clone();
        let (_, ty) = managed_utf16::parameter(vm, asm, &param).unwrap();
        let init = vm.default_value(&ty)?;
        let array = vm.new_array(ty, vec![init])?;
        let _root = vm.root(array)?;
        let out = Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 });
        let bytes: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let p = if bytes.is_empty() {
            0
        } else {
            bind::collections::persistent_bytes(engine, vm, &bytes)?
        };
        bind::extras::put_fields(
            vm,
            &out,
            &[
                ("begin", Value::NativeInt(p as isize)),
                ("length", Value::I32((bytes.len() / 2) as i32)),
            ],
        )?;
        let result = vm.invoke(m, &[id.clone(), out]);
        if p != 0 {
            bind::collections::release_bytes(engine, vm, p)?;
        }
        Ok(result?)
    }

    #[test]
    fn textcore_edit_boundaries_preserve_code_units() -> anyhow::Result<()> {
        let mut e = Editor::default();
        e.text = "A🚲月".encode_utf16().collect();
        e.cursor = 2;
        e.anchor = 1;
        assert_eq!(e.replace(None)?, 9);
        assert_eq!(e.text, [65, 0xdeb2, 0x6708]);
        e.cursor = 99;
        e.anchor = -3;
        assert_eq!(e.replace(Some(vec![66]))?, 11);
        assert_eq!(e.text, [66]);
        e.alternate = Some(2);
        e.anchor = 0;
        assert!(e.move_to_alternate().is_err());
        assert_eq!(e.text, [66]);
        assert_eq!(e.endpoints(), (1, 0));
        e.preview(3);
        e.preview(12);
        assert_eq!(e.endpoints(), (4, 4));
        assert_eq!(e.limit(), 4);
        assert_eq!(e.replace(Some(vec![]))?, 3);
        assert_eq!(e.endpoints(), (1, 1));
        Ok(())
    }

    #[test]
    #[ignore = "requires original Linux Mono TextCore modules"]
    fn original_textcore_edit_lifetime_and_flags() -> anyhow::Result<()> {
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        for module in [
            "UnityEngine.CoreModule",
            "UnityEngine.ScriptingModule",
            "Unity.Scripting",
            "UnityEngine.TextCoreFontEngineModule",
        ] {
            let path = dir.join(format!("{module}.dll"));
            if path.is_file() {
                vm.load_assembly(&fs::read(path)?)?;
            }
        }
        let asm = vm.load_assembly(&fs::read(dir.join(format!("{MODULE}.dll")))?)?;
        let engine = session::empty_engine_for_target(&version, [320, 180], Some(24));
        bind::install(&mut vm, &engine);
        let call = |vm: &mut Runtime,
                    owner: &str,
                    name: &str,
                    args: &[Value]|
         -> anyhow::Result<Option<Value>> {
            let method = vm.find_method(asm, owner, name, args.len())?;
            vm.invoke(method, args)
                .map_err(|err| anyhow::anyhow!("{owner}::{name}: {err}"))
        };
        let create = |vm: &mut Runtime, p: i32| -> anyhow::Result<Value> {
            let args = if engine.since(6000, 3) {
                vec![Value::I32(p)]
            } else {
                vec![]
            };
            Ok(call(vm, INFO, "Create", &args)?.unwrap())
        };
        let id = create(&mut vm, 1)?;
        let temp = create(&mut vm, 0)?;
        assert_ne!(id, temp);
        assert_ne!(id.as_native_int()?, 0);
        call(&mut vm, INFO, "Destroy", std::slice::from_ref(&temp))?;
        if !engine.since(6000, 6) {
            if engine.since(6000, 3) {
                call(&mut vm, INFO, "DestroyAllTempAllocations", &[])?;
            }
            call(&mut vm, INFO, "Destroy", &[id])?;
            return Ok(());
        }
        let invoke = |vm: &mut Runtime,
                      owner: &str,
                      name: &str,
                      extra: Option<i32>|
         -> anyhow::Result<Option<Value>> {
            let mut args = vec![id.clone()];
            if let Some(x) = extra {
                args.push(Value::I32(x))
            }
            call(vm, owner, name, &args)
        };
        macro_rules! op {
            ($owner:expr,$name:literal,$arg:expr,$res:expr) => {
                assert_eq!(invoke(&mut vm, $owner, $name, $arg)?, $res, $name)
            };
        }
        let n = |x| Some(Value::I32(x));
        let get = |vm: &mut Runtime| -> anyhow::Result<String> {
            let result = call(vm, EDIT, "GetText", std::slice::from_ref(&id))?.unwrap();
            Ok(String::from_utf16(&vm.string_value(&result)?)?)
        };
        let write = |vm: &mut Runtime, name: &str, text: &str| {
            write_edit(vm, &engine, asm, &id, name, text)
        };
        assert_eq!(get(&mut vm)?, "");
        assert_eq!(write(&mut vm, "SetText_Injected", "月🚲海")?, n(1));
        assert_eq!(write(&mut vm, "SetText_Injected", "月🚲海")?, n(0));
        assert_eq!(get(&mut vm)?, "月🚲海");
        op!(SELECT, "SetCursorIndex", Some(999), n(1));
        op!(SELECT, "SetCursorIndex", Some(999), n(0));
        op!(SELECT, "GetCursorIndex", None, n(4));
        op!(SELECT, "GetCursorIndexNoValidation", None, n(999));
        op!(SELECT, "SetSelectIndex", Some(-3), n(1));
        op!(SELECT, "GetSelectIndex", None, n(0));
        op!(SELECT, "GetSelectIndexNoValidation", None, n(-3));
        op!(SELECT, "SetDblClickSnap", Some(1), None);
        op!(SELECT, "GetDblClickSnap", None, n(1));
        op!(SELECT, "SetRevealCursor", Some(1), n(1));
        op!(SELECT, "SetRevealCursor", Some(1), n(0));
        op!(SELECT, "SetHasHorizontalCursorPos", Some(1), None);
        op!(SELECT, "SetIAltCursorPos", Some(3), None);
        op!(SELECT, "GetHasHorizontalCursorPos", None, n(1));
        op!(SELECT, "GetIAltCursorPos", None, n(3));
        op!(SELECT, "ClearCursorPos", None, None);
        op!(SELECT, "GetHasHorizontalCursorPos", None, n(0));
        op!(SELECT, "GetIAltCursorPos", None, n(-1));
        op!(SELECT, "GetRevealCursor", None, n(1));
        op!(SELECT, "SelectAll", None, n(3));
        op!(SELECT, "SelectAll", None, n(0));
        op!(SELECT, "SetCursorIndex", Some(3), n(1));
        op!(SELECT, "SetSelectIndex", Some(1), n(1));
        assert_eq!(write(&mut vm, "ReplaceSelection_Injected", "星")?, n(11));
        assert_eq!(get(&mut vm)?, "月星海");
        op!(EDIT, "EnableCursorPreviewState", Some(2), None);
        op!(SELECT, "GetCursorIndex", None, n(4));
        op!(EDIT, "RestoreCursorState", None, None);
        op!(SELECT, "GetCursorIndex", None, n(2));
        op!(SELECT, "SetSelectIndex", Some(1), n(1));
        op!(SELECT, "SetIAltCursorPos", Some(0), None);
        op!(EDIT, "MoveSelectionToAltCursor", None, n(11));
        assert_eq!(get(&mut vm)?, "星月海");
        op!(SELECT, "SetCursorIndex", Some(1), n(1));
        op!(EDIT, "DeleteSelection", None, n(9));
        assert_eq!(get(&mut vm)?, "月海");
        op!(SELECT, "SelectAll", None, n(2));
        op!(SELECT, "SetCursorIndex", Some(1), n(1));
        op!(SELECT, "SelectTextStart", None, n(1));
        op!(SELECT, "MoveTextStart", None, n(2));
        assert_eq!(
            call(
                &mut vm,
                SELECT,
                "GetCursorIndex",
                std::slice::from_ref(&temp)
            )?,
            n(0)
        );
        call(&mut vm, INFO, "DestroyAllTempAllocations", &[])?;
        assert!(call(&mut vm, SELECT, "GetCursorIndex", &[temp]).is_err());
        assert_eq!(get(&mut vm)?, "月海");
        call(&mut vm, INFO, "Destroy", std::slice::from_ref(&id))?;
        assert!(get(&mut vm).is_err());
        Ok(())
    }
}
