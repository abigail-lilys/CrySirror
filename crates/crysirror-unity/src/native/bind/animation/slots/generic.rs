// SPDX-License-Identifier: MPL-2.0
//! GenericBindingUtility. BoundProperty identifies one resolved scene slot in
//! this player. Never retain a NativeArray address or a borrow over a callback.
use super::{Root, Slot, notify, object, place, reference};
use crate::managed;
use crate::native::{
    Engine, R, Shared,
    bind::{entity_ids, on, props},
    host, lock,
};
use crysirror_dotnet::clr::{Runtime, Value};
use std::sync::Arc;

mod descriptors;
#[cfg(test)]
mod tests;

const API: &str = "UnityEngine.Animations.GenericBindingUtility";
const BINDING: &str = "UnityEngine.Animations.GenericBinding";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Channel {
    Float,
    Discrete,
    Entity,
}

struct Target {
    slot: Slot,
    channel: Channel,
}

#[derive(Default)]
pub(crate) struct BoundProperties {
    entries: Vec<(u32, Option<Arc<Target>>)>,
    free: Vec<usize>,
    scripts: std::collections::HashMap<i32, String>,
}

impl BoundProperties {
    fn add(&mut self, target: Target) -> [u8; 8] {
        let index = self.free.pop().unwrap_or_else(|| {
            self.entries.push((0, None));
            self.entries.len() - 1
        });
        let (version, live) = &mut self.entries[index];
        *version += 1;
        *live = Some(Arc::new(target));
        let mut bytes = [0; 8];
        bytes[..4].copy_from_slice(&(index as u32).to_le_bytes());
        bytes[4..].copy_from_slice(&version.to_le_bytes());
        bytes
    }

    fn get(&self, (i, v): (usize, u32)) -> R<Arc<Target>> {
        self.entries
            .get(i)
            .filter(|(ver, _)| *ver == v)
            .and_then(|(_, t)| t.clone())
            .ok_or_else(|| host("invalid or unbound BoundProperty"))
    }

    fn remove(&mut self, (i, v): (usize, u32)) {
        if let Some((version, slot)) = self.entries.get_mut(i)
            && *version == v
            && slot.take().is_some()
            && v < u32::MAX
        {
            self.free.push(i);
        }
    }
}

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}

fn count(v: &Value) -> R<usize> {
    usize::try_from(v.as_i32()?)
        .ok()
        .filter(|&n| n <= crate::MAX_OBJECTS)
        .ok_or_else(|| host("invalid animation buffer size"))
}

fn range(vm: &Runtime, ptr: &Value, n: usize, stride: usize) -> R<usize> {
    let at = ptr.as_native_int()? as usize;
    if n != 0 {
        vm.check_guest_range(
            at,
            n.checked_mul(stride)
                .ok_or_else(|| host("animation buffer overflow"))?,
        )?;
    }
    Ok(at)
}

fn handles(vm: &mut Runtime, a: &[Value]) -> R<Vec<(usize, u32)>> {
    let n = count(&a[1])?;
    if n == 0 {
        return Ok(Vec::new());
    }
    let at = range(vm, &a[0], n, 8)?;
    Ok(vm
        .read_native(at, 8 * n)?
        .chunks_exact(8)
        .map(|bytes| (word(bytes) as usize, word(&bytes[4..])))
        .collect())
}

fn bind(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let root = e.world()?.id(&a[0])?;
    let n = count(&a[2])?;
    if n == 0 {
        return Ok(None);
    }
    let layout = descriptors::Layout::new(e, vm)?;
    let at = range(vm, &a[1], n, layout.size)?;
    let bytes = vm.read_native(at, n * layout.size)?;
    let targets = {
        let w = e.world()?;
        super::super::pose::targets(&w, root)?
    };
    let mut groups: [Vec<Target>; 3] = Default::default();
    for record in bytes.chunks_exact(layout.size) {
        let descriptor = layout.parse(record)?;
        if descriptor.binding.class_id == 4 {
            continue;
        }
        let target = descriptor.resolve(e, vm, &targets)?;
        let group = match target.channel {
            Channel::Float => 0,
            Channel::Discrete => 1,
            Channel::Entity if a.len() == 5 => 1,
            Channel::Entity => 2,
        };
        groups[group].push(target);
    }
    let mut addresses = [0; 3];
    for (i, ptr) in a[3..].iter().enumerate() {
        addresses[i] = range(vm, ptr, groups[i].len(), 8)?;
    }
    let mut registry = lock(&e.bound_properties, "bound properties")?;
    let mut created = Vec::new();
    for (addr, group) in addresses.into_iter().zip(groups) {
        if group.is_empty() {
            continue;
        }
        let mut buf = Vec::with_capacity(group.len() * 8);
        for t in group {
            let token = registry.add(t);
            created.push((word(&token) as usize, word(&token[4..])));
            buf.extend_from_slice(&token);
        }
        if let Err(error) = vm.write_native(addr, &buf) {
            for handle in created {
                registry.remove(handle);
            }
            return Err(error);
        }
    }
    Ok(None)
}

