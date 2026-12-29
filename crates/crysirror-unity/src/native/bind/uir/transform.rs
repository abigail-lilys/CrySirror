// SPDX-License-Identifier: MPL-2.0
//! `NativeTransformUtils` of 6000.5 and later: world transforms, bounding
//! boxes and picking over the element records of the shared layout manager.
//! Elements promoted out of their parent by a z-index are picked in document
//! order.
use super::{
    layout::{self, Component, Offsets, f32_at, i32_at},
    uir,
};
use crate::native::{
    Engine, R, Shared,
    bind::{extras::put_fields, on, physics::member},
    host,
    math::bool_arg,
};
use crysirror_dotnet::clr::{Runtime, Value};
use crysirror_flex as flex;
use glam::{Mat4, Quat, Vec2, Vec3};
use std::sync::Arc;

const OWNER: &str = "UnityEngine.UIElements.NativeTransformUtils";
const BUFFER: &str = "UnityEngine.UIElements.Unmanaged.UnmanagedHandleBuffer";

/// Component indices of an element.
const NODE: usize = 0;
const COMPUTED: usize = 1;
const STYLE: usize = 3;
const TRANSFORM: usize = 4;

/// `VisualElementTransformFlags`.
mod flag {
    pub const WORLD_DIRTY: i32 = 1;
    pub const INVERSE_DIRTY: i32 = 2;
    pub const BOX_DIRTY: i32 = 4;
    pub const WORLD_BOX_DIRTY: i32 = 8;
    pub const DISABLE_CLIPPING: i32 = 0x200;
    pub const DISPLAYED: i32 = 0x400;
    pub const PICKING_IGNORE: i32 = 0x1000;
    pub const USES_CONTAINS_POINT: i32 = 0x2000;
    pub const PROMOTED: i32 = 0x8000;
    pub const SINGULAR: i32 = 0x10000;
}

/// The stores the managed side handed over, and the records in them.
pub(super) struct Shared6 {
    nodes: usize,
    panels: usize,
    /// The configuration of elements without a panel.
    default_panel: i32,
    parent: usize,
    /// Style group pointers in the computed style.
    transform_group: usize,
    inherited_group: usize,
    visibility: usize,
    overflow: usize,
    display: usize,
    /// Scale, rotation, translation and origin in the transform group.
    parts: [usize; 4],
    group_size: usize,
    world: usize,
    bounds: usize,
    flags: usize,
    has_singular: bool,
}

/// Handles handed to managed code through a contiguous span.
#[derive(Default)]
pub(super) struct Handles {
    address: usize,
    count: usize,
    capacity: usize,
}

struct Walk<'a> {
    e: &'a Engine,
    o: Arc<Offsets>,
    s: Arc<Shared6>,
    parts: [Component; 5],
    panels: Component,
}

struct Element {
    index: i32,
    node: Vec<u8>,
    /// Left, top, width, height.
    layout: [f32; 4],
    flags: i32,
    flags_at: usize,
    /// The matrix into the parent's space.
    local: Mat4,
}

