// SPDX-License-Identifier: MPL-2.0
//! UI Toolkit layout of 2023.1 and later. The managed `LayoutManager` keeps
//! its nodes in native component stores (node, style, computed, cache) and
//! the player's `LayoutNative.CalculateLayout` lays them out in place. The
//! shared Yoga tree mirrors those nodes: dirty ones are read before a layout
//! and new results are written back, so clean subtrees keep their caches.
//!
//! 6000.5 moved the stores to `UIElements.Unmanaged` and reads a node's style
//! from its computed style; 6000.7 links children as siblings.
use super::uir;
use crate::native::{Engine, R, Shared, bind::physics::member, host, math::f32_arg};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, runtime::MethodKey, value::ManagedByRef};
use crysirror_flex::{self as flex, ConfigId, MeasureMode, NodeId, Tree};
use std::{collections::HashMap, sync::Arc};

const NS: &str = "UnityEngine.UIElements.Layout";
const UNMANAGED: &str = "UnityEngine.UIElements.Unmanaged";
/// `Stores::parts` of a node.
const NODE: usize = 0;
const STYLE: usize = 1;
const COMPUTED: usize = 2;
/// Dimensions, margins, borders where a style is split.
const STYLE_BOXES: usize = 4;

#[derive(Default)]
pub(super) struct Mirror {
    tree: Tree,
    /// Managed (store, index) to its version and mirrored node.
    nodes: HashMap<(usize, i32), (i32, NodeId)>,
    keys: HashMap<NodeId, (usize, i32)>,
    configs: HashMap<(usize, i32), ConfigId>,
}

/// Byte offsets of this release's records.
pub(super) struct Offsets {
    /// m_Nodes, m_Configs of the access and the handle of `LayoutNode`.
    access: [usize; 2],
    components: usize,
    store: [usize; 3],
    store_size: usize,
    /// Items per chunk are a power of two, stored as its exponent.
    chunk_log2: bool,
    /// Component index of the node, style and computed records.
    parts: [usize; 3],
    pub(super) node: NodeOffsets,
    style: Vec<usize>,
    flex: Option<usize>,
    /// Column and row gap.
    gaps: Option<[usize; 2]>,
    edges: [usize; 4],
    sizes: [usize; 3],
    /// Edges and sizes are components after the style record.
    split: bool,
    /// The style is a shared `LayoutData`, whose pointer is this far into the
    /// computed style.
    pub(super) shared_style: Option<(usize, usize)>,
    computed: [usize; 9],
    direction_byte: bool,
}

/// A reference-counted style group starts with its count and identity.
pub(super) const SHARED_HEADER: usize = 8;

pub(super) struct NodeOffsets {
    /// Indices of the node's own functions; later releases keep them in the
    /// config and flag their use.
    functions: Option<[usize; 2]>,
    pub(super) config: usize,
    children: Children,
    flags: Flags,
}

#[derive(Clone, Copy)]
enum Children {
    /// Points to {Capacity, Count, Values}.
    List(usize),
    /// First child and next sibling.
    Siblings(usize, usize),
}

#[derive(Clone, Copy)]
enum Flags {
    /// Two bytes: dirty, new layout.
    Bytes(usize, usize),
    /// `FlexStatus`: 1 is dirty, 4 is a new layout, 0x80 uses the measure
    /// function and 0x100 the baseline function.
    Bits(usize),
}

pub(super) fn offset(vm: &mut Runtime, ty: &TypeHandle, name: &str) -> R<Option<usize>> {
    for f in vm.instance_fields(ty)? {
        if vm.assembly(f.assembly)?.field(f.token)?.name == name {
            return Ok(vm.field_native_offset(&f)?);
        }
    }
    Ok(None)
}

