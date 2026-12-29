// SPDX-License-Identifier: MPL-2.0
//! BootConfigData wrappers can alias an opaque configuration handle. The
//! handle identifies a bag in this VM only and is never a host address.
use super::*;
use crate::managed::{Fields, Value as Field};
use crate::native::bind::{material, props};
use std::sync::{Arc, Mutex};

const BOOT: &str = "UnityEngine.BootConfigData";
const LOCAL: &str = "UnityEngine.LocalizationAsset";

#[derive(Default)]
struct Configs {
    data: HashMap<(isize, String), Vec<String>>,
    bytes: usize,
}

impl Configs {
    fn write(&mut self, key: (isize, String), value: String, append: bool) -> R<()> {
        let old = self.data.get(&key);
        let released = if append {
            0
        } else {
            old.into_iter().flatten().map(|s| s.len() + 32).sum()
        };
        let growth = if old.is_some() { 0 } else { key.1.len() + 96 };
        let bytes = self.bytes - released + growth + value.len() + 32;
        if bytes > 4 << 20 {
            return Err(host("BootConfigData storage limit"));
        }
        let list = self.data.entry(key).or_default();
        if !append {
            *list = Vec::new();
        }
        list.push(value);
        self.bytes = bytes;
        Ok(())
    }
}

fn handle(vm: &mut Runtime, v: &Value, legacy: bool) -> R<isize> {
    let ptr = if legacy {
        v.as_native_int()?
    } else {
        vm.get_field(v.as_object()?, "m_Ptr")?.as_native_int()?
    };
    if ptr == 0 {
        return Err(host("null BootConfigData handle"));
    }
    Ok(ptr)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let legacy = e.unity_version.starts_with("2017.");
    let configs = Arc::new(Mutex::new(Configs::default()));
    for (name, append) in [("Set", false), ("Append", true)] {
        let state = configs.clone();
        on(
            vm,
            e,
            BOOT,
            &[name],
            if legacy { 3 } else { 2 },
            legacy,
            move |_, vm, a| {
                let key = (handle(vm, &a[0], legacy)?, text(vm, &a[1])?);
                // AddKey calls Append(key, null) in the framework.
                let value = if a[2].is_null() {
                    String::new()
                } else {
                    text(vm, &a[2])?
                };
                state
                    .lock()
                    .map_err(|_| host("BootConfigData lock"))?
                    .write(key, value, append)?;
                Ok(None)
            },
        );
    }
    on(
        vm,
        e,
        BOOT,
        &[if legacy { "Get" } else { "GetValue" }],
        2,
        legacy,
        move |e, vm, a| {
            let key = (handle(vm, &a[0], legacy)?, text(vm, &a[1])?);
            let index = if legacy { 0 } else { a[2].as_i32()? as usize };
            let value = configs
                .lock()
                .map_err(|_| host("BootConfigData lock"))?
                .data
                .get(&key)
                .and_then(|v| v.get(index))
                .cloned();
            match value {
                Some(s) => e.string(vm, &s),
                None => Ok(Some(Value::Null)),
            }
        },
    );
    if e.since(2019, 1) {
        localization(vm, e);
    }
}

