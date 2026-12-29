// SPDX-License-Identifier: MPL-2.0
//! Stripped player scripts whose layouts are absent from the bundles.
//! Query the guest's own class and field metadata, including inflated
//! generic fields. Feed the same serialized-field writer as Mono.
use super::{Generator, Ty, prim};
use crate::native::{
    session::Setup,
    trees::{LAYOUTS_WITH_VALUE_TYPES, ScriptSample, since},
};
use crate::{
    SerializedFile,
    typetree::{MissingReference, RefType, TypeNode, TypeTree},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_guest_x64::{Machine, il2cpp::Il2Cpp};
use std::collections::HashMap;

pub(super) const IMAGE: usize = usize::MAX;

#[derive(Default)]
pub(super) struct Class {
    pub name: String,
    pub base: Option<Ty>,
    pub flags: u32,
    pub repr: Option<Ty>,
    pub fields: Vec<(String, Ty)>,
    pub references: std::collections::HashSet<String>,
}

struct Inspect<'a> {
    api: &'a Il2Cpp,
    m: &'a mut Machine,
    object: u64,
    serialize: Option<u64>,
    serialize_ref: Option<u64>,
    inspected: HashMap<u64, u32>,
}

fn named(row: u32) -> Ty {
    Ty::Named {
        asm: IMAGE,
        row,
        args: vec![],
    }
}

