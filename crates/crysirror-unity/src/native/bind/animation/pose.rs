// SPDX-License-Identifier: MPL-2.0
//! Resolve clip-relative binding paths in the live hierarchy and apply
//! sampled properties before LateUpdate and the canvas rebuild.
use super::slots;
use crate::animator::{Binding, crc32};
use crate::native::{Engine, R, world::World};
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::{HashMap, HashSet};

pub(super) fn targets(w: &World, root: i32) -> R<HashMap<u32, i32>> {
    let mut out = HashMap::new();
    let mut stack = vec![(root, String::new())];
    let mut seen = HashSet::new();
    while let Some((go, path)) = stack.pop() {
        if !seen.insert(go) {
            continue;
        }
        out.entry(crc32(&path)).or_insert(go);
        let tr = w.tr(w.transform_of(go)?)?;
        for &child in tr.children.iter().rev() {
            let go = w.tr(child)?.go;
            let name = &w.obj(go)?.name;
            let path = if path.is_empty() {
                name.clone()
            } else {
                format!("{path}/{name}")
            };
            stack.push((go, path));
        }
    }
    Ok(out)
}

/// Read the live rest pose before a Timeline graph writes an animated channel.
pub(super) fn rest(
    e: &Engine,
    vm: &mut Runtime,
    root: i32,
    types: &[String],
    bindings: &[(Binding, usize)],
) -> R<Vec<Option<f32>>> {
    let mut bound = slots::Root::open(e, root)?;
    let mut values = Vec::with_capacity(bindings.len());
    for (b, k) in bindings {
        let Some(go) = bound.target(b.path)? else {
            values.push(None);
            continue;
        };
        values.push(match (b.class_id, b.attribute) {
            (4, 1..=3) => {
                let w = e.world()?;
                let tr = w.transform_of(go)?;
                Some(match b.attribute {
                    1 => w.local_position(tr)?[*k],
                    2 => w.tr(tr)?.rotation.to_array()[*k],
                    _ => w.tr(tr)?.scale[*k],
                })
            }
            // Muscles and controller parameters are not hierarchy properties.
            (95, _) => None,
            _ => bound.read(vm, go, b, script_name(b, types))?,
        });
    }
    Ok(values)
}

/// The script class a binding names; unnamed bindings match by field.
fn script_name<'a>(b: &Binding, types: &'a [String]) -> Option<&'a str> {
    b.script.path_id.checked_sub(1).and_then(|i| types.get(i as usize)).map(String::as_str)
}

pub(super) fn apply(
    e: &Engine,
    vm: &mut Runtime,
    root: i32,
    script_types: &[String],
    values: &[(Binding, usize, f32)],
) -> R<()> {
    if values.is_empty() {
        return Ok(());
    }
    let mut bound = slots::Root::open(e, root)?;
    let mut changed = Vec::new();
    for (b, channel, value) in values {
        let Some(go) = bound.target(b.path)? else {
            continue;
        };
        if b.class_id == 4 && matches!(b.attribute, 1..=3) {
            let mut w = e.world()?;
            let id = w.transform_of(go)?;
            match b.attribute {
                1 => {
                    let mut p = w.local_position(id)?;
                    p[*channel] = *value;
                    w.set_local_position(id, p)?;
                }
                2 => {
                    let rotation = &mut w.tr_mut(id)?.rotation;
                    let mut q = rotation.to_array();
                    q[*channel] = *value;
                    *rotation = glam::Quat::from_array(q);
                }
                3 => w.tr_mut(id)?.scale[*channel] = *value,
                _ => unreachable!(),
            }
            w.mark_animated(id, 1 << (b.attribute - 1));
            continue;
        }
        if b.class_id == 95 {
            e.warn("humanoid (muscle) curves are not applied to this hierarchy");
            continue;
        }
        if let Some(id) = bound.write(vm, go, b, script_name(b, script_types), *value)?
            && !changed.contains(&id)
        {
            changed.push(id);
        }
    }
    drop(bound);
    slots::notify(e, vm, changed)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn verify_raycast_target(e: &Engine, vm: &mut Runtime) -> anyhow::Result<()> {
    let image = e.managed_type(vm, "UnityEngine.UI.Image")?;
    let graphic = e.managed_type(vm, "UnityEngine.UI.Graphic")?;
    let go = crate::native::bind::core::create_game_object(e, vm, None, "animated", false)?;
    let id = crate::native::bind::core::add_component(e, vm, go, &image)?;
    let wrapper = e.world()?.wrapper(id)?;
    let getter = vm.find_method(
        graphic.assembly,
        "UnityEngine.UI.Graphic",
        "get_raycastTarget",
        0,
    )?;
    let binding = Binding {
        path: 0,
        attribute: 4228073214,
        class_id: 114,
        script: crate::PPtr {
            file_id: 0,
            path_id: 1,
        },
        pptr: false,
        custom: 24,
        curves: 1,
    };
    assert_eq!(binding.attribute, crc32("m_RaycastTarget"));
    let types = vec!["UnityEngine.UI.Image".to_owned()];
    let original = rest(e, vm, go, &types, &[(binding.clone(), 0)])?[0].unwrap();
    let read = |vm: &mut Runtime| -> anyhow::Result<i32> {
        Ok(vm
            .invoke(getter.clone(), std::slice::from_ref(&wrapper))?
            .unwrap()
            .as_i32()?)
    };
    for n in [0., 1., 1., original] {
        apply(e, vm, go, &types, &[(binding.clone(), 0, n)])?;
        assert_eq!(read(vm)?, n as i32);
        assert_eq!(rest(e, vm, go, &types, &[(binding.clone(), 0)])?, [Some(n)]);
    }
    let other = vec!["UnityEngine.UI.RawImage".to_string()];
    apply(e, vm, go, &other, &[(binding, 0, 1. - original)])?;
    assert_eq!(read(vm)?, original as i32);
    Ok(())
}