fn init(e: &Engine, vm: &mut Runtime, manager: usize) -> R<()> {
    let mut at = |ty: &str, name: &str| -> R<usize> {
        let handle = e.managed_type(vm, &format!("UnityEngine.UIElements.{ty}"))?;
        layout::offset(vm, &handle, name)?.ok_or_else(|| host(format!("UI element record {ty}.{name}")))
    };
    const MANAGER: &str = "NativeTransformUtils/Manager";
    let data = at("Unmanaged.UnmanagedDataStore", "m_Data")?;
    let (nodes, panels, default_panel) = (at(MANAGER, "m_Nodes")? + data, at(MANAGER, "m_Panels")? + data, at(MANAGER, "m_DefaultPanelHandle")?);
    let mut s = Shared6 {
        nodes: 0,
        panels: 0,
        default_panel: 0,
        parent: at("Layout.LayoutNodeData", "Parent")?,
        transform_group: at("ComputedStyle", "transformData")?,
        inherited_group: at("ComputedStyle", "inheritedData")?,
        visibility: at("InheritedData", "visibility")?,
        overflow: at("LayoutData", "Overflow")?,
        display: at("LayoutData", "Display")?,
        parts: [at("TransformData", "scale")?, at("TransformData", "rotate")?, at("TransformData", "translate")?, at("TransformData", "transformOrigin")?],
        group_size: 0,
        world: at("VisualElementTransformData", "WorldTransform")?,
        bounds: at("VisualElementTransformData", "BoundingBox")?,
        flags: at("VisualElementTransformData", "Flags")?,
        has_singular: e.since(6000, 7),
    };
    let group = e.managed_type(vm, "UnityEngine.UIElements.TransformData")?;
    s.group_size = vm.unmanaged_size(&group)?.ok_or_else(|| host("UI transform style layout"))?;
    s.nodes = layout::pointer(vm, manager + nodes)?;
    s.panels = layout::pointer(vm, manager + panels)?;
    s.default_panel = i32_at(&vm.read_native(manager + default_panel, 4)?, 0);
    uir(e)?.elements = Some(Arc::new(s));
    Ok(())
}

/// A length against the element's size; anything unset is `other`.
fn resolve(length: flex::Value, size: f32, other: f32) -> f32 {
    let v = match length.unit {
        flex::Unit::Point => length.value,
        flex::Unit::Percent => size * length.value / 100.,
        _ => other,
    };
    if v.is_nan() { 0. } else { v }
}

/// The matrix of a style's transform group: `Scale` {vector}, `Rotate`
/// {angle, unit, axis}, `Translate` {x, y, z}, `TransformOrigin` {x, y, z}.
fn local_matrix(group: &[u8], [scale, rotate, translate, origin]: [usize; 4], [x, y, w, h]: [f32; 4], o: &Offsets) -> Mat4 {
    let number = |at: usize| {
        let v = f32_at(group, at);
        if v.is_nan() { 0. } else { v }
    };
    let vector = |at: usize| Vec3::new(f32_at(group, at), f32_at(group, at + 4), f32_at(group, at + 8));
    let position = Vec3::new(x + resolve(layout::value(group, translate, o), w, 0.), y + resolve(layout::value(group, translate + 8, o), h, 0.), number(translate + 16));
    let scale = vector(scale);
    let degrees = f32_at(group, rotate)
        * match i32_at(group, rotate + 4) {
            0 => 1.,
            1 => 0.9,
            2 => 180. / std::f32::consts::PI,
            3 => 360.,
            _ => 0.,
        };
    if degrees == 0. && scale == Vec3::ONE {
        return Mat4::from_translation(position);
    }
    let origin = Vec3::new(resolve(layout::value(group, origin, o), w, w / 2.), resolve(layout::value(group, origin + 8, o), h, h / 2.), number(origin + 16));
    let axis = vector(rotate + 8).normalize_or_zero();
    let rotation = if axis == Vec3::ZERO { Quat::IDENTITY } else { Quat::from_axis_angle(axis, degrees.to_radians()) };
    Mat4::from_scale_rotation_translation(scale, rotation, position + origin) * Mat4::from_translation(-origin)
}

/// The axis-aligned rectangle around a transformed one: min and max.
fn around(m: &Mat4, [l, t, r, b]: [f32; 4]) -> [f32; 4] {
    let mut out = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for corner in [(l, t), (r, t), (r, b), (l, b)] {
        let p = m.transform_point3(Vec3::new(corner.0, corner.1, 0.));
        out = [out[0].min(p.x), out[1].min(p.y), out[2].max(p.x), out[3].max(p.y)];
    }
    out
}

impl<'a> Walk<'a> {
    fn new(e: &'a Engine, vm: &mut Runtime) -> R<Self> {
        let s = uir(e)?.elements.clone().ok_or_else(|| host("the UI element stores are not set"))?;
        let o = layout::offsets(e, vm)?;
        let mut part = |i| Component::read(vm, &o, s.nodes, i);
        let parts = [part(0)?, part(1)?, part(2)?, part(3)?, part(4)?];
        let panels = Component::read(vm, &o, s.panels, 1)?;
        Ok(Self { e, o, s, parts, panels })
    }