impl Offsets {
    fn read(e: &Engine, vm: &mut Runtime) -> R<Self> {
        let modern = e.managed_type_if_loaded(vm, &format!("{UNMANAGED}.UnmanagedDataStore"))?.is_some();
        let data_store = if modern { format!("{UNMANAGED}.UnmanagedDataStore") } else { format!("{NS}.LayoutDataStore") };
        let mut component_store = format!("{UNMANAGED}.ComponentDataStore");
        if !modern || e.managed_type_if_loaded(vm, &component_store)?.is_none() {
            component_store = format!("{data_store}/ComponentDataStore");
        }
        let style_record = if modern { "UnityEngine.UIElements.LayoutData".to_owned() } else { format!("{NS}.LayoutStyleData") };
        let at = |vm: &mut Runtime, ty: &str, name: &str| -> R<usize> {
            let owner = if ty.contains('.') { ty.to_owned() } else { format!("{NS}.{ty}") };
            let handle = e.managed_type(vm, &owner)?;
            offset(vm, &handle, name)?.ok_or_else(|| host(format!("UI layout record {ty}.{name}")))
        };
        let size_of = |vm: &mut Runtime, ty: &str| -> R<usize> {
            let owner = if ty.contains('.') { ty.to_owned() } else { format!("{NS}.{ty}") };
            let handle = e.managed_type(vm, &owner)?;
            vm.unmanaged_size(&handle)?.ok_or_else(|| host(format!("UI layout record {ty}")))
        };
        let base = at(vm, "LayoutNode", "m_Access")?;
        let data = at(vm, &data_store, "m_Data")?;
        let access = [base + at(vm, "LayoutDataAccess", "m_Nodes")? + data, base + at(vm, "LayoutDataAccess", "m_Configs")? + data];
        let per_chunk = at(vm, &component_store, "ComponentCountPerChunk");
        let chunk_log2 = per_chunk.is_err();
        let per_chunk = per_chunk.or_else(|_| at(vm, &component_store, "ComponentCountPerChunkLog2"))?;
        let store = [at(vm, &component_store, "Size")?, per_chunk, at(vm, &component_store, "m_Chunks")?];
        let store_size = size_of(vm, &component_store)?;
        let components = at(vm, &format!("{data_store}/Data"), "Components")?;
        let style = ["Direction", "FlexDirection", "JustifyContent", "AlignContent", "AlignItems", "AlignSelf", "PositionType", "FlexWrap", "Overflow", "Display", "AspectRatio", "FlexGrow", "FlexShrink", "FlexBasis"]
            .into_iter()
            .map(|n| at(vm, &style_record, n))
            .collect::<R<Vec<_>>>()?;
        let flex = at(vm, &style_record, "Flex").ok();
        let gaps = match at(vm, &style_record, "ColumnGap") {
            Ok(column) => Some([column, at(vm, &style_record, "RowGap")?]),
            Err(_) => None,
        };
        const NAMES: [&str; 7] = ["Border", "Position", "Margin", "Padding", "Dimensions", "MinDimensions", "MaxDimensions"];
        let field = |i: usize| if modern { NAMES[i].to_owned() } else { format!("{}{}", NAMES[i][..1].to_lowercase(), &NAMES[i][1..]) };
        // 2023.x keeps edges and sizes in components of their own. A style is
        // then the four records one after the other.
        let split = !modern && at(vm, &style_record, "border").is_err();
        let mut boxes = [0; 7];
        for (i, slot) in boxes.iter_mut().enumerate() {
            let owner = match i {
                _ if !split => style_record.as_str(),
                0 | 1 => "LayoutStyleBorderData",
                2 | 3 => "LayoutStyleMarginData",
                _ => "LayoutStyleDimensionData",
            };
            *slot = at(vm, owner, &field(i))?;
        }
        if split {
            let mut base = 0;
            // In component order: style, dimensions, margins, borders.
            for (record, range) in [("LayoutStyleData", 0..0), ("LayoutStyleDimensionData", 4..7), ("LayoutStyleMarginData", 2..4), ("LayoutStyleBorderData", 0..2)] {
                for slot in &mut boxes[range] {
                    *slot += base;
                }
                base += size_of(vm, record)?;
            }
        }
        let shared_style = if modern {
            Some((at(vm, "UnityEngine.UIElements.ComputedStyle", "layoutData")?, size_of(vm, &style_record)?))
        } else {
            None
        };
        let direction_byte = at(vm, "LayoutComputedData", "Direction").is_err();
        let direction = if direction_byte { "m_Direction" } else { "Direction" };
        let mut computed = [0; 9];
        for (slot, name) in computed.iter_mut().zip(["Position", "Dimensions", "Margin", "Border", "Padding", direction, "ComputedFlexBasis", "HadOverflow", "MeasuredDimensions"]) {
            *slot = at(vm, "LayoutComputedData", name)?;
        }
        let flags = match at(vm, "LayoutNodeData", "Status") {
            Ok(status) => Flags::Bits(status),
            Err(_) => Flags::Bytes(at(vm, "LayoutNodeData", "IsDirty")?, at(vm, "LayoutNodeData", "HasNewLayout")?),
        };
        let functions = match at(vm, "LayoutNodeData", "ManagedMeasureFunctionIndex") {
            Ok(measure) => Some([measure, at(vm, "LayoutNodeData", "ManagedBaselineFunctionIndex")?]),
            Err(_) if matches!(flags, Flags::Bits(_)) => None,
            Err(err) => return Err(err),
        };
        let children = match at(vm, "LayoutNodeData", "FirstChild") {
            Ok(first) => Children::Siblings(first, at(vm, "LayoutNodeData", "NextSibling")?),
            Err(_) => {
                let mut children = at(vm, "LayoutNodeData", "Children")?;
                // The list keeps its allocator before the pointer in some releases.
                let data = e.managed_type(vm, &format!("{NS}.LayoutNodeData"))?;
                for f in vm.instance_fields(&data)? {
                    if vm.assembly(f.assembly)?.field(f.token)?.name == "Children" {
                        let list = vm.field_type(&f)?;
                        children += offset(vm, &list, "m_Data")?.ok_or_else(|| host("UI layout child list"))?;
                    }
                }
                Children::List(children)
            }
        };
        let node = NodeOffsets { functions, config: at(vm, "LayoutNodeData", "Config")?, children, flags };
        let [border, position, margin, padding, sizes @ ..] = boxes;
        let parts = if modern { [0, 3, 1] } else { [0, 1, 2] };
        Ok(Self { access, components, store, store_size, chunk_log2, parts, node, style, flex, gaps, edges: [border, position, margin, padding], sizes, split, shared_style, computed, direction_byte })
    }
}

