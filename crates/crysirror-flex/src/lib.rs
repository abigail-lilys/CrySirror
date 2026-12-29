// SPDX-License-Identifier: MPL-2.0
//! Flexbox layout with Yoga 1.x semantics, the generation Unity 2018–2019
//! UIElements embeds (no `space-evenly`, no legacy-stretch switch). A
//! [`Tree`] owns nodes and configs behind small integer ids; hosts set
//! style, attach measure/baseline callbacks through [`Callbacks`] and read
//! the computed layout. The algorithm, its measurement cache and pixel-grid
//! rounding follow Yoga's `YGNodelayoutImpl`, `YGLayoutNodeInternal` and
//! `YGRoundToPixelGrid`; enum discriminants match Yoga's C enums.
mod layout;
mod style;

pub use style::*;

/// Node handle inside one [`Tree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

/// Config handle inside one [`Tree`]. Id 0 is the default config.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConfigId(pub u32);

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub web_flex_basis: bool,
    pub use_web_defaults: bool,
    /// 0 disables rounding to the pixel grid.
    pub point_scale_factor: f32,
}

impl Default for Config {
    fn default() -> Self {
        Self { web_flex_basis: false, use_web_defaults: false, point_scale_factor: 1.0 }
    }
}

/// Host callbacks invoked during layout for nodes that have them enabled.
pub trait Callbacks {
    fn measure(&mut self, node: NodeId, width: f32, width_mode: MeasureMode, height: f32, height_mode: MeasureMode) -> Size;
    fn baseline(&mut self, node: NodeId, width: f32, height: f32) -> f32;
}

/// Callbacks for trees without measured nodes.
pub struct NoCallbacks;

impl Callbacks for NoCallbacks {
    fn measure(&mut self, _: NodeId, _: f32, _: MeasureMode, _: f32, _: MeasureMode) -> Size {
        Size::default()
    }
    fn baseline(&mut self, _: NodeId, _: f32, height: f32) -> f32 {
        height
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CachedMeasurement {
    pub available_width: f32,
    pub available_height: f32,
    pub width_mode: Option<MeasureMode>,
    pub height_mode: Option<MeasureMode>,
    pub computed_width: f32,
    pub computed_height: f32,
}

impl Default for CachedMeasurement {
    fn default() -> Self {
        Self { available_width: 0.0, available_height: 0.0, width_mode: None, height_mode: None, computed_width: -1.0, computed_height: -1.0 }
    }
}

pub(crate) const MAX_CACHED: usize = 16;

/// Computed layout of a node (Yoga `YGLayout`).
#[derive(Clone, Debug)]
pub struct Layout {
    /// Indexed by [`Edge`] Left, Top, Right, Bottom.
    pub position: [f32; 4],
    /// Width, height.
    pub dimensions: [f32; 2],
    /// Indexed by [`Edge`] Left..End (Left/Right unused: read through
    /// [`Tree::layout_margin`]).
    pub margin: [f32; 6],
    pub border: [f32; 6],
    pub padding: [f32; 6],
    pub direction: Direction,
    pub computed_flex_basis: f32,
    pub had_overflow: bool,
    pub(crate) computed_flex_basis_generation: u32,
    pub(crate) generation_count: u32,
    pub(crate) last_parent_direction: Option<Direction>,
    pub(crate) next_cached: usize,
    pub(crate) cached_measurements: [CachedMeasurement; MAX_CACHED],
    pub measured_dimensions: [f32; 2],
    pub(crate) cached_layout: CachedMeasurement,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            position: [0.0; 4],
            dimensions: [f32::NAN; 2],
            margin: [0.0; 6],
            border: [0.0; 6],
            padding: [0.0; 6],
            direction: Direction::Inherit,
            computed_flex_basis: f32::NAN,
            had_overflow: false,
            computed_flex_basis_generation: 0,
            generation_count: 0,
            last_parent_direction: None,
            next_cached: 0,
            cached_measurements: [CachedMeasurement::default(); MAX_CACHED],
            measured_dimensions: [f32::NAN; 2],
            cached_layout: CachedMeasurement::default(),
        }
    }
}