// Discrete values must never be rounded through the floating-point curve
// sampler. Entity channels use player ids, not animation object-table indices.
impl Target {
    fn get(&self, e: &Engine, vm: &mut Runtime) -> R<u32> {
        match self.channel {
            Channel::Discrete => match &self.slot {
                Slot::Field { id, path } => {
                    props::with_fields(e, *id, |f, _| match props::field(f, path) {
                        Some(managed::Value::Int(n)) => Ok(*n as u32),
                        Some(managed::Value::Bool(b)) => Ok(*b as u32),
                        _ => Err(host("bound property is not an integer")),
                    })?
                }
                Slot::Script { id, steps, .. } => {
                    let at =
                        place(e, vm, *id, steps)?.ok_or_else(|| host("missing script field"))?;
                    Ok(vm.read_byref(&at)?.as_i32()? as u32)
                }
                Slot::Active(_) | Slot::Enabled(_) => Ok(self.read(e, vm)? as u32),
                _ => Err(host("invalid discrete property")),
            },
            Channel::Entity => {
                let key = self.read(e, vm)?;
                let v = object(e, vm, key)?;
                let w = e.world()?;
                Ok(w.try_id(&v)
                    .map(|id| w.instance_id(id))
                    .transpose()?
                    .unwrap_or(0) as u32)
            }
            Channel::Float => Ok(self.read(e, vm)?.to_bits()),
        }
    }

    fn read(&self, e: &Engine, vm: &mut Runtime) -> R<f32> {
        Root::read_slot(e, vm, self.slot.clone(), self.channel == Channel::Entity)?
            .ok_or_else(|| host("bound property no longer readable"))
    }

    fn set(&self, e: &Engine, vm: &mut Runtime, bits: u32) -> R<Option<i32>> {
        let value = match self.channel {
            Channel::Float => f32::from_bits(bits),
            Channel::Entity => {
                if bits == 0 {
                    -1.
                } else {
                    let generation = e
                        .world()?
                        .generation_from_instance_id(bits as i32)
                        .ok_or_else(|| host("unknown bound object instance"))?;
                    reference(e, generation)?
                }
            }
            Channel::Discrete => match &self.slot {
                Slot::Field { id, path } => {
                    let new = props::with_fields(e, *id, |f, _| match props::field(f, path) {
                        Some(managed::Value::Int(_)) => {
                            Ok(managed::Value::Int(i64::from(bits as i32)))
                        }
                        Some(managed::Value::Bool(_)) => Ok(managed::Value::Bool(bits != 0)),
                        _ => Err(host("invalid integer field")),
                    })??;
                    props::update_fields(e, *id, |f| props::set_field(f, path, new))?;
                    return Ok(None);
                }
                Slot::Script { id, steps, boolean } => {
                    let at =
                        place(e, vm, *id, steps)?.ok_or_else(|| host("missing script field"))?;
                    let next = Value::I32(if *boolean {
                        i32::from(bits != 0)
                    } else {
                        bits as i32
                    });
                    if vm.read_byref(&at)? == next {
                        return Ok(None);
                    }
                    vm.write_byref(&at, next)?;
                    return Ok(Some(*id));
                }
                Slot::Active(_) | Slot::Enabled(_) => f32::from(u8::from(bits != 0)),
                _ => return Err(host("invalid discrete property")),
            },
        };
        Root::write_slot(
            e,
            vm,
            self.slot.clone(),
            self.channel == Channel::Entity,
            value,
        )
    }
}