impl Inspect<'_> {
    fn has(&mut self, field: u64, attr: Option<u64>) -> Result<bool> {
        let Some(attr) = attr else {
            return Ok(false);
        };
        let f = Il2Cpp::export_addr(self.m, "il2cpp_field_has_attribute")?;
        Ok(self.m.call(f, &[field, attr])? & 255 != 0)
    }

    fn ty(&mut self, g: &mut Generator<'_>, t: u64, depth: usize) -> Result<Ty> {
        ensure!(depth < 64 && t != 0, "invalid IL2CPP field type");
        let kind = self.api.type_kind(self.m, t)?;
        if matches!(kind, 0x0f | 0x10 | 0x14 | 0x1b) {
            return Ok(Ty::Unsupported);
        }
        if kind == 0x0e {
            return Ok(Ty::String);
        }
        let c = self.api.class_from_type(self.m, t)?;
        ensure!(c != 0, "unresolved IL2CPP type {kind:#x}");
        if kind == 0x1d {
            let elt = self.api.class_element_class(self.m, c)?;
            ensure!(elt != 0, "missing array element");
            let t = self.api.class_type(self.m, elt)?;
            return Ok(Ty::Array(Box::new(self.ty(g, t, depth + 1)?)));
        }
        let name = self.api.class_full_name(self.m, c)?;
        if let Some((n, a)) = prim(&name) {
            return Ok(Ty::Prim(n, a));
        }
        if name == "System.Collections.Generic.List`1" {
            let items = self
                .api
                .fields(self.m, c)?
                .into_iter()
                .find(|f| f.name == "_items")
                .context("List<T> storage")?;
            ensure!(
                self.api.type_kind(self.m, items.ty)? == 0x1d,
                "invalid List<T> storage"
            );
            return self.ty(g, items.ty, depth + 1);
        }
        if name.starts_with("System.") || kind == 0x15 && !g.generic_instances {
            return Ok(Ty::Unsupported);
        }
        if self.api.class_is_assignable_from(self.m, self.object, c)? {
            // A serialized UnityEngine.Object field is always a PPtr, even
            // when the target itself has a complex or recursive layout.
            let row = g.reflected.len() as u32;
            g.reflected.push(Class {
                name,
                base: Some(Ty::External("UnityEngine.Object".into())),
                ..Default::default()
            });
            return Ok(named(row));
        }
        self.class(g, c, depth + 1)
    }

    fn class(&mut self, g: &mut Generator<'_>, c: u64, depth: usize) -> Result<Ty> {
        ensure!(
            depth < 64 && g.reflected.len() < 65536,
            "IL2CPP script graph limit"
        );
        if let Some(&row) = self.inspected.get(&c) {
            return Ok(named(row));
        }
        let row = g.reflected.len() as u32;
        self.inspected.insert(c, row);
        let name = self.api.class_full_name(self.m, c)?;
        let flags = self.api.class_flags(self.m, c)?;
        g.reflected.push(Class::default());
        let mut class = Class {
            name,
            flags,
            ..Default::default()
        };
        if self.api.class_is_enum(self.m, c)? {
            let t = self
                .api
                .class_enum_basetype(self.m, c)?
                .context("enum base type")?;
            class.repr = Some(self.ty(g, t, depth + 1)?);
            class.base = Some(Ty::External("System.Enum".into()));
        } else {
            if let Some(base) = self.api.class_parent(self.m, c)? {
                let name = self.api.class_full_name(self.m, base)?;
                class.base = Some(
                    if matches!(
                        name.as_str(),
                        "UnityEngine.MonoBehaviour"
                            | "UnityEngine.ScriptableObject"
                            | "UnityEngine.Behaviour"
                            | "UnityEngine.Component"
                            | "UnityEngine.Object"
                    ) || name.starts_with("System.")
                    {
                        Ty::External(name)
                    } else {
                        ensure!(
                            !self
                                .inspected
                                .get(&base)
                                .is_some_and(|&index| g.reflected[index as usize].name.is_empty()),
                            "cyclic base type"
                        );
                        self.class(g, base, depth + 1)?
                    },
                );
            }
            for f in self.api.fields(self.m, c)? {
                if f.flags & 0xf0 != 0 {
                    continue;
                }
                if self.has(f.ptr, self.serialize_ref)? {
                    class.references.insert(f.name.clone());
                } else if f.flags & 7 != 6 && !self.has(f.ptr, self.serialize)? {
                    continue;
                }
                let ty = self
                    .ty(g, f.ty, depth + 1)
                    .with_context(|| format!("{}.{}", class.name, f.name))?;
                class.fields.push((f.name, ty));
            }
        }
        g.reflected[row as usize] = class;
        Ok(named(row))
    }

    fn reference(&mut self, g: &mut Generator<'_>, key: &MissingReference) -> Result<RefType> {
        let c = self
            .api
            .class_in(self.m, &key.assembly, &key.namespace, &key.class)?
            .with_context(|| key.to_string())?;
        ensure!(
            !self.api.class_is_assignable_from(self.m, self.object, c)?,
            "UnityEngine.Object in managed reference"
        );
        let Ty::Named { row, .. } = self.class(g, c, 0)? else {
            bail!("invalid managed reference class")
        };
        let class = &g.reflected[row as usize];
        // Unlike scanning every type in Mono assemblies, a player registry
        // explicitly names its concrete type. IL2CPP can omit Serializable
        // here. Reject abstract/interface entries and require exact bytes.
        ensure!(
            class.flags & 0xa0 == 0,
            "expected concrete class {}",
            class.name
        );
        let mut nodes = vec![TypeNode {
            type_name: class.name.clone(),
            name: "Base".into(),
            byte_size: -1,
            level: 0,
            is_array: false,
            meta_flag: 0,
        }];
        g.members(IMAGE, row, &[], 1, 0, &mut nodes, &mut false)?;
        Ok(RefType {
            namespace: key.namespace.clone(),
            assembly: key.assembly.clone(),
            class: key.class.clone(),
            tree: TypeTree { nodes }.into(),
        })
    }

    // Each object (even two instances of the same component) can
    // store different concrete types. Only publish a layout after consuming
    // the complete object, including padding.
    fn validate(
        &mut self,
        g: &mut Generator<'_>,
        tree: &TypeTree,
        bytes: &[u8],
        refs: &mut Vec<RefType>,
    ) -> Result<()> {
        let before = refs.len();
        while let Err(err) = tree.decode_with(bytes, refs) {
            let Some(key) = err.downcast_ref::<MissingReference>() else {
                return Err(err);
            };
            ensure!(
                refs.len() - before < 128,
                "too many distinct managed references in sample"
            );
            refs.push(self.reference(g, key)?);
        }
        Ok(())
    }

    fn generate(&mut self, g: &mut Generator<'_>, sample: &ScriptSample) -> Result<TypeTree> {
        // Keep identically named classes from different images distinct.
        self.inspected.clear();
        g.reflected.clear();
        g.by_name.clear();
        let (ns, name) = sample.class.rsplit_once('.').unwrap_or(("", &sample.class));
        let c = self
            .api
            .class_in(self.m, &sample.assembly, ns, name)?
            .context("script class absent in guest image")?;
        let Ty::Named { row, .. } = self.class(g, c, 0)? else {
            bail!("not a script class")
        };
        g.by_name.insert(sample.class.clone(), (IMAGE, row));
        g.mono_behaviour(&sample.class)
    }
}

