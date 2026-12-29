// SPDX-License-Identifier: MPL-2.0
//! MarshallingModule string probes. Their native purpose is to compare the
//! converted value and raise a managed ArgumentException on mismatch. They
//! are not substitutes for any game's text APIs.
use super::{
    binding_spans::Allocator,
    extras::{get_field, put_fields},
    managed_utf16, matches_static_icall,
};
use crate::native::{R, Shared, host, lock};
use crysirror_dotnet::clr::{Error, Runtime, TypeHandle, Value, metadata::TypeSig};
use std::sync::{Arc, Mutex};

const OWNER: &str = "UnityEngine.StringTests";
const MODULE: &str = "UnityEngine.MarshallingModule";
const RECORD: &str = "UnityEngine.StructCoreString";
const VECTOR: &str = "UnityEngine.StructCoreStringVector";
const VERSIONS: &[(&str, u128)] = &[
    ("2023.2.22f1", 0xb20f3c92d5360741aa58ba7bde34b53f),
    ("6000.0.85f2", 0x707fd6199cfef54d8fb8d9aa883eaf64),
    ("6000.1.17f1", 0x7f7171917fa51c40b024f1aa672cfaf2),
    ("6000.2.15f1", 0xbb2c315fcc5a0c479efa0e8f73a06ff1),
    ("6000.3.30f1", 0xeacebde249cbba4f828626e567657ac1),
    ("6000.4.12f1", 0x8274b0bfd44b0644afad5036fc564d00),
    ("6000.5.11f1", 0xc26b4c7ac5e47d44ba9f43d6378a1107),
    ("6000.6.12f1", 0x7f5e2a72bd8dd448888e4fb890cec753),
    ("6000.7.0f1", 0x84fbb40b36201a49ad280a33cb14b6a7),
];

// Player literals, not the contents of the managed sample. 2023.2.22f1
// .rodata 0x2656bc/0x23be29/0x2d51cf; 6000.7.0f1 0x2af5c0 and
// 0xf8e716/0xf8e73b. The vector and plain struct have independent fixtures.
const SCALAR: &str = "test";
const ITEMS: [&str; 2] = ["test1", "test2"];

fn argument(name: &str, detail: String) -> Error {
    Error::Managed {
        type_name: "System.ArgumentException".into(),
        message: format!("StringTests::{name} failed : {detail}"),
        stack_trace: Vec::new(),
    }
}

fn c_str(s: &str) -> &str {
    s.split_once('\0').map_or(s, |p| p.0)
}

fn check(name: &str, got: &str, want: &str) -> R<()> {
    if got == want {
        return Ok(());
    }
    Err(argument(name, format!("expected {want} but got {got}")))
}

fn array(vm: &mut Runtime) -> R<Value> {
    let mut items = Vec::with_capacity(ITEMS.len());
    for text in ITEMS {
        items.push(Value::Object(vm.string(text)?));
    }
    let ty = vm.builtin("System.String");
    Ok(Value::Object(vm.new_array(ty, items)?))
}

fn string(vm: &Runtime, v: &Value) -> R<String> {
    if v.is_null() {
        return Ok(String::new());
    }
    String::from_utf16(&vm.string_value(v)?).map_err(|_| host("invalid UTF-16 string element"))
}

// MarshallingTest::Verify<string>, Linux 2023.2 0x7eaac0 and 6000.7
// 0xf8d9c8 check the size before comparing the elements.
fn check_array(vm: &Runtime, name: &str, value: &Value) -> R<()> {
    let mut items = Vec::new();
    if !value.is_null() {
        for item in vm.array_values(value)? {
            items.push(string(vm, &item)?);
        }
    }
    if items.len() != ITEMS.len() {
        return Err(argument(
            name,
            format!(
                "size mismatch expected {} but got {}",
                ITEMS.len(),
                items.len()
            ),
        ));
    }
    if items.iter().map(String::as_str).ne(ITEMS) {
        return Err(argument(
            name,
            format!(
                "expected [{}] but got [{}]",
                ITEMS.join(", "),
                items.join(", ")
            ),
        ));
    }
    Ok(())
}