pub(super) fn i32_at(b: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

pub(super) fn f32_at(b: &[u8], at: usize) -> f32 {
    f32::from_bits(i32_at(b, at) as u32)
}

pub(super) fn pointer(vm: &mut Runtime, at: usize) -> R<usize> {
    Ok(u64::from_le_bytes(vm.read_native(at, 8)?[..8].try_into().unwrap()) as usize)
}

/// Where the items of one component live.
#[derive(Clone)]
pub(super) struct Component {
    pub(super) size: usize,
    per_chunk: usize,
    chunks: Vec<usize>,
}

impl Component {
    pub(super) fn read(vm: &mut Runtime, o: &Offsets, data: usize, index: usize) -> R<Self> {
        let store = pointer(vm, data + o.components)? + index * o.store_size;
        let record = vm.read_native(store, o.store_size)?;
        Ok(Self {
            size: i32_at(&record, o.store[0]) as usize,
            per_chunk: if o.chunk_log2 { 1 << (i32_at(&record, o.store[1]) & 31) } else { i32_at(&record, o.store[1]).max(1) as usize },
            chunks: vec![u64::from_le_bytes(record[o.store[2]..o.store[2] + 8].try_into().unwrap()) as usize],
        })
    }

    pub(super) fn at(&self, vm: &mut Runtime, index: i32) -> R<usize> {
        let index = usize::try_from(index).map_err(|_| host("UI layout node index"))?;
        Ok(pointer(vm, self.chunks[0] + index / self.per_chunk * 8)? + index % self.per_chunk * self.size)
    }

    pub(super) fn get(&self, vm: &mut Runtime, index: i32) -> R<Vec<u8>> {
        let at = self.at(vm, index)?;
        vm.read_native(at, self.size)
    }
}

struct Stores {
    data: usize,
    configs: usize,
    parts: [Component; 3],
    /// Dimensions, margins and borders of a split style.
    boxes: Vec<Component>,
}

pub(super) fn value(b: &[u8], at: usize, o: &Offsets) -> flex::Value {
    let v = f32_at(b, at);
    // `LayoutUnit` counts from Undefined before 6000.5 and from Point after.
    let unit = i32_at(b, at + 4);
    match if o.shared_style.is_some() { (unit + 1) & 3 } else { unit } {
        1 => flex::Value::point(v),
        2 => flex::Value::percent(v),
        3 => flex::Value::AUTO,
        _ => flex::Value::UNDEFINED,
    }
}

fn style(b: &[u8], o: &Offsets) -> R<flex::Style> {
    fn kind<T>(b: &[u8], at: usize, f: fn(i32) -> Option<T>) -> R<T> {
        f(i32_at(b, at)).ok_or_else(|| host(format!("UI layout style value {}", i32_at(b, at))))
    }
    let s = &o.style;
    // Shared styles hold the four physical edges alone, borders as numbers.
    let four = o.shared_style.is_some();
    let nine = |at: usize| std::array::from_fn(|i| if four && i > 3 { flex::Value::UNDEFINED } else { value(b, at + 8 * i, o) });
    let border = if four {
        std::array::from_fn(|i| if i > 3 { flex::Value::UNDEFINED } else { flex::Value::point(f32_at(b, o.edges[0] + 4 * i)) })
    } else {
        nine(o.edges[0])
    };
    let two = |at: usize| std::array::from_fn(|i| value(b, at + 8 * i, o));
    Ok(flex::Style {
        direction: kind(b, s[0], flex::Direction::from_i32)?,
        flex_direction: kind(b, s[1], flex::FlexDirection::from_i32)?,
        justify_content: kind(b, s[2], flex::Justify::from_i32)?,
        align_content: kind(b, s[3], flex::Align::from_i32)?,
        align_items: kind(b, s[4], flex::Align::from_i32)?,
        align_self: kind(b, s[5], flex::Align::from_i32)?,
        position_type: kind(b, s[6], flex::PositionType::from_i32)?,
        flex_wrap: kind(b, s[7], flex::Wrap::from_i32)?,
        overflow: kind(b, s[8], flex::Overflow::from_i32)?,
        display: kind(b, s[9], flex::Display::from_i32)?,
        aspect_ratio: f32_at(b, s[10]),
        flex: o.flex.map_or(f32::NAN, |at| f32_at(b, at)),
        flex_grow: f32_at(b, s[11]),
        flex_shrink: f32_at(b, s[12]),
        flex_basis: value(b, s[13], o),
        gap: o.gaps.map_or([flex::Value::UNDEFINED; 2], |g| g.map(|at| value(b, at, o))),
        border,
        // An automatic offset is no offset; 6000.5 passes it on as it stands.
        position: nine(o.edges[1]).map(|v| if matches!(v.unit, flex::Unit::Auto) { flex::Value::UNDEFINED } else { v }),
        margin: nine(o.edges[2]),
        padding: nine(o.edges[3]),
        dimensions: two(o.sizes[0]),
        min_dimensions: two(o.sizes[1]),
        max_dimensions: two(o.sizes[2]),
    })
}

pub(super) fn handle_type(e: &Engine, vm: &mut Runtime) -> R<String> {
    let modern = format!("{UNMANAGED}.UnmanagedDataHandle");
    Ok(if e.managed_type_if_loaded(vm, &modern)?.is_some() { modern } else { format!("{NS}.LayoutHandle") })
}

fn flex_err(e: flex::Error) -> crysirror_dotnet::clr::Error {
    host(format!("UI layout: {e}"))
}

impl Offsets {
    /// {Index, Version} of a node's children in order.
    pub(super) fn children(&self, vm: &mut Runtime, nodes: &Component, node: &[u8]) -> R<Vec<[i32; 2]>> {
        let mut children = Vec::new();
        match self.node.children {
            Children::List(at) => {
                let list = u64::from_le_bytes(node[at..at + 8].try_into().unwrap()) as usize;
                if list != 0 {
                    let head = vm.read_native(list, 16)?;
                    let count = i32_at(&head, 4).max(0) as usize;
                    let values = u64::from_le_bytes(head[8..16].try_into().unwrap()) as usize;
                    if count > 0 {
                        let raw = vm.read_native(values, count * 8)?;
                        children.extend(raw.chunks_exact(8).map(|c| [i32_at(c, 0), i32_at(c, 4)]));
                    }
                }
            }
            Children::Siblings(first, next) => {
                let mut child = [i32_at(node, first), i32_at(node, first + 4)];
                // Versions of live nodes start at one.
                while child[1] != 0 {
                    children.push(child);
                    let sibling = nodes.get(vm, child[0])?;
                    child = [i32_at(&sibling, next), i32_at(&sibling, next + 4)];
                }
            }
        }
        Ok(children)
    }

    /// Left, top, width and height of a node's computed record.
    pub(super) fn rect(&self, computed: &[u8]) -> [f32; 4] {
        let [position, size] = [self.computed[0], self.computed[1]];
        [f32_at(computed, position), f32_at(computed, position + 4), f32_at(computed, size), f32_at(computed, size + 4)]
    }
}

/// This release's records, looked up once.
pub(super) fn offsets(e: &Engine, vm: &mut Runtime) -> R<Arc<Offsets>> {
    if let Some(o) = uir(e)?.offsets.clone() {
        return Ok(o);
    }
    let o = Arc::new(Offsets::read(e, vm)?);
    uir(e)?.offsets = Some(o.clone());
    Ok(o)
}

impl Mirror {
    fn config(&mut self, vm: &mut Runtime, o: &Offsets, stores: &Stores, index: i32) -> R<ConfigId> {
        let scale = Component::read(vm, o, stores.configs, 0)?.get(vm, index)?;
        let scale = f32_at(&scale, 0);
        let id = match self.configs.get(&(stores.configs, index)) {
            Some(&id) => id,
            None => {
                let id = self.tree.new_config();
                self.configs.insert((stores.configs, index), id);
                id
            }
        };
        self.tree.config_mut(id).map_err(flex_err)?.point_scale_factor = scale;
        Ok(id)
    }

    fn release(&mut self, id: NodeId) -> R<()> {
        let (tree, nodes, keys) = (&mut self.tree, &mut self.nodes, &mut self.keys);
        tree.free_subtree(id, |id| {
            if let Some(key) = keys.remove(&id)
                && nodes.get(&key).is_some_and(|n| n.1 == id)
            {
                nodes.remove(&key);
            }
        })
        .map_err(flex_err)
    }

    /// Bring one managed node and its dirty or unknown descendants over.
    fn sync(&mut self, vm: &mut Runtime, o: &Offsets, stores: &Stores, [index, version]: [i32; 2]) -> R<NodeId> {
        let node = stores.parts[NODE].get(vm, index)?;
        let dirty = match o.node.flags {
            Flags::Bits(at) => i32_at(&node, at) & 1 != 0,
            Flags::Bytes(at, _) => node[at] != 0,
        };
        let known = self.nodes.get(&(stores.data, index)).copied();
        let id = match known {
            Some((v, id)) if v == version => {
                if !dirty {
                    return Ok(id);
                }
                id
            }
            _ => {
                if let Some((_, stale)) = known {
                    if let Some(parent) = self.tree.node(stale).map_err(flex_err)?.parent {
                        self.tree.remove_child(parent, stale).map_err(flex_err)?;
                    }
                    self.release(stale)?;
                }
                let config = self.config(vm, o, stores, i32_at(&node, o.node.config))?;
                let id = self.tree.new_node(config).map_err(flex_err)?;
                self.nodes.insert((stores.data, index), (version, id));
                self.keys.insert(id, (stores.data, index));
                id
            }
        };
        let mut bytes = stores.parts[STYLE].get(vm, index)?;
        if let Some((at, size)) = o.shared_style {
            let group = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) as usize;
            if group == 0 {
                return Err(host("UI layout node without a style"));
            }
            bytes = vm.read_native(group + SHARED_HEADER, size)?;
        }
        for part in &stores.boxes {
            bytes.extend(part.get(vm, index)?);
        }
        let wanted = style(&bytes, o)?;
        self.tree.update_style(id, |s| *s = wanted).map_err(flex_err)?;
        let children = o.children(vm, &stores.parts[NODE], &node)?;
        let mut wanted = Vec::with_capacity(children.len());
        for child in children {
            wanted.push(self.sync(vm, o, stores, child)?);
        }
        let current = self.tree.node(id).map_err(flex_err)?.children.clone();
        if current != wanted {
            for &child in &current {
                self.tree.remove_child(id, child).map_err(flex_err)?;
            }
            if self.tree.node(id).map_err(flex_err)?.has_measure {
                self.tree.set_measure(id, false).map_err(flex_err)?;
            }
            for (i, &child) in wanted.iter().enumerate() {
                if let Some(parent) = self.tree.node(child).map_err(flex_err)?.parent {
                    self.tree.remove_child(parent, child).map_err(flex_err)?;
                }
                self.tree.insert_child(id, child, i).map_err(flex_err)?;
            }
            let kept: std::collections::HashSet<_> = wanted.iter().copied().collect();
            for child in current {
                if !kept.contains(&child) && self.keys.contains_key(&child) {
                    self.release(child)?;
                }
            }
        }
        let (measure, baseline) = match (o.node.functions, o.node.flags) {
            (Some([measure, baseline]), _) => (i32_at(&node, measure) != 0, i32_at(&node, baseline) != 0),
            (None, Flags::Bits(at)) => (i32_at(&node, at) & 0x80 != 0, i32_at(&node, at) & 0x100 != 0),
            (None, Flags::Bytes(..)) => (false, false),
        };
        let measured = wanted.is_empty() && measure;
        self.tree.set_measure(id, measured).map_err(flex_err)?;
        self.tree.set_baseline(id, baseline).map_err(flex_err)?;
        self.tree.invalidate(id).map_err(flex_err)?;
        Ok(id)
    }

    fn store(&mut self, vm: &mut Runtime, o: &Offsets, stores: &Stores, root: NodeId) -> R<()> {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let node = self.tree.node_mut(id).map_err(flex_err)?;
            if !std::mem::take(&mut node.has_new_layout) {
                continue;
            }
            let Some(&(_, index)) = self.keys.get(&id) else { continue };
            stack.extend(node.children.iter().copied());
            let l = &node.layout;
            let at = stores.parts[COMPUTED].at(vm, index)?;
            let mut image = vm.read_native(at, stores.parts[COMPUTED].size)?;
            let mut floats = |at: usize, values: &[f32]| {
                for (i, f) in values.iter().enumerate() {
                    image[at + 4 * i..at + 4 * i + 4].copy_from_slice(&f.to_le_bytes());
                }
            };
            let c = &o.computed;
            floats(c[0], &l.position);
            floats(c[1], &l.dimensions);
            floats(c[2], &l.margin);
            floats(c[3], &l.border);
            floats(c[4], &l.padding);
            floats(c[6], &[l.computed_flex_basis]);
            floats(c[8], &l.measured_dimensions);
            if o.direction_byte {
                image[c[5]] = l.direction as u8;
            } else {
                image[c[5]..c[5] + 4].copy_from_slice(&(l.direction as i32).to_le_bytes());
            }
            image[c[7]] = u8::from(l.had_overflow);
            vm.write_native(at, &image)?;
            let at = stores.parts[NODE].at(vm, index)?;
            match o.node.flags {
                Flags::Bits(offset) => {
                    let status = i32_at(&vm.read_native(at + offset, 4)?, 0);
                    vm.write_native(at + offset, &(status & !1 | 4).to_le_bytes())?;
                }
                Flags::Bytes(dirty, new) => {
                    vm.write_native(at + dirty, &[0])?;
                    vm.write_native(at + new, &[1])?;
                }
            }
        }
        Ok(())
    }
}