    fn group(&self, vm: &mut Runtime, index: i32, at: usize, range: std::ops::Range<usize>) -> R<Vec<u8>> {
        let group = self.parts[STYLE].at(vm, index)? + at;
        let group = layout::pointer(vm, group)?;
        if group == 0 {
            return Err(host("UI element without a style"));
        }
        vm.read_native(group + layout::SHARED_HEADER + range.start, range.len())
    }

    fn element(&self, vm: &mut Runtime, index: i32) -> R<Element> {
        let node = self.parts[NODE].get(vm, index)?;
        let layout = self.o.rect(&self.parts[COMPUTED].get(vm, index)?);
        let flags_at = self.parts[TRANSFORM].at(vm, index)? + self.s.flags;
        let flags = i32_at(&vm.read_native(flags_at, 4)?, 0);
        let group = self.group(vm, index, self.s.transform_group, 0..self.s.group_size)?;
        let local = local_matrix(&group, self.s.parts, layout, &self.o);
        Ok(Element { index, node, layout, flags, flags_at, local })
    }

    fn children(&self, vm: &mut Runtime, element: &Element) -> R<Vec<[i32; 2]>> {
        self.o.children(vm, &self.parts[NODE], &element.node)
    }

    fn set_flags(&self, vm: &mut Runtime, element: &mut Element, clear: i32, set: i32) -> R<()> {
        element.flags = element.flags & !clear | set;
        vm.write_native(element.flags_at, &element.flags.to_le_bytes())
            .map_err(Into::into)
    }

    fn world(&self, vm: &mut Runtime, index: i32) -> R<Mat4> {
        let at = self.parts[TRANSFORM].at(vm, index)? + self.s.world;
        let raw = vm.read_native(at, 64)?;
        Ok(Mat4::from_cols_array(&std::array::from_fn(|i| f32_at(&raw, 4 * i))))
    }

    /// Recompute one world transform, its dirty ancestors first.
    fn update(&self, vm: &mut Runtime, index: i32) -> R<Mat4> {
        let mut chain = vec![self.element(vm, index)?];
        let mut world = loop {
            let node = &chain.last().unwrap().node;
            let parent = [i32_at(node, self.s.parent), i32_at(node, self.s.parent + 4)];
            if parent[1] == 0 {
                break Mat4::IDENTITY;
            }
            let flags_at = self.parts[TRANSFORM].at(vm, parent[0])? + self.s.flags;
            if i32_at(&vm.read_native(flags_at, 4)?, 0) & flag::WORLD_DIRTY == 0 {
                break self.world(vm, parent[0])?;
            }
            chain.push(self.element(vm, parent[0])?);
        };
        for mut element in chain.into_iter().rev() {
            world *= element.local;
            self.publish(vm, &mut element, &world)?;
        }
        Ok(world)
    }

    fn publish(&self, vm: &mut Runtime, element: &mut Element, world: &Mat4) -> R<()> {
        let at = element.flags_at - self.s.flags + self.s.world;
        let bytes: Vec<u8> = world.to_cols_array().iter().flat_map(|f| f.to_le_bytes()).collect();
        vm.write_native(at, &bytes)?;
        // Transforms read while a layout runs, or outside a panel, stay dirty.
        let config = i32_at(&element.node, self.o.node.config);
        let settled = config != self.s.default_panel && i32_at(&self.panels.get(vm, config)?, 0) & 2 == 0;
        let mut set = flag::INVERSE_DIRTY | flag::WORLD_BOX_DIRTY;
        let mut clear = if settled { flag::WORLD_DIRTY } else { 0 };
        if self.s.has_singular {
            if world.determinant() == 0. { set |= flag::SINGULAR } else { clear |= flag::SINGULAR }
        }
        self.set_flags(vm, element, clear, set)
    }