struct Strings {
    span: TypeHandle,
    allocator: Allocator,
    // 0x7d8f8d..0x7d8ff7 replaces an owned byte copy, even on empty
    // input. Consumers read via strlen; never retain the pinned CLR span.
    output: Mutex<String>,
}

#[derive(Clone, Copy)]
enum Input {
    Text,
    Null,
    Empty,
}
#[derive(Clone, Copy)]
enum Operation {
    Set,
    Check(Input),
    Return,
    Empty,
    Replace(Input),
    PreserveEmpty,
}

impl Strings {
    fn result(&self) -> R<String> {
        Ok(lock(&self.output, "native output string")?.clone())
    }

    fn invoke(&self, vm: &mut Runtime, name: &str, op: Operation, arg: &Value) -> R<()> {
        use Operation::*;
        if matches!(op, Return | Empty) {
            let output = if matches!(op, Return) {
                self.result()?
            } else {
                String::new()
            };
            return self.allocator.write_string(vm, arg, &output);
        }
        let input = managed_utf16::read(vm, arg, &self.span, usize::MAX)?;
        let text = c_str(input.as_deref().unwrap_or_default());
        let expected = match op {
            Set => {
                *lock(&self.output, "native output string")? = text.to_owned();
                return Ok(());
            }
            Check(kind) | Replace(kind) => kind,
            PreserveEmpty => Input::Empty,
            Return | Empty => unreachable!(),
        };
        let valid = match expected {
            Input::Null if input.is_some() => Err(argument(name, "expected true but got 0".into())),
            Input::Null => Ok(()),
            Input::Empty => check(name, text, ""),
            Input::Text => check(name, text, SCALAR),
        };
        // The ref wrapper always disposes the returned span in a finally,
        // including on exception. Its incoming pin cannot be passed to Free.
        if matches!(op, Replace(_) | PreserveEmpty) {
            let output = if matches!(op, Replace(_)) && valid.is_ok() {
                self.result()?
            } else {
                input.unwrap_or_default()
            };
            self.allocator.write_string(vm, arg, &output)?;
        }
        valid
    }
}