impl Layout {
    /// The all-zero layout Yoga gives `display: none` subtrees.
    fn zeroed() -> Self {
        Self {
            dimensions: [0.0; 2],
            computed_flex_basis: 0.0,
            measured_dimensions: [0.0; 2],
            cached_layout: CachedMeasurement { computed_width: 0.0, computed_height: 0.0, width_mode: Some(MeasureMode::Undefined), height_mode: Some(MeasureMode::Undefined), ..Default::default() },
            last_parent_direction: Some(Direction::Inherit),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug)]
pub struct Node {
    pub style: Style,
    pub layout: Layout,
    pub config: ConfigId,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub has_measure: bool,
    pub has_baseline: bool,
    pub node_type: NodeType,
    pub has_new_layout: bool,
    pub is_dirty: bool,
    pub(crate) line_index: u32,
    pub(crate) resolved_dimensions: [Value; 2],
}

impl Node {
    fn new(config: ConfigId, web: bool) -> Self {
        Self {
            style: Style::new(web),
            layout: Layout::default(),
            config,
            parent: None,
            children: Vec::new(),
            has_measure: false,
            has_baseline: false,
            node_type: NodeType::Default,
            has_new_layout: true,
            is_dirty: false,
            line_index: 0,
            resolved_dimensions: [Value::UNDEFINED; 2],
        }
    }
}

/// Errors are API misuse Yoga asserts on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    UnknownNode(u32),
    UnknownConfig(u32),
    HasParent,
    HasMeasure,
    HasChildren,
    NotMeasured,
    MultiEdge,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownNode(n) => write!(f, "unknown flex node {n}"),
            Self::UnknownConfig(n) => write!(f, "unknown flex config {n}"),
            Self::HasParent => f.write_str("child already has a parent; remove it first"),
            Self::HasMeasure => f.write_str("cannot add a child to a node with a measure function"),
            Self::HasChildren => f.write_str("node with children cannot have a measure function or be reset"),
            Self::NotMeasured => f.write_str("only leaf nodes with custom measure functions should manually mark themselves as dirty"),
            Self::MultiEdge => f.write_str("cannot get layout properties of multi-edge shorthands"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// Nodes and configs of one host client.
#[derive(Debug)]
pub struct Tree {
    nodes: Vec<Option<Node>>,
    free_nodes: Vec<u32>,
    configs: Vec<Option<Config>>,
    free_configs: Vec<u32>,
    pub(crate) generation: u32,
}

impl Default for Tree {
    fn default() -> Self {
        Self::new()
    }
}

impl Tree {
    pub fn new() -> Self {
        Self { nodes: Vec::new(), free_nodes: Vec::new(), configs: vec![Some(Config::default())], free_configs: Vec::new(), generation: 0 }
    }

    pub const DEFAULT_CONFIG: ConfigId = ConfigId(0);

    // ------------------------------------------------------------ configs

    pub fn new_config(&mut self) -> ConfigId {
        let c = Some(Config::default());
        match self.free_configs.pop() {
            Some(i) => {
                self.configs[i as usize] = c;
                ConfigId(i)
            }
            None => {
                self.configs.push(c);
                ConfigId(self.configs.len() as u32 - 1)
            }
        }
    }

    /// Free a config; the default config is never freed.
    pub fn free_config(&mut self, id: ConfigId) -> Result<()> {
        self.config(id)?;
        if id != Self::DEFAULT_CONFIG {
            self.configs[id.0 as usize] = None;
            self.free_configs.push(id.0);
        }
        Ok(())
    }

    pub fn config(&self, id: ConfigId) -> Result<&Config> {
        self.configs.get(id.0 as usize).and_then(Option::as_ref).ok_or(Error::UnknownConfig(id.0))
    }

    pub fn config_mut(&mut self, id: ConfigId) -> Result<&mut Config> {
        self.configs.get_mut(id.0 as usize).and_then(Option::as_mut).ok_or(Error::UnknownConfig(id.0))
    }

    pub fn config_count(&self) -> usize {
        self.configs.iter().flatten().count()
    }

    // -------------------------------------------------------------- nodes

    /// `YGNodeSetConfig`: the node lays out with another configuration.
    pub fn set_config(&mut self, id: NodeId, config: ConfigId) -> Result<()> {
        self.config(config)?;
        self.node_mut(id)?.config = config;
        Ok(())
    }

    pub fn new_node(&mut self, config: ConfigId) -> Result<NodeId> {
        let web = self.config(config)?.use_web_defaults;
        let n = Some(Node::new(config, web));
        Ok(match self.free_nodes.pop() {
            Some(i) => {
                self.nodes[i as usize] = n;
                NodeId(i)
            }
            None => {
                self.nodes.push(n);
                NodeId(self.nodes.len() as u32 - 1)
            }
        })
    }

    /// Detach a node from its parent and children and release it.
    pub fn free_node(&mut self, id: NodeId) -> Result<()> {
        if let Some(p) = self.node(id)?.parent {
            self.remove_child(p, id)?;
        }
        for c in std::mem::take(&mut self.node_mut(id)?.children) {
            self.node_mut(c)?.parent = None;
        }
        self.nodes[id.0 as usize] = None;
        self.free_nodes.push(id.0);
        Ok(())
    }

    /// Reset a detached leaf to defaults, keeping its config.
    pub fn reset_node(&mut self, id: NodeId) -> Result<()> {
        let n = self.node(id)?;
        if !n.children.is_empty() {
            return Err(Error::HasChildren);
        }
        if n.parent.is_some() {
            return Err(Error::HasParent);
        }
        let config = n.config;
        let web = self.config(config)?.use_web_defaults;
        *self.node_mut(id)? = Node::new(config, web);
        Ok(())
    }

    pub fn node(&self, id: NodeId) -> Result<&Node> {
        self.nodes.get(id.0 as usize).and_then(Option::as_ref).ok_or(Error::UnknownNode(id.0))
    }

    pub fn node_mut(&mut self, id: NodeId) -> Result<&mut Node> {
        self.nodes.get_mut(id.0 as usize).and_then(Option::as_mut).ok_or(Error::UnknownNode(id.0))
    }

    pub(crate) fn n(&self, id: NodeId) -> &Node {
        self.nodes[id.0 as usize].as_ref().expect("live flex node")
    }

    pub(crate) fn nm(&mut self, id: NodeId) -> &mut Node {
        self.nodes[id.0 as usize].as_mut().expect("live flex node")
    }

    pub fn node_count(&self) -> usize {
        self.nodes.iter().flatten().count()
    }

    pub fn insert_child(&mut self, node: NodeId, child: NodeId, index: usize) -> Result<()> {
        if self.node(child)?.parent.is_some() {
            return Err(Error::HasParent);
        }
        if self.node(node)?.has_measure {
            return Err(Error::HasMeasure);
        }
        let n = self.node_mut(node)?;
        let index = index.min(n.children.len());
        n.children.insert(index, child);
        self.nm(child).parent = Some(node);
        self.mark_dirty_internal(node);
        Ok(())
    }

    pub fn remove_child(&mut self, node: NodeId, child: NodeId) -> Result<()> {
        self.node(child)?;
        let n = self.node_mut(node)?;
        if let Some(i) = n.children.iter().position(|&c| c == child) {
            n.children.remove(i);
            let c = self.nm(child);
            c.layout = Layout::default();
            c.parent = None;
            self.mark_dirty_internal(node);
        }
        Ok(())
    }

    pub fn child_count(&self, node: NodeId) -> Result<usize> {
        Ok(self.node(node)?.children.len())
    }

    pub(crate) fn mark_dirty_internal(&mut self, mut id: NodeId) {
        loop {
            let n = self.nm(id);
            if n.is_dirty {
                return;
            }
            n.is_dirty = true;
            n.layout.computed_flex_basis = f32::NAN;
            match n.parent {
                Some(p) => id = p,
                None => return,
            }
        }
    }

    /// Mark a measured leaf dirty (Yoga asserts on other nodes).
    pub fn mark_dirty(&mut self, id: NodeId) -> Result<()> {
        if !self.node(id)?.has_measure {
            return Err(Error::NotMeasured);
        }
        self.mark_dirty_internal(id);
        Ok(())
    }

    /// Mark any node dirty, for hosts that keep the dirty state themselves.
    pub fn invalidate(&mut self, id: NodeId) -> Result<()> {
        self.node(id)?;
        self.mark_dirty_internal(id);
        Ok(())
    }

    /// Free a detached node and everything below it.
    pub fn free_subtree(&mut self, id: NodeId, mut freed: impl FnMut(NodeId)) -> Result<()> {
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            stack.extend(self.node(id)?.children.iter().copied());
            self.free_node(id)?;
            freed(id);
        }
        Ok(())
    }

    /// Enable or disable the host measure callback; measured nodes round
    /// as text.
    pub fn set_measure(&mut self, id: NodeId, enabled: bool) -> Result<()> {
        let n = self.node_mut(id)?;
        if enabled && !n.children.is_empty() {
            return Err(Error::HasChildren);
        }
        n.has_measure = enabled;
        n.node_type = if enabled { NodeType::Text } else { NodeType::Default };
        Ok(())
    }

    pub fn set_baseline(&mut self, id: NodeId, enabled: bool) -> Result<()> {
        self.node_mut(id)?.has_baseline = enabled;
        Ok(())
    }

    /// Change a style through `f`, marking the node dirty when it changed.
    pub fn update_style(&mut self, id: NodeId, f: impl FnOnce(&mut Style)) -> Result<()> {
        let n = self.node_mut(id)?;
        let before = n.style.clone();
        f(&mut n.style);
        if !n.style.same(&before) {
            self.mark_dirty_internal(id);
        }
        Ok(())
    }

    pub fn copy_style(&mut self, dst: NodeId, src: NodeId) -> Result<()> {
        let style = self.node(src)?.style.clone();
        self.update_style(dst, |s| *s = style)
    }

    // ---------------------------------------------------- style queries

    /// `YGNodeStyleGetFlexGrow`.
    pub fn style_flex_grow(&self, id: NodeId) -> Result<f32> {
        let g = self.node(id)?.style.flex_grow;
        Ok(if g.is_nan() { 0.0 } else { g })
    }

    /// `YGNodeStyleGetFlexShrink`.
    pub fn style_flex_shrink(&self, id: NodeId) -> Result<f32> {
        let n = self.node(id)?;
        let web = self.config(n.config)?.use_web_defaults;
        Ok(if n.style.flex_shrink.is_nan() { if web { 1.0 } else { 0.0 } } else { n.style.flex_shrink })
    }

    /// `YGNodeStyleGetBorder`: undefined edges read NaN.
    pub fn style_border(&self, id: NodeId, edge: Edge) -> Result<f32> {
        let b = self.node(id)?.style.border[edge as usize];
        Ok(if b.unit == Unit::Undefined { f32::NAN } else { b.value })
    }

    // --------------------------------------------------- layout queries

    /// Resolved layout margin/padding/border of a physical or logical edge.
    fn layout_edge(&self, id: NodeId, edge: Edge, pick: impl Fn(&Layout) -> &[f32; 6]) -> Result<f32> {
        let l = &self.node(id)?.layout;
        let v = pick(l);
        let rtl = l.direction == Direction::Rtl;
        Ok(match edge {
            Edge::Left => v[if rtl { Edge::End } else { Edge::Start } as usize],
            Edge::Right => v[if rtl { Edge::Start } else { Edge::End } as usize],
            Edge::Top | Edge::Bottom | Edge::Start | Edge::End => v[edge as usize],
            _ => return Err(Error::MultiEdge),
        })
    }

    pub fn layout_margin(&self, id: NodeId, edge: Edge) -> Result<f32> {
        self.layout_edge(id, edge, |l| &l.margin)
    }

    pub fn layout_padding(&self, id: NodeId, edge: Edge) -> Result<f32> {
        self.layout_edge(id, edge, |l| &l.padding)
    }

    pub fn layout_border(&self, id: NodeId, edge: Edge) -> Result<f32> {
        self.layout_edge(id, edge, |l| &l.border)
    }

    /// `YGNodePrint`-style dump of layout, style and/or children
    /// (`options` bits: 1 layout, 2 style, 4 children).
    pub fn print(&self, id: NodeId, options: i32) -> Result<String> {
        let mut out = String::new();
        self.print_into(id, options, 0, &mut out)?;
        Ok(out)
    }

    fn print_into(&self, id: NodeId, options: i32, depth: usize, out: &mut String) -> Result<()> {
        use std::fmt::Write;
        let n = self.node(id)?;
        let pad = "  ".repeat(depth);
        let _ = write!(out, "{pad}<div ");
        if options & 1 != 0 {
            let l = &n.layout;
            let _ = write!(out, "layout=\"width: {}; height: {}; top: {}; left: {};\" ", l.dimensions[0], l.dimensions[1], l.position[1], l.position[0]);
        }
        if options & 2 != 0 {
            let _ = write!(out, "style=\"{}\" ", n.style.describe());
        }
        if n.has_measure {
            let _ = write!(out, "has-custom-measure=\"true\"");
        }
        let _ = write!(out, ">");
        if options & 4 != 0 && !n.children.is_empty() {
            for &c in &n.children {
                out.push('\n');
                self.print_into(c, options, depth + 1, out)?;
            }
            let _ = write!(out, "\n{pad}");
        }
        let _ = write!(out, "</div>");
        Ok(())
    }

    /// `YGNodeCalculateLayout`.
    pub fn calculate_layout(&mut self, root: NodeId, parent_width: f32, parent_height: f32, direction: Direction, callbacks: &mut dyn Callbacks) -> Result<()> {
        self.node(root)?;
        layout::calculate(self, root, parent_width, parent_height, direction, callbacks);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