/// Measure and baseline through `LayoutDelegates`, the managed ends of the
/// player's callbacks.
struct Managed<'a> {
    e: &'a Engine,
    vm: &'a mut Runtime,
    keys: &'a HashMap<NodeId, (usize, i32)>,
    versions: &'a HashMap<(usize, i32), (i32, NodeId)>,
    /// A `LayoutNode` of the tree being laid out.
    node: &'a Value,
    error: Option<crysirror_dotnet::clr::Error>,
}

impl Managed<'_> {
    fn call(&mut self, id: NodeId, name: &str, f: impl FnOnce(&Engine, &mut Runtime, Value) -> R<flex::Size>) -> flex::Size {
        if self.error.is_some() {
            return flex::Size::default();
        }
        let result = (|| {
            let key = self.keys.get(&id).ok_or_else(|| host("unknown UI layout node"))?;
            let version = self.versions.get(key).ok_or_else(|| host("unknown UI layout node"))?.0;
            let handle = handle_type(self.e, self.vm)?;
            let handle = crate::native::bind::physics::named(self.e, self.vm, &handle, &[("Index", Value::I32(key.1)), ("Version", Value::I32(version))])?;
            let access = member(self.vm, self.node, "m_Access")?;
            let ty = self.e.managed_type(self.vm, &format!("{NS}.LayoutNode"))?;
            let node = crate::native::bind::physics::named(self.e, self.vm, &format!("{NS}.LayoutNode"), &[("m_Access", access), ("m_Handle", handle)])?;
            let boxed = self.vm.box_value(node, &ty)?.as_object()?;
            let _root = self.vm.root(boxed)?;
            f(self.e, self.vm, Value::ByRef(ManagedByRef::Boxed(boxed)))
        })();
        result.unwrap_or_else(|err: crysirror_dotnet::clr::Error| {
            log::debug!("{name}: {err}");
            self.error = Some(err);
            flex::Size::default()
        })
    }
}