    fn update_hierarchy(&self, vm: &mut Runtime, root: i32) -> R<()> {
        let element = self.element(vm, root)?;
        let world = if element.flags & flag::WORLD_DIRTY != 0 { self.update(vm, root)? } else { self.world(vm, root)? };
        let mut stack = vec![(element, world)];
        while let Some((parent, world)) = stack.pop() {
            for [child, _] in self.children(vm, &parent)? {
                let mut child = self.element(vm, child)?;
                let world = if child.flags & flag::WORLD_DIRTY != 0 {
                    let world = world * child.local;
                    self.publish(vm, &mut child, &world)?;
                    world
                } else {
                    self.world(vm, child.index)?
                };
                stack.push((child, world));
            }
        }
        Ok(())
    }

    fn count(&self, vm: &mut Runtime, root: i32) -> R<i32> {
        let (mut stack, mut count) = (vec![root], 0);
        while let Some(index) = stack.pop() {
            count += 1;
            let node = self.parts[NODE].get(vm, index)?;
            stack.extend(self.o.children(vm, &self.parts[NODE], &node)?.iter().map(|c| c[0]));
        }
        Ok(count)
    }

    fn layout_style(&self, vm: &mut Runtime, index: i32, field: usize) -> R<i32> {
        let (at, _) = self.o.shared_style.ok_or_else(|| host("UI element layout style"))?;
        Ok(i32_at(&self.group(vm, index, at, field..field + 4)?, 0))
    }

    fn clips(&self, vm: &mut Runtime, element: &Element) -> R<bool> {
        Ok(element.flags & flag::DISABLE_CLIPPING == 0 && self.layout_style(vm, element.index, self.s.overflow)? != 0)
    }

    /// The element's bounds with its visible descendants', as min and max.
    fn bounds(&self, vm: &mut Runtime, element: &mut Element) -> R<[f32; 4]> {
        let [x, y, w, h] = element.layout;
        let mut bounds = [0.; 4];
        if ![x, y, w, h].iter().any(|v| v.is_nan()) {
            bounds = [0., 0., w, h];
            if !self.clips(vm, element)? {
                for [child, _] in self.children(vm, element)? {
                    let mut child = self.element(vm, child)?;
                    if child.flags & flag::DISPLAYED == 0 {
                        continue;
                    }
                    let own = self.current_bounds(vm, &mut child)?;
                    let own = around(&child.local, own);
                    bounds = [bounds[0].min(own[0]), bounds[1].min(own[1]), bounds[2].max(own[2]), bounds[3].max(own[3])];
                }
            }
        }
        let [l, t, r, b] = bounds;
        let raw: Vec<u8> = [l, t, r - l, b - t].iter().flat_map(|f| f.to_le_bytes()).collect();
        vm.write_native(element.flags_at - self.s.flags + self.s.bounds, &raw)?;
        self.set_flags(vm, element, flag::BOX_DIRTY, flag::WORLD_BOX_DIRTY)?;
        Ok(bounds)
    }

    fn current_bounds(&self, vm: &mut Runtime, element: &mut Element) -> R<[f32; 4]> {
        if element.flags & flag::BOX_DIRTY != 0 {
            return self.bounds(vm, element);
        }
        let raw = vm.read_native(element.flags_at - self.s.flags + self.s.bounds, 16)?;
        let [x, y, w, h] = std::array::from_fn(|i| f32_at(&raw, 4 * i));
        Ok([x, y, x + w, y + h])
    }

    fn contains(&self, vm: &mut Runtime, element: &Element, handle: [i32; 2], p: Vec2) -> R<bool> {
        if element.flags & flag::USES_CONTAINS_POINT == 0 {
            let [_, _, w, h] = element.layout;
            return Ok(p.x >= 0. && p.x < w && p.y >= 0. && p.y < h);
        }
        let handle = make_handle(self.e, vm, handle)?;
        let owner = format!("{OWNER}/Manager");
        let ty = self.e.managed_type(vm, &owner)?;
        let method = vm.find_method(ty.assembly, &vm.type_name(&ty)?, "ContainsPoint", 3)?;
        let result = vm.invoke(method, &[handle, Value::F32(p.x), Value::F32(p.y)])?;
        bool_arg(&result.ok_or_else(|| host("ContainsPoint result"))?)
    }