fn transfer(
    e: &Engine,
    vm: &mut Runtime,
    a: &[Value],
    kind: Channel,
    set: bool,
) -> R<Option<Value>> {
    let keys = handles(vm, a)?;
    let n = keys.len();
    let values = count(a.last().unwrap())?;
    let stride = if kind == Channel::Entity {
        entity_ids::stride(e, vm)?
    } else {
        4
    };
    if !matches!(stride, 4 | 8) {
        return Err(host("unsupported animation value stride"));
    }
    let ptr = range(vm, &a[a.len() - 2], values, stride)?;
    let indices: Vec<usize> = if a.len() == 6 {
        if count(&a[3])? != n {
            return Err(host("bound property and index counts differ"));
        }
        if n == 0 {
            return Ok(None);
        }
        let addr = range(vm, &a[2], n, 4)?;
        vm.read_native(addr, 4 * n)?
            .chunks_exact(4)
            .map(|b| word(b) as usize)
            .collect()
    } else {
        if n != values {
            return Err(host("bound property and value counts differ"));
        }
        (0..n).collect()
    };
    if indices.iter().any(|&i| i >= values) {
        return Err(host("animation property index out of range"));
    }
    if n == 0 {
        return Ok(None);
    }
    let old_objects = kind == Channel::Discrete
        && e.managed_type_if_loaded(vm, "UnityEngine.EntityId")?
            .is_none();
    let targets = {
        let state = lock(&e.bound_properties, "bound properties")?;
        keys.into_iter()
            .map(|key| state.get(key))
            .collect::<R<Vec<_>>>()?
    };
    for t in &targets {
        if t.channel != kind && !(old_objects && t.channel == Channel::Entity) {
            return Err(host("wrong BoundProperty value channel"));
        }
        if let Some(id) = t.slot.object() {
            e.world()?.obj(id)?;
        }
    }
    let mut bytes = vm.read_native(ptr, values * stride)?;
    let mut changed = Vec::new();
    for (target, index) in targets.iter().zip(indices) {
        let dst = &mut bytes[stride * index..][..stride];
        if set {
            if stride == 8 && word(&dst[4..]) != 0 {
                return Err(host("unrecognized high EntityId bits"));
            }
            if let Some(id) = target.set(e, vm, word(dst))?
                && !changed.contains(&id)
            {
                changed.push(id)
            }
        } else {
            dst.fill(0);
            dst[..4].copy_from_slice(&target.get(e, vm)?.to_le_bytes());
        }
    }
    if !set {
        vm.write_native(ptr, &bytes)?;
    }
    notify(e, vm, changed)?;
    Ok(None)
}

pub(in crate::native::bind::animation) fn install(vm: &mut Runtime, e: &Shared) {
    if !matches!(e.managed_type_if_loaded(vm, API), Ok(Some(_))) {
        return;
    }
    on(
        vm,
        e,
        API,
        &["GetCurveBindings"],
        1,
        true,
        descriptors::curves,
    );
    on(
        vm,
        e,
        API,
        &["GetAnimatableBindings"],
        2,
        true,
        descriptors::enumerate,
    );
    on(
        vm,
        e,
        API,
        &["CreateGenericBindingForComponent"],
        5,
        true,
        descriptors::create,
    );
    on(
        vm,
        e,
        API,
        &["CreateGenericBindingForGameObject"],
        4,
        true,
        descriptors::create,
    );
    let separate = matches!(
        e.managed_type_if_loaded(vm, "UnityEngine.EntityId"),
        Ok(Some(_))
    );
    on(
        vm,
        e,
        API,
        &["Internal_BindProperties"],
        if separate { 6 } else { 5 },
        true,
        bind,
    );
    on(
        vm,
        e,
        API,
        &["Internal_UnbindProperties"],
        2,
        true,
        |e, vm, a| {
            let keys = handles(vm, a)?;
            let mut registry = lock(&e.bound_properties, "bound properties")?;
            for key in keys {
                registry.remove(key);
            }
            Ok(None)
        },
    );
    for (suffix, channel) in [
        ("Float", Channel::Float),
        ("Discrete", Channel::Discrete),
        ("EntityId", Channel::Entity),
    ] {
        if !separate && channel == Channel::Entity {
            continue;
        }
        for (prefix, set) in [("Set", true), ("Get", false)] {
            for (mode, n) in [("", 4), ("Scatter", 6)] {
                let name = format!("{prefix}{mode}{suffix}Values");
                on(vm, e, API, &[&name], n, true, move |e, vm, a| {
                    transfer(e, vm, a, channel, set)
                })
            }
        }
    }
}