// Keep the string table in the native asset, including its pair layout, so
// clone, destruction and serialized assets use the same data as runtime ones.
fn localization(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        LOCAL,
        &["Internal_CreateInstance"],
        1,
        true,
        |e, vm, a| {
            material::new_asset(e, vm, a[0].as_object()?, 2083778819, "", Fields::default())?;
            Ok(None)
        },
    );
    props::table(
        vm,
        e,
        LOCAL,
        &[("isEditorAsset", "Editor Asset", props::P::Bool(false))],
    );
    on(
        vm,
        e,
        LOCAL,
        &["get_localeIsoCode"],
        0,
        false,
        |e, vm, a| {
            let s = props::with_fields(e, id(e, &a[0])?, |f, _| {
                f.string("Locale ISO Code").unwrap_or_default().to_owned()
            })?;
            e.string(vm, &s)
        },
    );
    on(
        vm,
        e,
        LOCAL,
        &["set_localeIsoCode"],
        1,
        false,
        |e, vm, a| {
            let s = text(vm, &a[1])?;
            props::update_fields(e, id(e, &a[0])?, |f| {
                props::set_field(f, "Locale ISO Code", Field::String(s))
            })?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        LOCAL,
        &["SetLocalizedString"],
        2,
        false,
        |e, vm, a| {
            let key = text(vm, &a[1])?;
            let value = Field::String(text(vm, &a[2])?);
            let mut invalid = false;
            props::update_fields(e, id(e, &a[0])?, |f| {
                if f.get("String Table").is_none() {
                    f.0.push(("String Table".into(), Field::Array(Vec::new())));
                }
                let Some((_, Field::Array(table))) =
                    f.0.iter_mut().find(|(name, _)| name == "String Table")
                else {
                    invalid = true;
                    return;
                };
                for pair in table.iter_mut() {
                    if let Field::Struct(p) = pair
                        && p.string("first") == Some(&key)
                    {
                        props::set_field(p, "second", value);
                        return;
                    }
                }
                table.push(Field::Struct(Fields(vec![
                    ("first".into(), Field::String(key)),
                    ("second".into(), value),
                ])));
            })?;
            if invalid {
                return Err(host("invalid LocalizationAsset string table"));
            }
            Ok(None)
        },
    );
    on(
        vm,
        e,
        LOCAL,
        &["GetLocalizedString"],
        1,
        false,
        |e, vm, a| {
            let key = text(vm, &a[1])?;
            let value = props::with_fields(e, id(e, &a[0])?, |f, _| {
                f.array("String Table")?.iter().find_map(|row| match row {
                    Field::Struct(p) if p.string("first") == Some(&key) => {
                        p.string("second").map(str::to_owned)
                    }
                    _ => None,
                })
            })?;
            e.string(vm, value.as_deref().unwrap_or(&key))
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use std::{fs, path::PathBuf};

    fn invoke(
        vm: &mut Runtime,
        module: usize,
        ty: &str,
        instance: &Value,
        name: &str,
        args: &[Value],
    ) -> anyhow::Result<Value> {
        let method = vm.find_method(module, ty, name, args.len())?;
        let mut all = vec![instance.clone()];
        all.extend_from_slice(args);
        Ok(vm.invoke(method, &all)?.unwrap_or(Value::Null))
    }

    #[test]
    #[ignore = "requires only the three framework module directories"]
    fn framework_configuration() -> anyhow::Result<()> {
        for version in ["2017.4.24f1", "2018.2.21f1", "2019.4.9f1"] {
            let dir = PathBuf::from(
                std::env::var_os(format!("UNITY_MODULES_{}", &version[..4])).unwrap(),
            );
            let mut vm = Runtime::with_game_config(Default::default());
            let core = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
            let loc = if version.starts_with("2019.") {
                Some(vm.load_assembly(&fs::read(dir.join("UnityEngine.LocalizationModule.dll"))?)?)
            } else {
                None
            };
            let engine = session::empty_engine(version, [640, 480]);
            bind::install(&mut vm, &engine);
            let wrapper = if version.starts_with("2017.") {
                "Wrap"
            } else {
                "WrapBootConfigData"
            };
            let mut wrap = |n| {
                vm.invoke_static(core, BOOT, wrapper, &[Value::NativeInt(n)])?
                    .ok_or_else(|| host("BootConfigData wrap"))
            };
            let cfg = wrap(41)?;
            let alias = wrap(41)?;
            let other = wrap(42)?;
            let key = Value::Object(vm.string("probe")?);
            let a = Value::Object(vm.string("猫")?);
            let b = Value::Object(vm.string("犬")?);
            let roots = [&cfg, &alias, &other, &key, &a, &b]
                .map(|v| vm.root(v.as_object().unwrap()).unwrap());
            let mut get =
                |o: &Value, name: &str, args: &[Value]| invoke(&mut vm, core, BOOT, o, name, args);
            get(&cfg, "Append", &[key.clone(), a.clone()])?;
            get(&cfg, "Append", &[key.clone(), b.clone()])?;
            let first = get(&alias, "Get", std::slice::from_ref(&key))?;
            assert!(get(&other, "Get", std::slice::from_ref(&key))?.is_null());
            let indexed = !version.starts_with("2017.");
            let second = if indexed {
                Some(get(&alias, "Get", &[key.clone(), Value::I32(1)])?)
            } else {
                None
            };
            get(&alias, "Set", &[key.clone(), b.clone()])?;
            let replaced = get(&cfg, "Get", std::slice::from_ref(&key))?;
            if indexed {
                assert!(get(&cfg, "Get", &[key.clone(), Value::I32(1)])?.is_null());
            }
            get(&other, "AddKey", std::slice::from_ref(&key))?;
            let flag = get(&other, "Get", std::slice::from_ref(&key))?;
            assert_eq!(text(&vm, &first)?, "猫");
            assert_eq!(text(&vm, &flag)?, "");
            assert_eq!(text(&vm, &replaced)?, "犬");
            if let Some(v) = second {
                assert_eq!(text(&vm, &v)?, "犬");
            }
            if let Some(module) = loc {
                let ty = vm.find_type(module, LOCAL)?;
                let obj = vm.new_object(&ty)?;
                let _root = vm.root(obj)?;
                let this = Value::Object(obj);
                let mut call =
                    |name: &str, args: &[Value]| invoke(&mut vm, module, LOCAL, &this, name, args);
                call(".ctor", &[])?;
                call("set_localeIsoCode", std::slice::from_ref(&key))?;
                let locale = call("get_localeIsoCode", &[])?;
                call("set_isEditorAsset", &[Value::I32(1)])?;
                assert_eq!(call("get_isEditorAsset", &[])?.as_i32()?, 1);
                call("SetLocalizedString", &[key.clone(), a.clone()])?;
                call("SetLocalizedString", &[key.clone(), b.clone()])?;
                let value = call("GetLocalizedString", std::slice::from_ref(&key))?;
                assert_eq!(text(&vm, &value)?, "犬");
                assert_eq!(text(&vm, &locale)?, "probe");
                assert_eq!(
                    props::with_fields(&engine, id(&engine, &this)?, |f, _| f
                        .array("String Table")
                        .unwrap()
                        .len())?,
                    1
                );
            }
            drop(roots);
        }
        Ok(())
    }
}