    /// The topmost element under a point in `handle`'s space; `all` gathers
    /// every one, topmost first.
    fn pick(&self, vm: &mut Runtime, handle: [i32; 2], p: Vec3, ignored: bool, all: &mut Option<Vec<[i32; 2]>>) -> R<Option<[i32; 2]>> {
        let mut element = self.element(vm, handle[0])?;
        if self.layout_style(vm, handle[0], self.s.display)? != 0 {
            return Ok(None);
        }
        let children = self.children(vm, &element)?;
        let ignores = element.flags & flag::PICKING_IGNORE != 0;
        if ignores && children.is_empty() && !ignored {
            return Ok(None);
        }
        let [l, t, r, b] = self.current_bounds(vm, &mut element)?;
        if !(p.x >= l && p.x < r && p.y >= t && p.y < b) {
            return Ok(None);
        }
        let contains = self.contains(vm, &element, handle, p.truncate())?;
        if !contains && self.clips(vm, &element)? {
            return Ok(None);
        }
        let mut top = None;
        for &child in children.iter().rev() {
            let inner = self.element(vm, child[0])?;
            if self.s.has_singular && inner.flags & flag::PROMOTED != 0 {
                self.e.warn("UI Toolkit elements with a z-index are picked in document order");
            }
            if inner.local.determinant() == 0. {
                continue;
            }
            let found = self.pick(vm, child, inner.local.inverse().transform_point3(p), ignored, all)?;
            if top.is_none() && found.is_some() {
                if all.is_none() {
                    return Ok(found);
                }
                top = found;
            }
        }
        if contains && (ignored || !ignores) {
            let at = self.s.visibility;
            if i32_at(&self.group(vm, handle[0], self.s.inherited_group, at..at + 4)?, 0) == 0 {
                if let Some(all) = all {
                    all.push(handle);
                }
                top = top.or(Some(handle));
            }
        }
        Ok(top)
    }
}

fn make_handle(e: &Engine, vm: &mut Runtime, [index, version]: [i32; 2]) -> R<Value> {
    let ty = layout::handle_type(e, vm)?;
    crate::native::bind::physics::named(e, vm, &ty, &[("Index", Value::I32(index)), ("Version", Value::I32(version))])
}

fn handle(vm: &mut Runtime, v: &Value) -> R<[i32; 2]> {
    Ok([member(vm, v, "Index")?.as_i32()?, member(vm, v, "Version")?.as_i32()?])
}

