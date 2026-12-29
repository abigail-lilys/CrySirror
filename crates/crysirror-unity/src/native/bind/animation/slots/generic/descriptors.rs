// SPDX-License-Identifier: MPL-2.0
//! Keep the clip's authored property hashes and type codes. The pose
//! decoder normalizes rotation and RectTransform curves for sampling.
use super::super::{self as slots, Binding, Slot, crc32, props};
use super::{BINDING, Channel, Target, entity_ids};
use crate::{
    PPtr,
    managed::{Fields, Value as F},
    native::{Engine, R, host, lock, math::put, text, world::Kind},
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value};
use std::collections::{HashMap, HashSet};

const DISCRETE: u32 = 1;
const OBJECT: u32 = 2;
const SERIALIZE_REFERENCE: u32 = 4;

pub(super) struct Layout {
    ty: TypeHandle,
    pub size: usize,
    class: usize,
}

impl Layout {
    pub(super) fn new(e: &Engine, vm: &mut Runtime) -> R<Self> {
        let ty = e.managed_type(vm, BINDING)?;
        let class = 8 + entity_ids::stride(e, vm)?;
        let size = vm
            .unmanaged_size(&ty)?
            .ok_or_else(|| host("non-blittable GenericBinding"))?;
        if !matches!((class, size), (12, 24) | (16, 32)) {
            return Err(host(format!(
                "unexpected GenericBinding layout {class}/{size}"
            )));
        }
        Ok(Self { ty, size, class })
    }
    fn value(&self, vm: &mut Runtime, d: &Descriptor) -> R<Value> {
        let mut bytes = [0u8; 32];
        bytes[..4].copy_from_slice(&d.binding.path.to_le_bytes());
        bytes[4..8].copy_from_slice(&d.binding.attribute.to_le_bytes());
        bytes[8..12].copy_from_slice(&d.script.to_le_bytes());
        bytes[self.class..][..4].copy_from_slice(&d.binding.class_id.to_le_bytes());
        bytes[self.class + 4] = d.binding.custom;
        bytes[self.class + 8..][..4].copy_from_slice(&d.flags.to_le_bytes());
        vm.native_value_from_image(&self.ty, &bytes[..self.size])
    }
    pub(super) fn parse(&self, bytes: &[u8]) -> R<Descriptor> {
        let word = |i: usize| super::word(&bytes[i..]);
        if self.class == 16 && word(12) != 0 {
            return Err(host("unrecognized script EntityId"));
        }
        Ok(Descriptor::new(
            word(0),
            word(4),
            word(self.class) as i32,
            bytes[self.class + 4],
            word(8) as i32,
            word(self.class + 8),
        ))
    }
}

pub(super) struct Descriptor {
    pub binding: Binding,
    script: i32,
    flags: u32,
}

impl Descriptor {
    fn new(path: u32, attribute: u32, class_id: i32, custom: u8, script: i32, flags: u32) -> Self {
        Self {
            binding: Binding {
                path,
                attribute,
                class_id,
                script: PPtr::default(),
                pptr: flags & OBJECT != 0,
                custom,
                curves: 1,
            },
            script,
            flags,
        }
    }
    pub(super) fn resolve(
        &self,
        e: &Engine,
        vm: &mut Runtime,
        map: &HashMap<u32, i32>,
    ) -> R<Target> {
        let b = &self.binding;
        if self.flags & SERIALIZE_REFERENCE != 0 {
            return Err(host(
                "SerializeReference property path resolution unavailable",
            ));
        }
        let go = *map
            .get(&b.path)
            .ok_or_else(|| host("animation target outside root hierarchy"))?;
        let script = if self.script != 0 {
            Some(
                lock(&e.bound_properties, "script properties")?
                    .scripts
                    .get(&self.script)
                    .cloned()
                    .ok_or_else(|| host("unknown bound script identity"))?,
            )
        } else {
            None
        };
        let slot = slots::resolve(e, vm, go, b, script.as_deref())?;
        if matches!(slot, Slot::Missing) {
            return Err(host(format!(
                "unresolved animation property {}:{:#x}",
                b.class_id, b.attribute
            )));
        }
        let channel = if self.flags & DISCRETE != 0 {
            Channel::Discrete
        } else if b.pptr {
            Channel::Entity
        } else {
            Channel::Float
        };
        Ok(Target { slot, channel })
    }
}

fn array(e: &Engine, vm: &mut Runtime, items: Vec<Descriptor>) -> R<Option<Value>> {
    let layout = Layout::new(e, vm)?;
    let values = items
        .iter()
        .map(|d| layout.value(vm, d))
        .collect::<R<Vec<_>>>()?;
    Ok(Some(Value::Object(vm.new_array(layout.ty, values)?)))
}

fn script_id(e: &Engine, name: String) -> R<i32> {
    let mut state = lock(&e.bound_properties, "script properties")?;
    if let Some((&id, _)) = state.scripts.iter().find(|(_, n)| **n == name) {
        return Ok(id);
    }
    let id = e.world()?.allocate_id(true);
    state.scripts.insert(id, name);
    Ok(id)
}