fn signature(vm: &Runtime, asm: usize, name: &str, params: &[TypeSig], ret: &TypeSig) -> bool {
    vm.find_method(asm, OWNER, name, params.len())
        .ok()
        .and_then(|m| vm.assembly(asm).ok()?.method(m.token).ok())
        .is_some_and(|m| matches_static_icall(m, params, ret))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, spans: Option<&Allocator>) {
    if e.build_target != Some(24) {
        return;
    }
    let Some(asm) = vm.assemblies().find_map(|(asm, m)| {
        (m.name == MODULE
            && VERSIONS.contains(&(
                e.unity_version.as_str(),
                u128::from_be_bytes(m.module_version_id),
            )))
        .then_some(asm)
    }) else {
        return;
    };
    let Some(allocator) = spans.cloned() else {
        return;
    };
    let Some(param) = vm
        .find_method(asm, OWNER, "SetTestOutString_Injected", 1)
        .ok()
        .and_then(|m| {
            vm.assembly(asm)
                .ok()?
                .method(m.token)
                .ok()?
                .signature
                .params
                .first()
                .cloned()
        })
    else {
        return;
    };
    let Some((sig, span)) = managed_utf16::parameter(vm, asm, &param) else {
        return;
    };
    let state = Arc::new(Strings {
        allocator,
        span,
        output: Mutex::new(SCALAR.to_owned()),
    });
    use Operation::*;
    // 2023.2 CUSTOM wrappers 0x7d9060..0x7d96df / 0x7d9f70..0x7db190;
    // 6000.7 0xf8c83f..0xf8d475 (including nullable) / 0xf8ed35..0xf8f75f.
    // Bind only MethodDefs for which the actual ABI is present.
    for (name, op) in [
        ("SetTestOutString", Set),
        ("ParameterICallString", Check(Input::Text)),
        ("ParameterICallNullString", Check(Input::Null)),
        ("ParameterCoreString", Check(Input::Text)),
        ("ParameterConstCharPtr", Check(Input::Text)),
        ("ParameterConstCharPtrNull", Check(Input::Null)),
        ("ParameterConstCharPtrEmptyString", Check(Input::Empty)),
        ("ParameterNullableString", Check(Input::Text)),
        ("ParameterNullableStringNull", Check(Input::Null)),
        ("ParameterNullableStringEmptyString", Check(Input::Empty)),
        ("ReturnCoreString", Return),
        ("ReturnCoreStringRef", Return),
        ("ReturnConstCharPtr", Return),
        ("FalseConditional", Empty),
        ("ParameterOutString", Return),
        ("ParameterOutStringInNull", Return),
        ("ParameterOutStringNotSet", Empty),
        ("ParameterRefString", Replace(Input::Text)),
        ("ParameterRefStringInNull", Replace(Input::Empty)),
        ("ParameterRefStringNotSet", PreserveEmpty),
    ] {
        let raw = format!("{name}_Injected");
        if !signature(vm, asm, &raw, std::slice::from_ref(&sig), &TypeSig::Void) {
            continue;
        }
        let strings = state.clone();
        vm.bind_named(OWNER, &raw, 1, true, move |vm, a| {
            strings.invoke(vm, name, op, &a[0])?;
            Ok(None)
        });
    }
    let arr = TypeSig::SzArray(Box::new(TypeSig::String));
    for suffix in ["Vector", "DynamicArray"] {
        let name = format!("ParameterCoreString{suffix}");
        if signature(vm, asm, &name, std::slice::from_ref(&arr), &TypeSig::Void) {
            let label = name.clone();
            vm.bind_named(OWNER, &name, 1, true, move |vm, a| {
                check_array(vm, &label, &a[0])?;
                Ok(None)
            });
        }
        for nullable in [true, false] {
            let name = format!(
                "Return{}String{suffix}",
                if nullable { "Null" } else { "Core" }
            );
            if signature(vm, asm, &name, &[], &arr) {
                vm.bind_named(OWNER, &name, 0, true, move |vm, _| {
                    Ok(Some(if nullable { Value::Null } else { array(vm)? }))
                });
            }
        }
    }
    for (name, record, input, output) in [
        ("ParameterStructCoreString", RECORD, true, false),
        ("ParameterStructCoreStringVector", VECTOR, true, false),
        ("ReturnStructCoreString", RECORD, false, true),
        ("ReturnStructCoreStringVector", VECTOR, false, true),
        ("TestCoreStringViaProxy", RECORD, true, true),
    ] {
        let Ok(ty) = vm.find_type(asm, record) else {
            continue;
        };
        let raw = format!("{name}_Injected");
        let arity = usize::from(input) + usize::from(output);
        let params = vec![TypeSig::ByRef(Box::new(TypeSig::ValueType(ty.token))); arity];
        if !signature(vm, asm, &raw, &params, &TypeSig::Void) {
            continue;
        }
        let strings = state.clone();
        vm.bind_named(OWNER, &raw, arity, true, move |vm, a| {
            if input {
                let s = managed_utf16::typed_referenced_value(vm, &a[0], &ty)?;
                let field = get_field(vm, &s, "field")?;
                if record == VECTOR {
                    check_array(vm, name, &field)?;
                } else {
                    check(name, c_str(&string(vm, &field)?), SCALAR)?;
                }
            }
            if output {
                let dest = &a[arity - 1];
                managed_utf16::typed_referenced_value(vm, dest, &ty)?;
                let field = if record == VECTOR {
                    array(vm)?
                } else if input {
                    Value::Object(vm.string(&strings.result()?)?)
                } else {
                    Value::Object(vm.string(SCALAR)?)
                };
                put_fields(vm, dest, &[("field", field)])?;
            }
            Ok(None)
        });
    }
}

#[cfg(test)]
mod tests;