impl flex::Callbacks for Managed<'_> {
    fn measure(&mut self, node: NodeId, w: f32, wm: MeasureMode, h: f32, hm: MeasureMode) -> flex::Size {
        self.call(node, "InvokeMeasureFunction", |e, vm, node| {
            let owner = format!("{NS}.LayoutDelegates");
            let ty = e.managed_type(vm, &owner)?;
            let mut args = vec![node, Value::F32(w), Value::I32(wm as i32), Value::F32(h), Value::I32(hm as i32)];
            // Later releases return an exception handle before the size.
            let count = [7, 6].into_iter().find(|&n| vm.find_method(ty.assembly, &owner, "InvokeMeasureFunction", n).is_ok()).ok_or_else(|| host("InvokeMeasureFunction"))?;
            let method = vm.find_method(ty.assembly, &owner, "InvokeMeasureFunction", count)?;
            let mut roots = Vec::new();
            let mut slot = |vm: &mut Runtime, ty: &TypeHandle| -> R<ManagedByRef> {
                let initial = vm.default_value(ty)?;
                let boxed = vm.box_value(initial, ty)?.as_object()?;
                roots.push(vm.root(boxed)?);
                Ok(ManagedByRef::Boxed(boxed))
            };
            let mut exception = None;
            if count == 7 {
                let handle = vm.builtin("System.IntPtr");
                let at = slot(vm, &handle)?;
                args.push(Value::ByRef(at.clone()));
                exception = Some(at);
            }
            let size_ty = e.managed_type(vm, &format!("{NS}.LayoutSize"))?;
            let size = slot(vm, &size_ty)?;
            args.push(Value::ByRef(size.clone()));
            crate::native::lifecycle::guarded(e, vm, "UI Toolkit measure", |vm| vm.invoke(method, &args))?;
            if let Some(at) = exception {
                let handle = vm.read_byref(&at)?.as_native_int()?;
                if handle != 0 {
                    let raw = handle;
                    let handle = Value::NativeInt(raw);
                    let thrown = vm.resolve_gc_handle(&handle)?;
                    vm.free_gc_handle(raw)?;
                    let text = match thrown {
                        Some(o) => vm.type_of_object(&Value::Object(o))?.map(|t| vm.type_name(&t)).transpose()?.unwrap_or_default(),
                        None => String::new(),
                    };
                    return Err(host(format!("a UI Toolkit measure callback threw {text}")));
                }
            }
            let size = vm.read_byref(&size)?;
            Ok(flex::Size { width: f32_arg(&member(vm, &size, "width")?)?, height: f32_arg(&member(vm, &size, "height")?)? })
        })
    }

    fn baseline(&mut self, node: NodeId, w: f32, h: f32) -> f32 {
        self.call(node, "InvokeBaselineFunction", |e, vm, node| {
            let owner = format!("{NS}.LayoutDelegates");
            let ty = e.managed_type(vm, &owner)?;
            let method = vm.find_method(ty.assembly, &owner, "InvokeBaselineFunction", 3)?;
            let args = [node, Value::F32(w), Value::F32(h)];
            let height = crate::native::lifecycle::guarded(e, vm, "UI Toolkit baseline", |vm| vm.invoke(method, &args))?;
            Ok(flex::Size { width: 0., height: height.map_or(Ok(h), |v| f32_arg(&v))? })
        })
        .height
    }
}

