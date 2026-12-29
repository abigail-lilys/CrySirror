// SPDX-License-Identifier: MPL-2.0
//! 2023.2 Linux 11afd60 copies both filter vectors, text and flags; 6000.7
//! 1ab33d6 compares the descriptor (including m_Query) before invalidation.
//! Do not retain guest objects: either side can mutate arrays after the call.
use super::*;
use crysirror_dotnet::clr::ObjectRef;

const DESC: &str = "Unity.Hierarchy.HierarchySearchQueryDescriptor";
const FILTER: &str = "Unity.Hierarchy.HierarchySearchFilter";
const SYSTEM: &str = "<SystemFilters>k__BackingField";
const FILTERS: &str = "<Filters>k__BackingField";
const TEXT: &str = "<TextValues>k__BackingField";
const STRICT: &str = "<Strict>k__BackingField";
const INVALID: &str = "<Invalid>k__BackingField";

#[derive(Default, PartialEq)]
pub(super) struct Query {
    raw: String,
    system: Vec<Filter>,
    filters: Vec<Filter>,
    text: Vec<String>,
    strict: bool,
    invalid: bool,
}

#[derive(Default, PartialEq)]
struct Filter {
    name: String,
    value: String,
    number: u32,
    op: i32,
}

fn text(vm: &Runtime, v: &Value) -> R<String> {
    if v.is_null() {
        Ok(String::new())
    } else {
        vm.get_string(v.as_object()?)
    }
}
fn array(vm: &mut Runtime, id: ObjectRef, name: &str) -> R<Vec<Value>> {
    let v = vm.get_field(id, name)?;
    if v.is_null() {
        Ok(vec![])
    } else {
        vm.array_values(&v)
    }
}
impl Filter {
    fn read(vm: &Runtime, v: Value) -> R<Self> {
        let Value::Struct(v) = v else {
            return Err(host("HierarchySearchFilter layout"));
        };
        let mut result = Self::default();
        for (key, value) in v.fields.iter() {
            match vm.assembly(key.assembly)?.field(key.token)?.name.as_str() {
                "<Name>k__BackingField" => result.name = text(vm, value)?,
                "<Value>k__BackingField" => result.value = text(vm, value)?,
                "<NumValue>k__BackingField" => result.number = (value.as_f64()? as f32).to_bits(),
                "<Op>k__BackingField" => result.op = value.as_i32()?,
                _ => return Err(host("unknown HierarchySearchFilter field")),
            }
        }
        Ok(result)
    }
    fn write(&self, vm: &mut Runtime, ty: &TypeHandle) -> R<Value> {
        let Value::Struct(mut out) = vm.default_value(ty)? else {
            return Err(host("HierarchySearchFilter layout"));
        };
        for key in vm.instance_fields(ty)? {
            let value = match vm.assembly(key.assembly)?.field(key.token)?.name.as_str() {
                "<Name>k__BackingField" => Value::Object(vm.string(&self.name)?),
                "<Value>k__BackingField" => Value::Object(vm.string(&self.value)?),
                "<NumValue>k__BackingField" => Value::F32(f32::from_bits(self.number)),
                "<Op>k__BackingField" => Value::I32(self.op),
                _ => return Err(host("unknown HierarchySearchFilter field")),
            };
            out.fields.insert(key, value);
        }
        Ok(Value::Struct(out))
    }
}
impl Query {
    pub(super) fn capture(vm: &mut Runtime, v: &Value) -> R<Self> {
        if v.is_null() {
            return Ok(Self::default());
        }
        let id = v.as_object()?;
        let mut q = Self::default();
        if let Ok(raw) = vm.get_field(id, "m_Query") {
            q.raw = text(vm, &raw)?;
        }
        for (key, out) in [(SYSTEM, &mut q.system), (FILTERS, &mut q.filters)] {
            for f in array(vm, id, key)? {
                out.push(Filter::read(vm, f)?);
            }
        }
        for v in array(vm, id, TEXT)? {
            q.text.push(text(vm, &v)?);
        }
        q.strict = vm.get_field(id, STRICT)?.as_i32()? != 0;
        q.invalid = vm.get_field(id, INVALID)?.as_i32()? != 0;
        Ok(q)
    }
    pub(super) fn export(&self, vm: &mut Runtime, asm: usize) -> R<Value> {
        let ty = vm.find_type(asm, DESC)?;
        let id = vm.new_object(&ty)?;
        let _held = vm.root(id)?;
        if vm.instance_fields(&ty)?.iter().any(|k| {
            vm.assembly(k.assembly)
                .and_then(|a| a.field(k.token))
                .is_ok_and(|f| f.name == "m_Query")
        }) {
            let raw = vm.string(&self.raw)?;
            vm.set_field(id, "m_Query", Value::Object(raw))?;
        }
        let filter = vm.find_type(asm, FILTER)?;
        for (key, values) in [(SYSTEM, &self.system), (FILTERS, &self.filters)] {
            let rows = values
                .iter()
                .map(|v| v.write(vm, &filter))
                .collect::<R<Vec<_>>>()?;
            let a = vm.new_array(filter.clone(), rows)?;
            vm.set_field(id, key, Value::Object(a))?;
        }
        let strings = self
            .text
            .iter()
            .map(|s| vm.string(s).map(Value::Object))
            .collect::<R<Vec<_>>>()?;
        let string = vm.builtin("System.String");
        let a = vm.new_array(string, strings)?;
        vm.set_field(id, TEXT, Value::Object(a))?;
        vm.set_field(id, STRICT, Value::I32(self.strict as i32))?;
        vm.set_field(id, INVALID, Value::I32(self.invalid as i32))?;
        Ok(Value::Object(id))
    }
    // 1ab253e tests the three vector lengths; invalid is independent.
    pub(super) fn filtering(&self) -> bool {
        !self.text.is_empty() || !self.system.is_empty() || !self.filters.is_empty()
    }
    pub(super) fn active(&self) -> bool {
        self.invalid || self.filtering()
    }
    // 11a64d0..11a650c calls StrIStr for every term, rejecting the
    // first miss. Additional predicates are delegated only when a node
    // has a handler (11b01b5..11b01f9). This tree has untyped nodes.
    pub(super) fn matches(&self, name: &str) -> bool {
        !self.invalid
            && self.text.iter().all(|term| {
                term.is_empty()
                    || name
                        .as_bytes()
                        .windows(term.len())
                        .any(|w| w.eq_ignore_ascii_case(term.as_bytes()))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::value::ManagedByRef;

    #[test]
    fn hierarchy_query_requires_all_terms_and_honors_invalid() {
        let mut q = Query {
            text: vec!["雨".into(), "couRt".into()],
            ..Default::default()
        };
        assert!(q.matches("Rain COURT 雨"));
        assert!(!q.matches("雨"));
        assert!(!q.matches("court"));
        q.invalid = true;
        assert!(!q.matches("雨court"));
        q.text.clear();
        assert!(!q.filtering() && q.active());
    }

    #[test]
    #[ignore = "Linux Mono hierarchy modules: 2023.2 and Unity 6000.x"]
    fn original_hierarchy_query_projection() -> anyhow::Result<()> {
        let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
        let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "mscorlib",
            "netstandard",
            "UnityEngine.ScriptingModule",
            "UnityEngine.CoreModule",
            "UnityEngine.HierarchyModule",
        ] {
            let f = dir.join(format!("{name}.dll"));
            if f.is_file() {
                vm.load_assembly(&std::fs::read(f)?)?;
            }
        }
        let asm = vm.load_assembly(&std::fs::read(
            dir.join("UnityEngine.HierarchyCoreModule.dll"),
        )?)?;
        let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
        bind::install(&mut vm, &e);
        let tree = vm.new_object(&vm.find_type(asm, OWNER)?)?;
        let _tree = vm.root(tree)?;
        let flat = vm.new_object(&vm.find_type(asm, FLAT)?)?;
        let _flat = vm.root(flat)?;
        let model = vm.new_object(&vm.find_type(asm, MODEL)?)?;
        let _model = vm.root(model)?;
        let call = |vm: &mut Runtime, ty: &str, method: &str, args: &[Value]| -> R<Option<Value>> {
            let obj = match ty {
                OWNER => tree,
                FLAT => flat,
                _ => model,
            };
            let m = vm.find_method(asm, ty, method, args.len())?;
            let a = std::iter::once(Value::Object(obj))
                .chain(args.iter().cloned())
                .collect::<Vec<_>>();
            vm.invoke(m, &a)
        };
        call(&mut vm, OWNER, ".ctor", &[])?;
        let root = call(&mut vm, OWNER, "get_Root", &[])?.unwrap();
        let node = vm.find_type(asm, NODE)?;
        let add = |vm: &mut Runtime, parent: &Value, name: &str| -> R<_> {
            let v = call(vm, OWNER, "Add", std::slice::from_ref(parent))?.unwrap();
            let id = vm.box_value(v, &node)?.as_object()?;
            let guard = vm.root(id)?;
            let byref = Value::ByRef(ManagedByRef::Boxed(id));
            let label = Value::Object(vm.string(name)?);
            call(vm, OWNER, "SetName", &[byref.clone(), label])?;
            Ok((byref, guard))
        };
        let (parent, _p) = add(&mut vm, &root, "Court")?;
        let (child, _c) = add(&mut vm, &parent, "Rain Court 雨")?;
        let (_sibling, _s) = add(&mut vm, &root, "雨")?;
        call(&mut vm, FLAT, ".ctor", &[Value::Object(tree)])?;
        call(&mut vm, FLAT, "Update", &[])?;
        call(
            &mut vm,
            MODEL,
            ".ctor",
            &[Value::Object(flat), Value::I32(0)],
        )?;
        let read = |vm: &mut Runtime, method: &str| call(vm, MODEL, method, &[]);
        let count = |vm: &mut Runtime| -> R<i32> { read(vm, "get_Count")?.unwrap().as_i32() };
        read(&mut vm, "Update")?;
        assert_eq!(count(&mut vm)?, 2);
        let descriptor = vm.find_type(asm, DESC)?;
        let q = vm.new_object(&descriptor)?;
        let _q = vm.root(q)?;
        let first = Value::Object(vm.string("cOURT")?);
        let second = Value::Object(vm.string("雨")?);
        let string = vm.builtin("System.String");
        let words = vm.new_array(string, vec![first, second])?;
        vm.set_field(q, TEXT, Value::Object(words))?;
        vm.set_field(q, STRICT, Value::I32(1))?;
        let submit = |vm: &mut Runtime| call(vm, MODEL, "set_Query", &[Value::Object(q)]);
        submit(&mut vm)?;
        vm.set_field(q, TEXT, Value::Null)?;
        let returned = read(&mut vm, "get_Query")?.unwrap().as_object()?;
        assert_ne!(returned, q);
        let result = vm.get_field(returned, TEXT)?;
        assert_ne!(result, Value::Object(words));
        let values = vm.array_values(&result)?;
        assert_eq!(values.len(), 2);
        assert_eq!(text(&vm, &values[1])?, "雨");
        assert_eq!(vm.get_field(returned, STRICT)?.as_i32()?, 1);
        assert_eq!(read(&mut vm, "get_UpdateNeeded")?, Some(Value::I32(1)));
        assert_eq!(count(&mut vm)?, 2);
        let modern = vm.find_method(asm, MODEL, "get_Filtering", 0).is_ok();
        if modern {
            assert_eq!(read(&mut vm, "get_Filtering")?, Some(Value::I32(1)));
        }
        read(&mut vm, "Update")?;
        assert_eq!(count(&mut vm)?, 1);
        assert_eq!(
            call(&mut vm, MODEL, "IndexOf", &[child])?,
            Some(Value::I32(0))
        );
        let matches = vm
            .find_method(asm, MODEL, "get_SearchMatchCount", 0)
            .is_ok();
        if matches {
            assert_eq!(read(&mut vm, "get_SearchMatchCount")?, Some(Value::I32(1)));
        }
        vm.set_field(q, INVALID, Value::I32(1))?;
        submit(&mut vm)?;
        read(&mut vm, "Update")?;
        assert_eq!(count(&mut vm)?, 0);
        vm.set_field(q, INVALID, Value::I32(0))?;
        submit(&mut vm)?;
        read(&mut vm, "Update")?;
        assert_eq!(count(&mut vm)?, 2);
        if modern {
            assert_eq!(read(&mut vm, "get_Filtering")?, Some(Value::I32(0)));
        }
        if matches {
            assert_eq!(read(&mut vm, "get_SearchMatchCount")?, Some(Value::I32(0)));
        }
        for ty in [MODEL, FLAT, OWNER] {
            call(&mut vm, ty, "Dispose", &[])?;
        }
        Ok(())
    }
}