/// Append to a handle buffer, whose storage managed code reads as a span.
fn push(e: &Engine, vm: &mut Runtime, id: isize, handles: &[[i32; 2]]) -> R<()> {
    let Handles { address, count, capacity } = *uir(e)?.handles.get(&id).ok_or_else(|| host("released UI handle buffer"))?;
    let (mut address, mut capacity) = (address, capacity);
    if count + handles.len() > capacity {
        capacity = (count + handles.len()).next_power_of_two().max(16);
        let grown = vm.allocate_domain_storage(capacity * 8, 8)?;
        if address != 0 {
            vm.move_guest_memory(grown, address, count * 8)?;
            vm.release_domain_storage(address)?;
        }
        address = grown;
    }
    let raw: Vec<u8> = handles.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
    if !raw.is_empty() {
        vm.write_native(address + count * 8, &raw)?;
    }
    uir(e)?.handles.insert(id, Handles { address, count: count + handles.len(), capacity });
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, OWNER, &["InitSharedManager"], 1, true, |e, vm, a| {
        init(e, vm, a[0].as_native_int()? as usize)?;
        Ok(None)
    });
    on(vm, e, OWNER, &["UpdateWorldTransform"], 1, true, |e, vm, a| {
        let [index, _] = handle(vm, &a[0])?;
        Walk::new(e, vm)?.update(vm, index)?;
        Ok(None)
    });
    on(vm, e, OWNER, &["UpdateWorldTransformHierarchy"], 1, true, |e, vm, a| {
        let [index, _] = handle(vm, &a[0])?;
        Walk::new(e, vm)?.update_hierarchy(vm, index)?;
        Ok(None)
    });
    on(vm, e, OWNER, &["CountHierarchy"], 1, true, |e, vm, a| {
        let [index, _] = handle(vm, &a[0])?;
        Ok(Some(Value::I32(Walk::new(e, vm)?.count(vm, index)?)))
    });
    on(vm, e, OWNER, &["UpdateBoundingBox"], 1, true, |e, vm, a| {
        let [index, _] = handle(vm, &a[0])?;
        let walk = Walk::new(e, vm)?;
        let mut element = walk.element(vm, index)?;
        walk.bounds(vm, &mut element)?;
        Ok(None)
    });
    // From 6000.7 a flag says whether the root collects promoted elements.
    for arity in [4, 5] {
        on(vm, e, OWNER, &["PerformPick"], arity, true, move |e, vm, a| {
            let (root, point, ignored) = (handle(vm, &a[0])?, e.layouts.vec3(vm, &a[1])?, bool_arg(&a[2])?);
            let results = a[arity - 1].as_native_int()? as usize;
            let buffer = if results == 0 { 0 } else { layout::pointer(vm, results)? as isize };
            let mut all = (buffer != 0).then(Vec::new);
            let found = Walk::new(e, vm)?.pick(vm, root, point, ignored, &mut all)?;
            if let Some(all) = all {
                push(e, vm, buffer, &all)?;
            }
            make_handle(e, vm, found.unwrap_or_default()).map(Some)
        });
    }

    let id = |vm: &mut Runtime, this: &Value| -> R<isize> { member(vm, this, "m_Data")?.as_native_int() };
    on(vm, e, BUFFER, &["_Create", "_CreateTemporary"], 0, false, |e, vm, a| {
        let id = {
            let mut uir = uir(e)?;
            let id = uir.handle();
            uir.handles.insert(id, Handles::default());
            id
        };
        put_fields(vm, &a[0], &[("m_Data", Value::NativeInt(id))])?;
        Ok(None)
    });
    on(vm, e, BUFFER, &["Dispose"], 0, false, move |e, vm, a| {
        let id = id(vm, &a[0])?;
        let buffer = uir(e)?.handles.remove(&id);
        if let Some(buffer) = buffer
            && buffer.address != 0
        {
            vm.release_domain_storage(buffer.address)?;
        }
        put_fields(vm, &a[0], &[("m_Data", Value::NativeInt(0))])?;
        Ok(None)
    });
    on(vm, e, BUFFER, &["Clear"], 0, false, move |e, vm, a| {
        let id = id(vm, &a[0])?;
        if let Some(buffer) = uir(e)?.handles.get_mut(&id) {
            buffer.count = 0;
        }
        Ok(None)
    });
    on(vm, e, BUFFER, &["NativeCount"], 0, false, move |e, vm, a| {
        let id = id(vm, &a[0])?;
        Ok(Some(Value::I32(uir(e)?.handles.get(&id).map_or(0, |b| b.count as i32))))
    });
    on(vm, e, BUFFER, &["GetPtr"], 1, false, move |e, vm, a| {
        let (id, index) = (id(vm, &a[0])?, super::count(&a[1])?);
        let address = uir(e)?.handles.get(&id).filter(|b| b.address != 0).map_or(0, |b| b.address + index * 8);
        Ok(Some(Value::NativeInt(address as isize)))
    });
    on(vm, e, BUFFER, &["Add"], 1, false, move |e, vm, a| {
        let (id, handle) = (id(vm, &a[0])?, handle(vm, &a[1])?);
        push(e, vm, id, &[handle])?;
        Ok(None)
    });
}