fn clip_script(e: &Engine, vm: &mut Runtime, file: Option<usize>, fields: &Fields) -> R<i32> {
    let Some(p) = fields.pptr("script").filter(|p| !p.is_null()) else {
        return Ok(0);
    };
    let file = file.ok_or_else(|| host("clip script reference without a source file"))?;
    let ty = crate::native::loader::script_type(e, vm, file, p, true)?
        .ok_or_else(|| host("unresolved animation clip script"))?;
    script_id(e, vm.type_name(&ty)?)
}

pub(super) fn curves(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = e.world()?.id(&a[0])?;
    let (fields, file) = props::component_fields(e, id)?;
    let mut items = Vec::new();
    if let Some(rows) = fields
        .fields("m_ClipBindingConstant")
        .and_then(|f| f.array("genericBindings"))
        .filter(|r| !r.is_empty())
    {
        for row in rows {
            let F::Struct(f) = row else {
                return Err(host("non-record clip binding"));
            };
            let mut flags = 0;
            for (name, flag) in [
                ("isIntCurve", DISCRETE),
                ("isPPtrCurve", OBJECT),
                ("isSerializeReferenceCurve", SERIALIZE_REFERENCE),
            ] {
                if f.bool(name) == Some(true) {
                    flags |= flag
                }
            }
            items.push(Descriptor::new(
                f.int("path").unwrap_or(0) as u32,
                f.int("attribute")
                    .ok_or_else(|| host("clip property has no hash"))? as u32,
                f.int("typeID")
                    .ok_or_else(|| host("clip property has no type"))? as i32,
                f.int("customType").unwrap_or(0) as u8,
                clip_script(e, vm, file, f)?,
                flags,
            ));
        }
    } else {
        for (key, group) in [
            ("m_PositionCurves", 1),
            ("m_RotationCurves", 2),
            ("m_ScaleCurves", 3),
            ("m_EulerCurves", 4),
            ("m_FloatCurves", 0),
            ("m_PPtrCurves", 0),
        ] {
            for row in fields.array(key).unwrap_or_default() {
                let F::Struct(f) = row else {
                    return Err(host("non-record animation track"));
                };
                let path = crc32(f.string("path").unwrap_or_default());
                let (class, attribute, custom) = if group != 0 {
                    (4, group, 0)
                } else {
                    let class = f.int("classID").ok_or_else(|| host("track class"))? as i32;
                    let (attr, custom) = slots::named(
                        class,
                        f.string("attribute")
                            .ok_or_else(|| host("track property"))?,
                    );
                    (class, attr, custom)
                };
                let flags = if key == "m_PPtrCurves" { OBJECT } else { 0 };
                items.push(Descriptor::new(
                    path,
                    attribute,
                    class,
                    custom,
                    clip_script(e, vm, file, f)?,
                    flags,
                ));
            }
        }
    }
    array(e, vm, items)
}

fn descriptor(
    e: &Engine,
    vm: &mut Runtime,
    target: i32,
    path: u32,
    name: &str,
    reference: bool,
) -> R<Option<Descriptor>> {
    let (class, go, script) = {
        let w = e.world()?;
        let obj = w.obj(target)?;
        let script = if matches!(obj.kind, Kind::Script(_)) {
            Some(vm.type_name(&obj.ty)?)
        } else {
            None
        };
        (obj.class, w.owner(target)?, script)
    };
    if name.is_empty() || class == 4 || class == 1 && name != "m_IsActive" {
        return Ok(None);
    }
    let (hash, custom) = if class == 212 && name == "m_Sprite" {
        (0, 23)
    } else {
        slots::named(class, name)
    };
    let mut d = Descriptor::new(
        path,
        hash,
        class,
        custom,
        0,
        if reference { OBJECT } else { 0 },
    );
    let s = slots::resolve(e, vm, go, &d.binding, script.as_deref())?;
    if s.object() != Some(target) {
        return Ok(None);
    }
    let channel = match &s {
        Slot::Field { id, path } => {
            props::with_fields(e, *id, |f, _| match props::field(f, path) {
                Some(F::PPtr(_)) => Some(OBJECT),
                Some(F::Int(_)) => Some(DISCRETE),
                _ if slots::number_at(f, path).is_some() => Some(0),
                _ => None,
            })?
        }
        Slot::Script { steps, .. } => {
            let field = vm.field_type(
                steps
                    .last()
                    .ok_or_else(|| host("script binding without field"))?,
            )?;
            match vm.type_name(&field)?.as_str() {
                "System.Int32" | "System.UInt32" => Some(DISCRETE),
                "System.Boolean" | "System.Single" | "System.Double" => Some(0),
                _ if e.derives(vm, &field, "UnityEngine.Object")? => Some(OBJECT),
                _ => None,
            }
        }
        Slot::Material { .. } => Some(OBJECT),
        Slot::Missing => None,
        _ => Some(0),
    };
    let Some(flags) = channel.filter(|&f| (f == OBJECT) == reference) else {
        return Ok(None);
    };
    d.flags = flags;
    if let Some(script) = script {
        d.script = script_id(e, script)?
    }
    Ok(Some(d))
}

