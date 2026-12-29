// SPDX-License-Identifier: MPL-2.0
//! SortingGroup hierarchy. The outer group competes as a single object;
//! renderer-local sort keys only break ties inside their common parent.
use super::{misc_core, on, props};
use crate::native::{
    Engine, R, Shared,
    world::{Kind, World},
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Vec3};
const CLASS: i32 = 210;
const INVALID: i32 = 0xfffff;
pub(super) const SG: &str = "UnityEngine.Rendering.SortingGroup";
#[derive(Clone, Copy, Debug)]
pub(crate) struct Key(pub i32, pub i32, pub f32, pub i32);
pub(crate) fn compare(a: &[Key], b: &[Key]) -> std::cmp::Ordering {
    for (l, r) in a.iter().zip(b) {
        let cmp =
            l.0.cmp(&r.0)
                .then(l.1.cmp(&r.1))
                .then(r.2.total_cmp(&l.2))
                .then(l.3.cmp(&r.3));
        if !cmp.is_eq() {
            return cmp;
        }
    }
    a.len().cmp(&b.len())
}
fn enabled(w: &World, id: i32) -> bool {
    w.objects.get(&id).is_some_and(|o|matches!(&o.kind,Kind::Component(c) if o.class==CLASS&&c.enabled&&w.active_in_hierarchy(c.go)))
}
fn index(w: &World, id: i32) -> i32 {
    w.component_ids(CLASS)
        .iter()
        .copied()
        .filter(|&i| enabled(w, i))
        .position(|i| i == id)
        .map_or(INVALID, |n| n as i32)
}
/// The group whose id is `index`, as `Renderer.sortingGroupID` reports it.
pub(super) fn group_at(w: &World, index: i32) -> Option<i32> {
    let index = usize::try_from(index).ok()?;
    w.component_ids(CLASS).iter().copied().filter(|&i| enabled(w, i)).nth(index)
}
fn chain(w: &World, mut tr: Option<i32>) -> R<Vec<(i32, i32)>> {
    let mut path = Vec::new();
    if w.component_ids(CLASS).is_empty() {
        return Ok(path);
    }
    while let Some(t) = tr {
        let node = w.tr(t)?;
        if let Some(&id) = w.go(node.go)?.components.iter().find(|&&i| enabled(w, i)) {
            path.push((id, t));
            // Since 2022.1 a group can ignore the groups above it.
            if matches!(&w.obj(id)?.kind, Kind::Component(c) if c.fields.bool("m_SortAtRoot").unwrap_or(false)) {
                break;
            }
        }
        tr = node.parent;
    }
    path.reverse();
    Ok(path)
}
/// Transparency sort distance of a camera: larger values draw first.
pub(crate) struct Depth {
    view: Mat4,
    axis: Option<Vec3>,
}

impl Depth {
    /// The camera's own sort settings, or the project's when it has none.
    pub(crate) fn of(e: &Engine, camera: &crate::managed::Fields, view: Mat4) -> R<Self> {
        const CUSTOM_AXIS: i32 = 3;
        let mode = |f: &crate::managed::Fields, name: &str| props::num(props::field(f, name)).unwrap_or(0.0) as i32;
        let axis = |f: &crate::managed::Fields, name: &str| {
            props::floats(props::field(f, name), 3).map_or(Vec3::Z, |v| Vec3::new(v[0], v[1], v[2]))
        };
        let axis = match mode(camera, "crysirror.transparencySortMode") {
            CUSTOM_AXIS => Some(axis(camera, "crysirror.transparencySortAxis")),
            0 => {
                let settings = super::auto::static_fields(e, "UnityEngine.Rendering.GraphicsSettings")?.0;
                (mode(&settings, "m_TransparencySortMode") == CUSTOM_AXIS).then(|| axis(&settings, "m_TransparencySortAxis"))
            }
            _ => None,
        };
        Ok(Self { view, axis })
    }
    pub(crate) fn at(&self, position: Vec3) -> f32 {
        self.axis.map_or_else(|| -self.view.transform_point3(position).z, |axis| axis.dot(position))
    }
}