pub(crate) fn derive(
    setup: &mut Setup,
    samples: &[ScriptSample],
    api: &Il2Cpp,
    m: &mut Machine,
) -> Result<()> {
    if samples.is_empty() {
        return Ok(());
    }
    let mut inspect = Inspect {
        object: api
            .class(m, "UnityEngine", "Object")?
            .context("missing UnityEngine.Object")?,
        serialize: api.class(m, "UnityEngine", "SerializeField")?,
        serialize_ref: api.class(m, "UnityEngine", "SerializeReference")?,
        inspected: HashMap::new(),
        api,
        m,
    };
    let mut files = HashMap::new();
    let mut accepted = Vec::new();
    let mut references = Vec::new();
    let version = &setup.unity_version;
    let mut g = Generator::new(vec![], &setup.registry)?
        .unity_rules(vec![], since(version, 2020, 1))
        .stable_references(since(version, 2021, 2))
        .engine_layouts(
            crate::layouts::for_classes(version, |id| LAYOUTS_WITH_VALUE_TYPES.contains(&id))
                .into_iter()
                .map(|(_, tree)| tree),
        );
    for sample in samples {
        let checkpoint = references.len();
        let result = (|| -> Result<TypeTree> {
            let tree = inspect.generate(&mut g, sample)?;
            if !files.contains_key(&sample.file) {
                let path =
                    VfsPath::new(Mount::Asset, &format!("{}/{}", setup.data_dir, sample.file))?;
                files.insert(
                    sample.file.clone(),
                    SerializedFile::open(setup.storage.open_asset(&path)?)?,
                );
            }
            let file = &files[&sample.file];
            let object = file
                .object(sample.path_id)
                .context("script sample missing")?;
            let bytes = file.bytes(object)?;
            inspect.validate(&mut g, &tree, &bytes, &mut references)?;
            Ok(tree)
        })();
        match result {
            Ok(tree) => accepted.push((sample.script, tree)),
            Err(e) => {
                references.truncate(checkpoint);
                let msg = format!(
                    "IL2CPP script {} {}:{}: {e:#}",
                    sample.class, sample.file, sample.path_id
                );
                eprintln!("unity: {msg}");
                setup.log.push(msg);
            }
        }
    }
    // Discovery samples just one object per script. Resolve polymorphic
    // payloads from the other instances too, without reflecting every class
    // in the player or guessing the size of an unknown payload.
    let polymorphic: HashMap<_, _> = accepted
        .iter()
        .filter(|(_, t)| {
            t.nodes
                .iter()
                .any(|n| n.type_name == "ManagedReferencesRegistry")
        })
        .map(|(script, t)| (*script, t))
        .collect();
    if !polymorphic.is_empty() {
        for name in
            crate::native::trees::player_file_names(setup.storage.as_ref(), &setup.data_dir)?
        {
            let extra;
            let file = if let Some(file) = files.get(&name) {
                file
            } else {
                let path = VfsPath::new(Mount::Asset, &format!("{}/{}", setup.data_dir, name))?;
                let Ok(asset) = setup.storage.open_asset(&path) else {
                    continue;
                };
                let Ok(f) = SerializedFile::open(asset) else {
                    continue;
                };
                extra = f;
                &extra
            };
            if !file.ref_types.is_empty() {
                continue;
            }
            for object in &file.objects {
                let Some(tree) = object
                    .type_index
                    .and_then(|i| file.types.get(i))
                    .and_then(|t| t.script_id)
                    .and_then(|k| polymorphic.get(&k))
                else {
                    continue;
                };
                let bytes = file.bytes(object)?;
                let checkpoint = references.len();
                if let Err(e) = inspect.validate(&mut g, tree, &bytes, &mut references) {
                    references.truncate(checkpoint);
                    setup.log.push(format!(
                        "IL2CPP reference layout {name}:{}: {e:#}",
                        object.path_id
                    ));
                }
            }
        }
        setup.log.push(format!(
            "IL2CPP resolved {} managed reference layouts",
            references.len()
        ));
    }
    let msg = format!(
        "IL2CPP script layouts: {}/{} decoded complete player samples",
        accepted.len(),
        samples.len()
    );
    eprintln!("unity: {msg}");
    setup.log.push(msg);
    if !references.is_empty() {
        setup.registry.set_reference_types(references);
    }
    for (id, tree) in accepted {
        setup.registry.insert_script(id, tree);
    }
    Ok(())
}