fn calculate(e: &Engine, vm: &mut Runtime, node: &Value, width: f32, height: f32, direction: i32) -> R<()> {
    let direction = flex::Direction::from_i32(direction).ok_or_else(|| host("UI layout direction"))?;
    let ty = e.managed_type(vm, &format!("{NS}.LayoutNode"))?;
    // A layout from a measure callback would find an empty mirror; its
    // results are written all the same.
    let mut mirror = std::mem::take(&mut uir(e)?.layout);
    let result = (|| {
        let o = offsets(e, vm)?;
        let image = vm.native_value_image(&ty, node)?;
        let data = u64::from_le_bytes(image[o.access[0]..o.access[0] + 8].try_into().unwrap()) as usize;
        let configs = u64::from_le_bytes(image[o.access[1]..o.access[1] + 8].try_into().unwrap()) as usize;
        let handle = member(vm, node, "m_Handle")?;
        let handle = [member(vm, &handle, "Index")?.as_i32()?, member(vm, &handle, "Version")?.as_i32()?];
        let boxes = if o.split { (STYLE_BOXES..STYLE_BOXES + 3).map(|i| Component::read(vm, &o, data, i)).collect::<R<_>>()? } else { Vec::new() };
        let stores = Stores { data, configs, boxes, parts: [Component::read(vm, &o, data, o.parts[NODE])?, Component::read(vm, &o, data, o.parts[STYLE])?, Component::read(vm, &o, data, o.parts[COMPUTED])?] };
        let root = mirror.sync(vm, &o, &stores, handle)?;
        let mut callbacks = Managed { e, vm, keys: &mirror.keys, versions: &mirror.nodes, node, error: None };
        mirror.tree.calculate_layout(root, width, height, direction, &mut callbacks).map_err(flex_err)?;
        if let Some(error) = callbacks.error.take() {
            return Err(error);
        }
        mirror.store(vm, &o, &stores, root)
    })();
    uir(e)?.layout = mirror;
    result
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let engine = e.clone();
    let key = MethodKey::new(
        &format!("{NS}.LayoutProcessorNative"),
        &format!("{NS}.ILayoutProcessor.CalculateLayout"),
        &[&format!("{NS}.LayoutNode"), "System.Single", "System.Single", &format!("{NS}.LayoutDirection")],
        false,
    );
    vm.bind(key, move |vm, a| {
        calculate(&engine, vm, &a[1], f32_arg(&a[2])?, f32_arg(&a[3])?, a[4].as_i32()?)?;
        Ok(None)
    });
}