fn path(e: &Engine, target: i32, root: i32) -> R<Option<u32>> {
    let w = e.world()?;
    let mut go = w.owner(target)?;
    let mut parts = Vec::new();
    while go != root {
        if parts.len() >= w.objects.len() {
            return Err(host("cyclic animation hierarchy"));
        }
        parts.push(w.obj(go)?.name.as_str());
        let Some(parent) = w.tr(w.transform_of(go)?)?.parent else {
            return Ok(None);
        };
        go = w.tr(parent)?.go;
    }
    parts.reverse();
    Ok(Some(crc32(&parts.join("/"))))
}

pub(super) fn create(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let (id, root) = {
        let w = e.world()?;
        (w.id(&a[0])?, w.id(&a[2])?)
    };
    let name = text(vm, &a[1])?;
    let reference = a.len() == 5 && a[3].as_i32()? != 0;
    let item = match path(e, id, root)? {
        Some(path) => descriptor(e, vm, id, path, &name, reference)?,
        None => None,
    };
    let layout = Layout::new(e, vm)?;
    let value = match &item {
        Some(d) => layout.value(vm, d)?,
        None => vm.native_value_from_image(&layout.ty, &vec![0; layout.size])?,
    };
    put(vm, a.last().unwrap(), value)?;
    Ok(Some(Value::I32(i32::from(item.is_some()))))
}

fn names(name: &str, value: &F, out: &mut Vec<(String, bool)>, depth: u8) {
    if depth > 8 {
        return;
    }
    match value {
        F::Struct(f) => {
            for (child, v) in &f.0 {
                names(&format!("{name}.{child}"), v, out, depth + 1)
            }
        }
        F::Floats(lanes) if lanes.len() <= 4 => {
            let suffix = if name.contains("Color") {
                "rgba"
            } else {
                "xyzw"
            };
            for axis in suffix.chars().take(lanes.len()) {
                out.push((format!("{name}.{axis}"), false))
            }
        }
        F::PPtr(_) => out.push((name.into(), true)),
        F::Float(_) | F::Int(_) | F::Bool(_) => out.push((name.into(), false)),
        _ => {}
    }
}

pub(super) fn enumerate(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let (id, root, components) = {
        let w = e.world()?;
        let id = w.id(&a[0])?;
        (id, w.id(&a[1])?, w.go(id)?.components.clone())
    };
    let Some(path) = path(e, id, root)? else {
        return array(e, vm, vec![]);
    };
    let mut result = vec![Descriptor::new(path, crc32("m_IsActive"), 1, 0, 0, 0)];
    for component in components {
        let (class, ty, script) = {
            let w = e.world()?;
            let obj = w.obj(component)?;
            (
                obj.class,
                obj.ty.clone(),
                matches!(obj.kind, Kind::Script(_)),
            )
        };
        let mut rows = Vec::new();
        if class == 4 || class == 224 {
            for group in 1..=3 {
                result.push(Descriptor::new(path, group, 4, 0, 0, 0))
            }
            if class == 4 {
                continue;
            }
            rows.extend(slots::RECT.iter().map(|name| ((*name).into(), false)));
        } else if script {
            for field in vm.instance_fields(&ty)? {
                let meta = vm.assembly(field.assembly)?.field(field.token)?;
                if meta.flags & 7 != 6 || meta.flags & 0xb0 != 0 {
                    continue;
                }
                let name = meta.name.clone();
                let field_ty = vm.field_type(&field)?;
                rows.push((name, !vm.value_type_handle(&field_ty)?));
            }
        } else {
            for (k, p) in slots::properties(e, vm, component, class)? {
                names(k, &p.initial(), &mut rows, 0)
            }
            props::with_fields(e, component, |f, _| {
                for (name, v) in &f.0 {
                    if !matches!(
                        name.as_str(),
                        "m_ObjectHideFlags"
                            | "m_GameObject"
                            | "m_Script"
                            | "m_CorrespondingSourceObject"
                            | "m_PrefabInstance"
                            | "m_PrefabAsset"
                    ) {
                        names(name, v, &mut rows, 0);
                    }
                }
            })?;
        }
        if e.derives(vm, &ty, "UnityEngine.Behaviour")? {
            rows.push(("m_Enabled".into(), false))
        }
        let mut seen = HashSet::new();
        for (name, reference) in rows {
            if seen.insert(name.clone())
                && let Some(d) = descriptor(e, vm, component, path, &name, reference)?
            {
                result.push(d)
            }
        }
    }
    array(e, vm, result)
}