pub(crate) fn path(e: &Engine, w: &World, tr: i32, depth: &Depth, mut local: Key) -> R<Vec<Key>> {
    let mut keys = Vec::new();
    for (id, t) in chain(w, Some(tr))? {
        let Kind::Component(c) = &w.obj(id)?.kind else {
            unreachable!()
        };
        let (layer, order) = misc_core::sorting_key(e, &c.fields);
        let depth = if keys.is_empty() {
            depth.at(w.world_position(t)?)
        } else {
            0.
        };
        keys.push(Key(layer, order, depth, id))
    }
    if !keys.is_empty() {
        local.2 = 0.;
    }
    keys.push(local);
    Ok(keys)
}
/// Publish the grouping used for 2D drawing to Renderer property readers.
pub(super) fn refresh(e: &Engine) -> R<()> {
    let w = e.world()?;
    let mut groups = std::collections::BTreeMap::<i32, Vec<((i32, i32), i32)>>::new();
    for &id in &w.order {
        let Some(o) = w.objects.get(&id) else {
            continue;
        };
        if !matches!(
            o.class,
            23 | 96 | 120 | 137 | 199 | 212 | super::sprite_shape::CLASS | super::tilemap::CLASS_RENDERER
        ) {
            continue;
        }
        let Kind::Component(c) = &o.kind else {
            continue;
        };
        let tr = w.transform_of(c.go)?;
        let parent = chain(&w, Some(tr))?
            .last()
            .map_or(INVALID, |(p, _)| index(&w, *p));
        groups
            .entry(parent)
            .or_default()
            .push((misc_core::sorting_key(e, &c.fields), id));
    }
    drop(w);
    for (group, mut list) in groups {
        list.sort_unstable();
        for (rank, (_, id)) in list.into_iter().enumerate() {
            super::props::update_fields(e, id, |f| {
                super::props::set_field(
                    f,
                    "m_SortingGroupID",
                    crate::managed::Value::Int(group.into()),
                );
                super::props::set_field(
                    f,
                    "m_SortingGroupOrder",
                    crate::managed::Value::Int(if group == INVALID { 0 } else { rank as i64 }),
                );
            })?;
        }
    }
    Ok(())
}
// Player stores two signed shorts. Normalize their sign bits so that
// unsigned comparisons sort both fields in signed order.
fn packed_key(layer: i32, order: i32) -> u32 {
    ((layer as u32) << 16 | u32::from(order as u16)) ^ 0x8000_8000
}

#[cfg(test)]
mod tests;

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.since(2022, 3) {
        on(vm, e, SG, &["set_sortingOrder"], 1, false, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let order = a[1].as_i32()? as i16;
            props::update_fields(e, id, |f| {
                props::set_field(f, "m_SortingOrder", crate::managed::Value::Int(order.into()))
            })?;
            Ok(None)
        });
        for (member, packed) in [("get_sortingOrder", false), ("get_sortingKey", true)] {
            on(vm, e, SG, &[member], 0, false, move |e, _, a| {
                let id = e.world()?.id(&a[0])?;
                let (layer, order) = props::with_fields(e, id, |f, _| misc_core::sorting_key(e, f))?;
                Ok(Some(Value::I32(if packed {
                    packed_key(layer, order) as i32
                } else {
                    order as i16 as i32
                })))
            });
        }
    }
    if e.since(6000, 3) {
        on(vm, e, SG, &["get_sort3DAs2D"], 0, false, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let flag = props::with_fields(e, id, |f, _| f.bool("m_Sort3DAs2D").unwrap_or(false))?;
            Ok(Some(Value::I32(i32::from(flag))))
        });
    }
    for (member, what) in [
        ("get_index", 0),
        ("get_sortingGroupID", 1),
        ("get_sortingGroupOrder", 2),
    ] {
        on(vm, e, SG, &[member], 0, false, move |e, _, a| {
            let w = e.world()?;
            let id = w.id(&a[0])?;
            let tr = w.transform_of(w.owner(id)?)?;
            let parent = chain(&w, w.tr(tr)?.parent)?.last().copied();
            let n = match what {
                0 => index(&w, id),
                1 => parent.map_or(INVALID, |(p, _)| index(&w, p)),
                _ => {
                    let mut siblings = vec![];
                    for &other in w.component_ids(CLASS) {
                        if !enabled(&w, other) {
                            continue;
                        }
                        let t = w.transform_of(w.owner(other)?)?;
                        if chain(&w, w.tr(t)?.parent)?.last().copied() == parent
                            && let Kind::Component(c) = &w.obj(other)?.kind
                        {
                            siblings.push((misc_core::sorting_key(e, &c.fields), other));
                        }
                    }
                    siblings.sort_unstable();
                    siblings
                        .iter()
                        .position(|p| p.1 == id)
                        .map_or(-1, |i| i as i32)
                }
            };
            Ok(Some(Value::I32(n)))
        });
    }
}
#[test]
fn parent_priority_precedes_child_order() {
    let mut items = [
        vec![Key(0, 1, 2., 9), Key(0, -50, 0., 3)],
        vec![Key(0, 0, 1., 7), Key(0, 25, 0., 2)],
        vec![Key(0, 0, 1., 7), Key(0, -10, 0., 1)],
        vec![Key(0, 1, 3., 5)],
    ];
    items.sort_by(|a, b| compare(a, b));
    assert_eq!(items.map(|v| v.last().unwrap().3), [1, 2, 5, 3]);
}