#[test]
fn reflected_layout_requires_exact_bytes_and_preserves_field_order() -> Result<()> {
    use crate::managed::Value;
    let registry = crate::TreeRegistry::default();
    let mut g = Generator::new(vec![], &registry)?;
    g.reflected = vec![
        Class {
            name: "Sample.Settings".into(),
            base: Some(named(1)),
            fields: vec![
                ("mode".into(), named(2)),
                ("values".into(), Ty::Array(Box::new(Ty::Prim("int", false)))),
                ("texture".into(), named(3)),
            ],
            ..Class::default()
        },
        Class {
            name: "Sample.Base".into(),
            base: Some(Ty::External("UnityEngine.ScriptableObject".into())),
            fields: vec![("version".into(), Ty::Prim("int", false))],
            ..Class::default()
        },
        Class {
            name: "Sample.Mode".into(),
            base: Some(Ty::External("System.Enum".into())),
            repr: Some(Ty::Prim("UInt8", true)),
            ..Class::default()
        },
        Class {
            name: "UnityEngine.Texture".into(),
            base: Some(Ty::External("UnityEngine.Object".into())),
            ..Class::default()
        },
    ];
    g.by_name.insert("Sample.Settings".into(), (IMAGE, 0));
    let tree = g.mono_behaviour("Sample.Settings")?;
    let mut bytes = vec![0; 32];
    for value in [9_i32, 3, 2, -8, 24, 1, 99, 0] {
        bytes.extend(value.to_le_bytes());
    }
    let f = tree.decode(&bytes)?;
    assert_eq!(f.int("version"), Some(9));
    assert_eq!(f.int("mode"), Some(3));
    assert_eq!(
        f.array("values").unwrap(),
        &[Value::Int(-8), Value::Int(24)]
    );
    let texture = f.pptr("texture").unwrap();
    assert_eq!((texture.file_id, texture.path_id), (1, 99));
    assert!(tree.decode(&bytes[..bytes.len() - 1]).is_err());
    bytes.push(0);
    assert!(tree.decode(&bytes).is_err());
    Ok(())
}

#[test]
fn reflected_reference_list_looks_up_concrete_assembly_and_decodes_value() -> Result<()> {
    let registry = crate::TreeRegistry::default();
    let mut g = Generator::new(vec![], &registry)?.stable_references(false);
    g.reflected.push(Class {
        name: "Sample.Volume".into(),
        fields: vec![("passes".into(), Ty::Array(Box::new(Ty::Unsupported)))],
        references: ["passes".into()].into_iter().collect(),
        ..Class::default()
    });
    g.by_name.insert("Sample.Volume".into(), (IMAGE, 0));
    let tree = g.mono_behaviour("Sample.Volume")?;
    let mut bytes = vec![0u8; 32];
    for n in [1i32, 0, 1] {
        bytes.extend(n.to_le_bytes());
    }
    for s in ["Custom", "Effects", "Runtime"] {
        bytes.extend((s.len() as i32).to_le_bytes());
        bytes.extend(s.as_bytes());
        bytes.resize(bytes.len().next_multiple_of(4), 0);
    }
    bytes.extend(37i32.to_le_bytes());
    for s in ["Terminus", "UnityEngine.DMAT", "FAKE_ASM"] {
        bytes.extend((s.len() as i32).to_le_bytes());
        bytes.extend(s.as_bytes());
        bytes.resize(bytes.len().next_multiple_of(4), 0);
    }
    let err = tree.decode(&bytes).unwrap_err();
    let key = err
        .downcast_ref::<MissingReference>()
        .context("concrete type lookup")?;
    assert_eq!(
        (
            key.class.as_str(),
            key.namespace.as_str(),
            key.assembly.as_str()
        ),
        ("Custom", "Effects", "Runtime")
    );
    let node = |t: &str, n: &str, level| TypeNode {
        type_name: t.into(),
        name: n.into(),
        byte_size: -1,
        level,
        is_array: false,
        meta_flag: 0,
    };
    let refs = [RefType {
        class: key.class.clone(),
        namespace: key.namespace.clone(),
        assembly: key.assembly.clone(),
        tree: TypeTree {
            nodes: vec![node("Custom", "Base", 0), node("int", "width", 1)],
        }
        .into(),
    }];
    let data = tree.decode_with(&bytes, &refs)?;
    let Some([crate::managed::Value::Struct(entry)]) =
        data.fields("references").and_then(|r| r.array("RefIds"))
    else {
        bail!("expected one entry")
    };
    assert_eq!(entry.fields("data").and_then(|d| d.int("width")), Some(37));
    assert!(tree.decode_with(&bytes[..bytes.len() - 1], &refs).is_err());
    Ok(())
}
