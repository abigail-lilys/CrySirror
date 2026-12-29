// SPDX-License-Identifier: MPL-2.0
//! Yoga 1.x layout: `YGNodeCalculateLayout`, `YGLayoutNodeInternal` (with
//! its layout/measurement cache) and `YGNodelayoutImpl` steps 1–11, then
//! pixel-grid rounding. Function names follow the Yoga originals.
use crate::{Callbacks, CachedMeasurement, Layout, MAX_CACHED, NodeId, Tree};
use crate::style::*;

type Axis = FlexDirection;

const WIDTH: usize = 0;
const HEIGHT: usize = 1;

fn undefined(v: f32) -> bool {
    v.is_nan()
}

/// `fmaxf`/`fminf`: a NaN operand yields the other operand.
fn fmax(a: f32, b: f32) -> f32 {
    a.max(b)
}

fn fmin(a: f32, b: f32) -> f32 {
    a.min(b)
}

/// `YGFloatsEqual`.
fn floats_equal(a: f32, b: f32) -> bool {
    if undefined(a) { undefined(b) } else { (a - b).abs() < 0.0001 }
}

fn is_row(a: Axis) -> bool {
    matches!(a, Axis::Row | Axis::RowReverse)
}

fn is_column(a: Axis) -> bool {
    matches!(a, Axis::Column | Axis::ColumnReverse)
}

/// Leading edge of an axis (`leading[]`).
fn leading(a: Axis) -> Edge {
    match a {
        Axis::Column => Edge::Top,
        Axis::ColumnReverse => Edge::Bottom,
        Axis::Row => Edge::Left,
        Axis::RowReverse => Edge::Right,
    }
}

fn trailing(a: Axis) -> Edge {
    match a {
        Axis::Column => Edge::Bottom,
        Axis::ColumnReverse => Edge::Top,
        Axis::Row => Edge::Right,
        Axis::RowReverse => Edge::Left,
    }
}

/// `pos[]` equals `leading[]` in Yoga.
fn pos(a: Axis) -> usize {
    leading(a) as usize
}

fn dim(a: Axis) -> usize {
    if is_row(a) { WIDTH } else { HEIGHT }
}

fn resolve_flex_direction(fd: Axis, dir: Direction) -> Axis {
    if dir == Direction::Rtl {
        match fd {
            Axis::Row => return Axis::RowReverse,
            Axis::RowReverse => return Axis::Row,
            _ => {}
        }
    }
    fd
}

fn flex_direction_cross(fd: Axis, dir: Direction) -> Axis {
    if is_column(fd) { resolve_flex_direction(Axis::Row, dir) } else { Axis::Column }
}

/// `YGComputedEdgeValue`.
fn computed_edge(edges: &[Value; 9], edge: Edge, default: Value) -> Value {
    if edges[edge as usize].is_defined() {
        return edges[edge as usize];
    }
    if matches!(edge, Edge::Top | Edge::Bottom) && edges[Edge::Vertical as usize].is_defined() {
        return edges[Edge::Vertical as usize];
    }
    if matches!(edge, Edge::Left | Edge::Right | Edge::Start | Edge::End) && edges[Edge::Horizontal as usize].is_defined() {
        return edges[Edge::Horizontal as usize];
    }
    if edges[Edge::All as usize].is_defined() {
        return edges[Edge::All as usize];
    }
    if matches!(edge, Edge::Start | Edge::End) {
        return Value::UNDEFINED;
    }
    default
}

struct Ctx<'a> {
    tree: &'a mut Tree,
    cb: &'a mut dyn Callbacks,
}

impl Ctx<'_> {
    fn s(&self, n: NodeId) -> &Style {
        &self.tree.n(n).style
    }

    fn l(&self, n: NodeId) -> &Layout {
        &self.tree.n(n).layout
    }

    fn lm(&mut self, n: NodeId) -> &mut Layout {
        &mut self.tree.nm(n).layout
    }

    fn web(&self, n: NodeId) -> bool {
        self.tree.config(self.tree.n(n).config).map(|c| c.use_web_defaults).unwrap_or(false)
    }

    // ------------------------------------------------ margins and padding

    fn margin_leading_value(&self, n: NodeId, axis: Axis) -> Value {
        let s = self.s(n);
        if is_row(axis) && s.margin[Edge::Start as usize].is_defined() {
            s.margin[Edge::Start as usize]
        } else {
            s.margin[leading(axis) as usize]
        }
    }

    fn margin_trailing_value(&self, n: NodeId, axis: Axis) -> Value {
        let s = self.s(n);
        if is_row(axis) && s.margin[Edge::End as usize].is_defined() {
            s.margin[Edge::End as usize]
        } else {
            s.margin[trailing(axis) as usize]
        }
    }

    fn leading_margin(&self, n: NodeId, axis: Axis, width: f32) -> f32 {
        let s = self.s(n);
        if is_row(axis) && s.margin[Edge::Start as usize].is_defined() {
            return s.margin[Edge::Start as usize].resolve_margin(width);
        }
        computed_edge(&s.margin, leading(axis), Value::ZERO).resolve_margin(width)
    }

    fn trailing_margin(&self, n: NodeId, axis: Axis, width: f32) -> f32 {
        let s = self.s(n);
        if is_row(axis) && s.margin[Edge::End as usize].is_defined() {
            return s.margin[Edge::End as usize].resolve_margin(width);
        }
        computed_edge(&s.margin, trailing(axis), Value::ZERO).resolve_margin(width)
    }

    fn margin_for_axis(&self, n: NodeId, axis: Axis, width: f32) -> f32 {
        self.leading_margin(n, axis, width) + self.trailing_margin(n, axis, width)
    }

    fn leading_padding(&self, n: NodeId, axis: Axis, width: f32) -> f32 {
        let s = self.s(n);
        if is_row(axis) && s.padding[Edge::Start as usize].is_defined() && s.padding[Edge::Start as usize].resolve(width) >= 0.0 {
            return s.padding[Edge::Start as usize].resolve(width);
        }
        fmax(computed_edge(&s.padding, leading(axis), Value::ZERO).resolve(width), 0.0)
    }

    fn trailing_padding(&self, n: NodeId, axis: Axis, width: f32) -> f32 {
        let s = self.s(n);
        if is_row(axis) && s.padding[Edge::End as usize].is_defined() && s.padding[Edge::End as usize].resolve(width) >= 0.0 {
            return s.padding[Edge::End as usize].resolve(width);
        }
        fmax(computed_edge(&s.padding, trailing(axis), Value::ZERO).resolve(width), 0.0)
    }

    fn leading_border(&self, n: NodeId, axis: Axis) -> f32 {
        let s = self.s(n);
        if is_row(axis) && s.border[Edge::Start as usize].is_defined() && s.border[Edge::Start as usize].value >= 0.0 {
            return s.border[Edge::Start as usize].value;
        }
        fmax(computed_edge(&s.border, leading(axis), Value::ZERO).value, 0.0)
    }

    fn trailing_border(&self, n: NodeId, axis: Axis) -> f32 {
        let s = self.s(n);
        if is_row(axis) && s.border[Edge::End as usize].is_defined() && s.border[Edge::End as usize].value >= 0.0 {
            return s.border[Edge::End as usize].value;
        }
        fmax(computed_edge(&s.border, trailing(axis), Value::ZERO).value, 0.0)
    }

    fn leading_padding_and_border(&self, n: NodeId, axis: Axis, width: f32) -> f32 {
        self.leading_padding(n, axis, width) + self.leading_border(n, axis)
    }

    fn trailing_padding_and_border(&self, n: NodeId, axis: Axis, width: f32) -> f32 {
        self.trailing_padding(n, axis, width) + self.trailing_border(n, axis)
    }

    fn padding_and_border_for_axis(&self, n: NodeId, axis: Axis, width: f32) -> f32 {
        self.leading_padding_and_border(n, axis, width) + self.trailing_padding_and_border(n, axis, width)
    }

    // ----------------------------------------------------------- position

    fn is_leading_pos_defined(&self, n: NodeId, axis: Axis) -> bool {
        let s = self.s(n);
        (is_row(axis) && computed_edge(&s.position, Edge::Start, Value::UNDEFINED).is_defined()) || computed_edge(&s.position, leading(axis), Value::UNDEFINED).is_defined()
    }

    fn is_trailing_pos_defined(&self, n: NodeId, axis: Axis) -> bool {
        let s = self.s(n);
        (is_row(axis) && computed_edge(&s.position, Edge::End, Value::UNDEFINED).is_defined()) || computed_edge(&s.position, trailing(axis), Value::UNDEFINED).is_defined()
    }

    fn leading_position(&self, n: NodeId, axis: Axis, size: f32) -> f32 {
        let s = self.s(n);
        if is_row(axis) {
            let v = computed_edge(&s.position, Edge::Start, Value::UNDEFINED);
            if v.is_defined() {
                return v.resolve(size);
            }
        }
        let v = computed_edge(&s.position, leading(axis), Value::UNDEFINED);
        if v.is_defined() { v.resolve(size) } else { 0.0 }
    }

    fn trailing_position(&self, n: NodeId, axis: Axis, size: f32) -> f32 {
        let s = self.s(n);
        if is_row(axis) {
            let v = computed_edge(&s.position, Edge::End, Value::UNDEFINED);
            if v.is_defined() {
                return v.resolve(size);
            }
        }
        let v = computed_edge(&s.position, trailing(axis), Value::UNDEFINED);
        if v.is_defined() { v.resolve(size) } else { 0.0 }
    }

    fn relative_position(&self, n: NodeId, axis: Axis, size: f32) -> f32 {
        if self.is_leading_pos_defined(n, axis) { self.leading_position(n, axis, size) } else { -self.trailing_position(n, axis, size) }
    }

    /// `YGNodeSetPosition`.
    fn set_position(&mut self, n: NodeId, direction: Direction, main_size: f32, cross_size: f32, parent_width: f32) {
        let dir = if self.tree.n(n).parent.is_some() { direction } else { Direction::Ltr };
        let main = resolve_flex_direction(self.s(n).flex_direction, dir);
        let cross = flex_direction_cross(main, dir);
        let rel_main = self.relative_position(n, main, main_size);
        let rel_cross = self.relative_position(n, cross, cross_size);
        let lm = self.leading_margin(n, main, parent_width) + rel_main;
        let tm = self.trailing_margin(n, main, parent_width) + rel_main;
        let lc = self.leading_margin(n, cross, parent_width) + rel_cross;
        let tc = self.trailing_margin(n, cross, parent_width) + rel_cross;
        let l = self.lm(n);
        l.position[leading(main) as usize] = lm;
        l.position[trailing(main) as usize] = tm;
        l.position[leading(cross) as usize] = lc;
        l.position[trailing(cross) as usize] = tc;
    }

    // ------------------------------------------------- dimensions, flex

    fn resolve_dimensions(&mut self, n: NodeId) {
        let node = self.tree.nm(n);
        for d in [WIDTH, HEIGHT] {
            let s = &node.style;
            node.resolved_dimensions[d] = if !matches!(s.max_dimensions[d].unit, Unit::Undefined | Unit::Auto) && s.max_dimensions[d].same(&s.min_dimensions[d]) { s.max_dimensions[d] } else { s.dimensions[d] };
        }
    }

    fn is_style_dim_defined(&self, n: NodeId, axis: Axis, parent_size: f32) -> bool {
        let v = self.tree.n(n).resolved_dimensions[dim(axis)];
        !(matches!(v.unit, Unit::Auto | Unit::Undefined) || (v.unit == Unit::Point && v.value < 0.0) || (v.unit == Unit::Percent && (v.value < 0.0 || undefined(parent_size))))
    }

    fn is_layout_dim_defined(&self, n: NodeId, axis: Axis) -> bool {
        let v = self.l(n).measured_dimensions[dim(axis)];
        !undefined(v) && v >= 0.0
    }

    fn dim_with_margin(&self, n: NodeId, axis: Axis, width: f32) -> f32 {
        self.l(n).measured_dimensions[dim(axis)] + self.leading_margin(n, axis, width) + self.trailing_margin(n, axis, width)
    }

    fn resolve_flex_grow(&self, n: NodeId) -> f32 {
        let node = self.tree.n(n);
        if node.parent.is_none() {
            return 0.0;
        }
        if !undefined(node.style.flex_grow) {
            return node.style.flex_grow;
        }
        if !undefined(node.style.flex) && node.style.flex > 0.0 {
            return node.style.flex;
        }
        0.0
    }

    fn resolve_flex_shrink(&self, n: NodeId) -> f32 {
        let node = self.tree.n(n);
        if node.parent.is_none() {
            return 0.0;
        }
        if !undefined(node.style.flex_shrink) {
            return node.style.flex_shrink;
        }
        let web = self.web(n);
        if !web && !undefined(node.style.flex) && node.style.flex < 0.0 {
            return -node.style.flex;
        }
        if web { 1.0 } else { 0.0 }
    }

    fn resolve_flex_basis(&self, n: NodeId) -> Value {
        let s = self.s(n);
        if !matches!(s.flex_basis.unit, Unit::Auto | Unit::Undefined) {
            return s.flex_basis;
        }
        if !undefined(s.flex) && s.flex > 0.0 {
            return if self.web(n) { Value::AUTO } else { Value::ZERO };
        }
        Value::AUTO
    }

    fn is_flex(&self, n: NodeId) -> bool {
        self.s(n).position_type == PositionType::Relative && (self.resolve_flex_grow(n) != 0.0 || self.resolve_flex_shrink(n) != 0.0)
    }

    fn align_item(&self, node: NodeId, child: NodeId) -> Align {
        let cs = self.s(child);
        let align = if cs.align_self == Align::Auto { self.s(node).align_items } else { cs.align_self };
        if align == Align::Baseline && is_column(self.s(node).flex_direction) {
            return Align::FlexStart;
        }
        align
    }

    fn resolve_direction(&self, n: NodeId, parent: Direction) -> Direction {
        let d = self.s(n).direction;
        if d == Direction::Inherit {
            if parent != Direction::Inherit { parent } else { Direction::Ltr }
        } else {
            d
        }
    }

    fn bound_axis_within_min_and_max(&self, n: NodeId, axis: Axis, value: f32, axis_size: f32) -> f32 {
        let s = self.s(n);
        let (min, max) = (s.min_dimensions[dim(axis)].resolve(axis_size), s.max_dimensions[dim(axis)].resolve(axis_size));
        let mut b = value;
        if !undefined(max) && max >= 0.0 && b > max {
            b = max;
        }
        if !undefined(min) && min >= 0.0 && b < min {
            b = min;
        }
        b
    }

    fn bound_axis(&self, n: NodeId, axis: Axis, value: f32, axis_size: f32, width: f32) -> f32 {
        fmax(self.bound_axis_within_min_and_max(n, axis, value, axis_size), self.padding_and_border_for_axis(n, axis, width))
    }

    fn set_child_trailing_position(&mut self, node: NodeId, child: NodeId, axis: Axis) {
        let size = self.l(child).measured_dimensions[dim(axis)];
        let v = self.l(node).measured_dimensions[dim(axis)] - size - self.l(child).position[pos(axis)];
        self.lm(child).position[trailing(axis) as usize] = v;
    }

    fn constrain_max_size_for_mode(&self, n: NodeId, axis: Axis, parent_axis_size: f32, parent_width: f32, mode: &mut MeasureMode, size: &mut f32) {
        let max = self.s(n).max_dimensions[dim(axis)].resolve(parent_axis_size) + self.margin_for_axis(n, axis, parent_width);
        match mode {
            MeasureMode::Exactly | MeasureMode::AtMost => {
                if !(undefined(max) || *size < max) {
                    *size = max;
                }
            }
            MeasureMode::Undefined => {
                if !undefined(max) {
                    *mode = MeasureMode::AtMost;
                    *size = max;
                }
            }
        }
    }

    // ------------------------------------------------------- flex basis

    #[allow(clippy::too_many_arguments)]
    fn compute_flex_basis_for_child(&mut self, node: NodeId, child: NodeId, width: f32, width_mode: MeasureMode, height: f32, parent_width: f32, parent_height: f32, height_mode: MeasureMode, direction: Direction) {
        let main = resolve_flex_direction(self.s(node).flex_direction, direction);
        let main_row = is_row(main);
        let main_size = if main_row { width } else { height };
        let main_parent = if main_row { parent_width } else { parent_height };
        let basis = self.resolve_flex_basis(child).resolve(main_parent);
        let row_def = self.is_style_dim_defined(child, Axis::Row, parent_width);
        let col_def = self.is_style_dim_defined(child, Axis::Column, parent_height);
        let web_flex_basis = self.tree.config(self.tree.n(child).config).map(|c| c.web_flex_basis).unwrap_or(false);
        let generation = self.tree.generation;
        if !undefined(basis) && !undefined(main_size) {
            let l = self.l(child);
            if undefined(l.computed_flex_basis) || (web_flex_basis && l.computed_flex_basis_generation != generation) {
                let v = fmax(basis, self.padding_and_border_for_axis(child, main, parent_width));
                self.lm(child).computed_flex_basis = v;
            }
        } else if main_row && row_def {
            let v = fmax(self.tree.n(child).resolved_dimensions[WIDTH].resolve(parent_width), self.padding_and_border_for_axis(child, Axis::Row, parent_width));
            self.lm(child).computed_flex_basis = v;
        } else if !main_row && col_def {
            let v = fmax(self.tree.n(child).resolved_dimensions[HEIGHT].resolve(parent_height), self.padding_and_border_for_axis(child, Axis::Column, parent_width));
            self.lm(child).computed_flex_basis = v;
        } else {
            let (mut cw, mut ch) = (f32::NAN, f32::NAN);
            let (mut cwm, mut chm) = (MeasureMode::Undefined, MeasureMode::Undefined);
            let margin_row = self.margin_for_axis(child, Axis::Row, parent_width);
            let margin_col = self.margin_for_axis(child, Axis::Column, parent_width);
            if row_def {
                cw = self.tree.n(child).resolved_dimensions[WIDTH].resolve(parent_width) + margin_row;
                cwm = MeasureMode::Exactly;
            }
            if col_def {
                ch = self.tree.n(child).resolved_dimensions[HEIGHT].resolve(parent_height) + margin_col;
                chm = MeasureMode::Exactly;
            }
            // Browsers ignore 'overflow' here except scroll on the main axis.
            let overflow = self.s(node).overflow;
            if (!main_row && overflow == Overflow::Scroll) || overflow != Overflow::Scroll {
                if undefined(cw) && !undefined(width) {
                    cw = width;
                    cwm = MeasureMode::AtMost;
                }
            }
            if (main_row && overflow == Overflow::Scroll) || overflow != Overflow::Scroll {
                if undefined(ch) && !undefined(height) {
                    ch = height;
                    chm = MeasureMode::AtMost;
                }
            }
            let ratio = self.s(child).aspect_ratio;
            if !undefined(ratio) {
                if !main_row && cwm == MeasureMode::Exactly {
                    ch = (cw - margin_row) / ratio;
                    chm = MeasureMode::Exactly;
                } else if main_row && chm == MeasureMode::Exactly {
                    cw = (ch - margin_col) * ratio;
                    cwm = MeasureMode::Exactly;
                }
            }
            // Stretch to the exact cross size when the child has none.
            let stretch = self.align_item(node, child) == Align::Stretch;
            let has_exact_width = !undefined(width) && width_mode == MeasureMode::Exactly;
            if !main_row && !row_def && has_exact_width && stretch && cwm != MeasureMode::Exactly {
                cw = width;
                cwm = MeasureMode::Exactly;
                if !undefined(ratio) {
                    ch = (cw - margin_row) / ratio;
                    chm = MeasureMode::Exactly;
                }
            }
            let has_exact_height = !undefined(height) && height_mode == MeasureMode::Exactly;
            if main_row && !col_def && has_exact_height && stretch && chm != MeasureMode::Exactly {
                ch = height;
                chm = MeasureMode::Exactly;
                if !undefined(ratio) {
                    cw = (ch - margin_col) * ratio;
                    cwm = MeasureMode::Exactly;
                }
            }
            self.constrain_max_size_for_mode(child, Axis::Row, parent_width, parent_width, &mut cwm, &mut cw);
            self.constrain_max_size_for_mode(child, Axis::Column, parent_height, parent_width, &mut chm, &mut ch);
            self.layout_node_internal(child, cw, ch, direction, cwm, chm, parent_width, parent_height, false);
            let v = fmax(self.l(child).measured_dimensions[dim(main)], self.padding_and_border_for_axis(child, main, parent_width));
            self.lm(child).computed_flex_basis = v;
        }
        self.lm(child).computed_flex_basis_generation = generation;
    }

    // --------------------------------------------------- absolute child

    fn absolute_layout_child(&mut self, node: NodeId, child: NodeId, width: f32, width_mode: MeasureMode, height: f32, direction: Direction) {
        let main = resolve_flex_direction(self.s(node).flex_direction, direction);
        let cross = flex_direction_cross(main, direction);
        let main_row = is_row(main);
        let (mut cw, mut ch) = (f32::NAN, f32::NAN);
        let margin_row = self.margin_for_axis(child, Axis::Row, width);
        let margin_col = self.margin_for_axis(child, Axis::Column, width);
        if self.is_style_dim_defined(child, Axis::Row, width) {
            cw = self.tree.n(child).resolved_dimensions[WIDTH].resolve(width) + margin_row;
        } else if self.is_leading_pos_defined(child, Axis::Row) && self.is_trailing_pos_defined(child, Axis::Row) {
            cw = self.l(node).measured_dimensions[WIDTH] - (self.leading_border(node, Axis::Row) + self.trailing_border(node, Axis::Row)) - (self.leading_position(child, Axis::Row, width) + self.trailing_position(child, Axis::Row, width));
            cw = self.bound_axis(child, Axis::Row, cw, width, width);
        }
        if self.is_style_dim_defined(child, Axis::Column, height) {
            ch = self.tree.n(child).resolved_dimensions[HEIGHT].resolve(height) + margin_col;
        } else if self.is_leading_pos_defined(child, Axis::Column) && self.is_trailing_pos_defined(child, Axis::Column) {
            ch = self.l(node).measured_dimensions[HEIGHT] - (self.leading_border(node, Axis::Column) + self.trailing_border(node, Axis::Column)) - (self.leading_position(child, Axis::Column, height) + self.trailing_position(child, Axis::Column, height));
            ch = self.bound_axis(child, Axis::Column, ch, height, width);
        }
        // Exactly one dimension defined: derive the other from the ratio.
        let ratio = self.s(child).aspect_ratio;
        if undefined(cw) ^ undefined(ch) && !undefined(ratio) {
            if undefined(cw) {
                cw = margin_row + (ch - margin_col) * ratio;
            } else if undefined(ch) {
                ch = margin_col + (cw - margin_row) / ratio;
            }
        }
        if undefined(cw) || undefined(ch) {
            let mut cwm = if undefined(cw) { MeasureMode::Undefined } else { MeasureMode::Exactly };
            let chm = if undefined(ch) { MeasureMode::Undefined } else { MeasureMode::Exactly };
            // Constrain to the parent so text can wrap, as browsers do.
            if !main_row && undefined(cw) && width_mode != MeasureMode::Undefined && width > 0.0 {
                cw = width;
                cwm = MeasureMode::AtMost;
            }
            self.layout_node_internal(child, cw, ch, direction, cwm, chm, cw, ch, false);
            cw = self.l(child).measured_dimensions[WIDTH] + self.margin_for_axis(child, Axis::Row, width);
            ch = self.l(child).measured_dimensions[HEIGHT] + self.margin_for_axis(child, Axis::Column, width);
        }
        self.layout_node_internal(child, cw, ch, direction, MeasureMode::Exactly, MeasureMode::Exactly, cw, ch, true);

        let node_main = self.l(node).measured_dimensions[dim(main)];
        let child_main = self.l(child).measured_dimensions[dim(main)];
        if self.is_trailing_pos_defined(child, main) && !self.is_leading_pos_defined(child, main) {
            let v = node_main - child_main - self.trailing_border(node, main) - self.trailing_margin(child, main, width) - self.trailing_position(child, main, if main_row { width } else { height });
            self.lm(child).position[leading(main) as usize] = v;
        } else if !self.is_leading_pos_defined(child, main) && self.s(node).justify_content == Justify::Center {
            self.lm(child).position[leading(main) as usize] = (node_main - child_main) / 2.0;
        } else if !self.is_leading_pos_defined(child, main) && self.s(node).justify_content == Justify::FlexEnd {
            self.lm(child).position[leading(main) as usize] = node_main - child_main;
        }

        let node_cross = self.l(node).measured_dimensions[dim(cross)];
        let child_cross = self.l(child).measured_dimensions[dim(cross)];
        let align = self.align_item(node, child);
        if self.is_trailing_pos_defined(child, cross) && !self.is_leading_pos_defined(child, cross) {
            let v = node_cross - child_cross - self.trailing_border(node, cross) - self.trailing_margin(child, cross, width) - self.trailing_position(child, cross, if main_row { height } else { width });
            self.lm(child).position[leading(cross) as usize] = v;
        } else if !self.is_leading_pos_defined(child, cross) && align == Align::Center {
            self.lm(child).position[leading(cross) as usize] = (node_cross - child_cross) / 2.0;
        } else if !self.is_leading_pos_defined(child, cross) && ((align == Align::FlexEnd) ^ (self.s(node).flex_wrap == Wrap::WrapReverse)) {
            self.lm(child).position[leading(cross) as usize] = node_cross - child_cross;
        }
    }

    // ---------------------------------------------------- leaf sizing

    #[allow(clippy::too_many_arguments)]
    fn with_measure_func_set_measured_dimensions(&mut self, n: NodeId, aw: f32, ah: f32, wm: MeasureMode, hm: MeasureMode, pw: f32, ph: f32) {
        let pb_row = self.padding_and_border_for_axis(n, Axis::Row, aw);
        let pb_col = self.padding_and_border_for_axis(n, Axis::Column, aw);
        let m_row = self.margin_for_axis(n, Axis::Row, aw);
        let m_col = self.margin_for_axis(n, Axis::Column, aw);
        // Never measure with a negative size.
        let iw = if undefined(aw) { aw } else { fmax(0.0, aw - m_row - pb_row) };
        let ih = if undefined(ah) { ah } else { fmax(0.0, ah - m_col - pb_col) };
        let (w, h) = if wm == MeasureMode::Exactly && hm == MeasureMode::Exactly {
            (self.bound_axis(n, Axis::Row, aw - m_row, pw, pw), self.bound_axis(n, Axis::Column, ah - m_col, ph, pw))
        } else {
            let size = self.cb.measure(n, iw, wm, ih, hm);
            let w = if matches!(wm, MeasureMode::Undefined | MeasureMode::AtMost) { size.width + pb_row } else { aw - m_row };
            let h = if matches!(hm, MeasureMode::Undefined | MeasureMode::AtMost) { size.height + pb_col } else { ah - m_col };
            (self.bound_axis(n, Axis::Row, w, aw, aw), self.bound_axis(n, Axis::Column, h, ah, aw))
        };
        self.lm(n).measured_dimensions = [w, h];
    }

    #[allow(clippy::too_many_arguments)]
    fn empty_container_set_measured_dimensions(&mut self, n: NodeId, aw: f32, ah: f32, wm: MeasureMode, hm: MeasureMode, pw: f32, ph: f32) {
        let pb_row = self.padding_and_border_for_axis(n, Axis::Row, pw);
        let pb_col = self.padding_and_border_for_axis(n, Axis::Column, pw);
        let m_row = self.margin_for_axis(n, Axis::Row, pw);
        let m_col = self.margin_for_axis(n, Axis::Column, pw);
        let w = self.bound_axis(n, Axis::Row, if matches!(wm, MeasureMode::Undefined | MeasureMode::AtMost) { pb_row } else { aw - m_row }, pw, pw);
        let h = self.bound_axis(n, Axis::Column, if matches!(hm, MeasureMode::Undefined | MeasureMode::AtMost) { pb_col } else { ah - m_col }, ph, pw);
        self.lm(n).measured_dimensions = [w, h];
    }

    #[allow(clippy::too_many_arguments)]
    fn fixed_size_set_measured_dimensions(&mut self, n: NodeId, aw: f32, ah: f32, wm: MeasureMode, hm: MeasureMode, pw: f32, ph: f32) -> bool {
        if (wm == MeasureMode::AtMost && aw <= 0.0) || (hm == MeasureMode::AtMost && ah <= 0.0) || (wm == MeasureMode::Exactly && hm == MeasureMode::Exactly) {
            let m_col = self.margin_for_axis(n, Axis::Column, pw);
            let m_row = self.margin_for_axis(n, Axis::Row, pw);
            let w = self.bound_axis(n, Axis::Row, if undefined(aw) || (wm == MeasureMode::AtMost && aw < 0.0) { 0.0 } else { aw - m_row }, pw, pw);
            let h = self.bound_axis(n, Axis::Column, if undefined(ah) || (hm == MeasureMode::AtMost && ah < 0.0) { 0.0 } else { ah - m_col }, ph, pw);
            self.lm(n).measured_dimensions = [w, h];
            return true;
        }
        false
    }

    fn zero_out_layout_recursively(&mut self, n: NodeId) {
        let node = self.tree.nm(n);
        node.layout = Layout::zeroed();
        node.has_new_layout = true;
        for c in node.children.clone() {
            self.zero_out_layout_recursively(c);
        }
    }

    // ---------------------------------------------------------- baseline

    fn baseline(&mut self, n: NodeId) -> f32 {
        if self.tree.n(n).has_baseline {
            let [w, h] = self.l(n).measured_dimensions;
            return self.cb.baseline(n, w, h);
        }
        let mut baseline_child = None;
        for &c in &self.tree.n(n).children {
            if self.tree.n(c).line_index > 0 {
                break;
            }
            if self.s(c).position_type == PositionType::Absolute {
                continue;
            }
            if self.align_item(n, c) == Align::Baseline {
                baseline_child = Some(c);
                break;
            }
            if baseline_child.is_none() {
                baseline_child = Some(c);
            }
        }
        match baseline_child {
            None => self.l(n).measured_dimensions[HEIGHT],
            Some(c) => self.baseline(c) + self.l(c).position[Edge::Top as usize],
        }
    }

    fn is_baseline_layout(&self, n: NodeId) -> bool {
        let s = self.s(n);
        if is_column(s.flex_direction) {
            return false;
        }
        if s.align_items == Align::Baseline {
            return true;
        }
        self.tree.n(n).children.iter().any(|&c| self.s(c).position_type == PositionType::Relative && self.s(c).align_self == Align::Baseline)
    }

    // -------------------------------------------------------- the cache

    /// `YGLayoutNodeInternal`: returns whether layout ran (not cached).
    #[allow(clippy::too_many_arguments)]
    fn layout_node_internal(&mut self, n: NodeId, aw: f32, ah: f32, parent_direction: Direction, wm: MeasureMode, hm: MeasureMode, pw: f32, ph: f32, perform_layout: bool) -> bool {
        let generation = self.tree.generation;
        let need_to_visit = {
            let node = self.tree.n(n);
            (node.is_dirty && node.layout.generation_count != generation) || node.layout.last_parent_direction != Some(parent_direction)
        };
        if need_to_visit {
            let l = self.lm(n);
            l.next_cached = 0;
            l.cached_layout.width_mode = None;
            l.cached_layout.height_mode = None;
            l.cached_layout.computed_width = -1.0;
            l.cached_layout.computed_height = -1.0;
        }

        enum Slot {
            Layout,
            Measurement(usize),
        }
        let mut cached = None;
        let scale = self.tree.config(self.tree.n(n).config).map(|c| c.point_scale_factor).unwrap_or(1.0);
        if self.tree.n(n).has_measure {
            let m_row = self.margin_for_axis(n, Axis::Row, pw);
            let m_col = self.margin_for_axis(n, Axis::Column, pw);
            let l = self.l(n);
            if can_use_cached_measurement(wm, aw, hm, ah, &l.cached_layout, m_row, m_col, scale) {
                cached = Some(Slot::Layout);
            } else {
                for i in 0..l.next_cached {
                    if can_use_cached_measurement(wm, aw, hm, ah, &l.cached_measurements[i], m_row, m_col, scale) {
                        cached = Some(Slot::Measurement(i));
                        break;
                    }
                }
            }
        } else if perform_layout {
            let c = &self.l(n).cached_layout;
            if floats_equal(c.available_width, aw) && floats_equal(c.available_height, ah) && c.width_mode == Some(wm) && c.height_mode == Some(hm) {
                cached = Some(Slot::Layout);
            }
        } else {
            let l = self.l(n);
            for i in 0..l.next_cached {
                let c = &l.cached_measurements[i];
                if floats_equal(c.available_width, aw) && floats_equal(c.available_height, ah) && c.width_mode == Some(wm) && c.height_mode == Some(hm) {
                    cached = Some(Slot::Measurement(i));
                    break;
                }
            }
        }

        if !need_to_visit && let Some(slot) = &cached {
            let l = self.lm(n);
            let c = match slot {
                Slot::Layout => l.cached_layout,
                Slot::Measurement(i) => l.cached_measurements[*i],
            };
            l.measured_dimensions = [c.computed_width, c.computed_height];
        } else {
            self.layout_impl(n, aw, ah, parent_direction, wm, hm, pw, ph, perform_layout);
            let l = self.lm(n);
            l.last_parent_direction = Some(parent_direction);
            if cached.is_none() {
                if l.next_cached == MAX_CACHED {
                    l.next_cached = 0;
                }
                let entry = CachedMeasurement { available_width: aw, available_height: ah, width_mode: Some(wm), height_mode: Some(hm), computed_width: l.measured_dimensions[WIDTH], computed_height: l.measured_dimensions[HEIGHT] };
                if perform_layout {
                    l.cached_layout = entry;
                } else {
                    l.cached_measurements[l.next_cached] = entry;
                    l.next_cached += 1;
                }
            }
        }

        if perform_layout {
            let node = self.tree.nm(n);
            node.layout.dimensions = node.layout.measured_dimensions;
            node.has_new_layout = true;
            node.is_dirty = false;
        }
        self.lm(n).generation_count = generation;
        need_to_visit || cached.is_none()
    }

    // ------------------------------------------------------ the algorithm

    /// `YGNodelayoutImpl`.
    #[allow(clippy::too_many_arguments)]
    fn layout_impl(&mut self, node: NodeId, available_width: f32, available_height: f32, parent_direction: Direction, width_mode: MeasureMode, height_mode: MeasureMode, parent_width: f32, parent_height: f32, perform_layout: bool) {
        let direction = self.resolve_direction(node, parent_direction);
        self.lm(node).direction = direction;
        let flex_row = resolve_flex_direction(Axis::Row, direction);
        let flex_col = resolve_flex_direction(Axis::Column, direction);
        let (s, e, t, b) = (Edge::Start as usize, Edge::End as usize, Edge::Top as usize, Edge::Bottom as usize);
        let margins = [self.leading_margin(node, flex_row, parent_width), self.trailing_margin(node, flex_row, parent_width), self.leading_margin(node, flex_col, parent_width), self.trailing_margin(node, flex_col, parent_width)];
        let borders = [self.leading_border(node, flex_row), self.trailing_border(node, flex_row), self.leading_border(node, flex_col), self.trailing_border(node, flex_col)];
        let paddings = [self.leading_padding(node, flex_row, parent_width), self.trailing_padding(node, flex_row, parent_width), self.leading_padding(node, flex_col, parent_width), self.trailing_padding(node, flex_col, parent_width)];
        {
            let l = self.lm(node);
            for (i, edge) in [s, e, t, b].into_iter().enumerate() {
                l.margin[edge] = margins[i];
                l.border[edge] = borders[i];
                l.padding[edge] = paddings[i];
            }
        }

        if self.tree.n(node).has_measure {
            self.with_measure_func_set_measured_dimensions(node, available_width, available_height, width_mode, height_mode, parent_width, parent_height);
            return;
        }
        let children = self.tree.n(node).children.clone();
        if children.is_empty() {
            self.empty_container_set_measured_dimensions(node, available_width, available_height, width_mode, height_mode, parent_width, parent_height);
            return;
        }
        // Skip the algorithm when only measuring a node of known size.
        if !perform_layout && self.fixed_size_set_measured_dimensions(node, available_width, available_height, width_mode, height_mode, parent_width, parent_height) {
            return;
        }
        self.lm(node).had_overflow = false;

        // STEP 1: values for the remainder of the algorithm.
        let main = resolve_flex_direction(self.s(node).flex_direction, direction);
        let cross = flex_direction_cross(main, direction);
        let main_row = is_row(main);
        let justify = self.s(node).justify_content;
        let wrap = self.s(node).flex_wrap != Wrap::NoWrap;
        let main_parent = if main_row { parent_width } else { parent_height };
        let cross_parent = if main_row { parent_height } else { parent_width };

        let leading_pb_main = self.leading_padding_and_border(node, main, parent_width);
        let trailing_pb_main = self.trailing_padding_and_border(node, main, parent_width);
        let leading_pb_cross = self.leading_padding_and_border(node, cross, parent_width);
        let pb_main = self.padding_and_border_for_axis(node, main, parent_width);
        let pb_cross = self.padding_and_border_for_axis(node, cross, parent_width);

        let mut mode_main = if main_row { width_mode } else { height_mode };
        let mode_cross = if main_row { height_mode } else { width_mode };
        let pb_row = if main_row { pb_main } else { pb_cross };
        let pb_col = if main_row { pb_cross } else { pb_main };
        let m_row = self.margin_for_axis(node, Axis::Row, parent_width);
        let m_col = self.margin_for_axis(node, Axis::Column, parent_width);

        // STEP 2: available size in the main and cross directions.
        let st = self.s(node);
        let min_inner_width = st.min_dimensions[WIDTH].resolve(parent_width) - m_row - pb_row;
        let max_inner_width = st.max_dimensions[WIDTH].resolve(parent_width) - m_row - pb_row;
        let min_inner_height = st.min_dimensions[HEIGHT].resolve(parent_height) - m_col - pb_col;
        let max_inner_height = st.max_dimensions[HEIGHT].resolve(parent_height) - m_col - pb_col;
        let min_inner_main = if main_row { min_inner_width } else { min_inner_height };
        let max_inner_main = if main_row { max_inner_width } else { max_inner_height };

        // Max overrides the predefined dimension; min overrides both.
        let mut inner_width = available_width - m_row - pb_row;
        if !undefined(inner_width) {
            inner_width = fmax(fmin(inner_width, max_inner_width), min_inner_width);
        }
        let mut inner_height = available_height - m_col - pb_col;
        if !undefined(inner_height) {
            inner_height = fmax(fmin(inner_height, max_inner_height), min_inner_height);
        }
        let mut inner_main = if main_row { inner_width } else { inner_height };
        let inner_cross = if main_row { inner_height } else { inner_width };

        // A single child with both grow and shrink can use a zero basis
        // instead of being measured and then flexed to the free space.
        let mut single_flex_child = None;
        if mode_main == MeasureMode::Exactly {
            for &c in &children {
                if single_flex_child.is_some() {
                    if self.is_flex(c) {
                        single_flex_child = None;
                        break;
                    }
                } else if self.resolve_flex_grow(c) > 0.0 && self.resolve_flex_shrink(c) > 0.0 {
                    single_flex_child = Some(c);
                }
            }
        }

        // Space between the items of a line and between lines.
        let gap = |ctx: &Self, axis: Axis, size: f32| fmax(ctx.s(node).gap[dim(axis)].resolve(size), 0.0);
        let (gap_main, gap_cross) = (gap(self, main, inner_main), gap(self, cross, inner_cross));

        // STEP 3: flex basis for each item.
        let mut total_outer_flex_basis = 0.0;
        let mut flow_items = 0u32;
        let mut absolute_children = Vec::new();
        for &c in &children {
            if self.s(c).display == Display::None {
                self.zero_out_layout_recursively(c);
                let cn = self.tree.nm(c);
                cn.has_new_layout = true;
                cn.is_dirty = false;
                continue;
            }
            self.resolve_dimensions(c);
            if perform_layout {
                let child_direction = self.resolve_direction(c, direction);
                self.set_position(c, child_direction, inner_main, inner_cross, inner_width);
            }
            // Absolute children don't take part in flex layout.
            if self.s(c).position_type == PositionType::Absolute {
                absolute_children.push(c);
                continue;
            }
            if Some(c) == single_flex_child {
                let generation = self.tree.generation;
                let l = self.lm(c);
                l.computed_flex_basis_generation = generation;
                l.computed_flex_basis = 0.0;
            } else {
                self.compute_flex_basis_for_child(node, c, inner_width, width_mode, inner_height, inner_width, inner_height, height_mode, direction);
            }
            total_outer_flex_basis += self.l(c).computed_flex_basis + self.margin_for_axis(c, main, inner_width);
            if flow_items > 0 {
                total_outer_flex_basis += gap_main;
            }
            flow_items += 1;
        }
        let flex_basis_overflows = if mode_main == MeasureMode::Undefined { false } else { total_outer_flex_basis > inner_main };
        if wrap && flex_basis_overflows && mode_main == MeasureMode::AtMost {
            mode_main = MeasureMode::Exactly;
        }

        // STEP 4: collect flex items into flex lines.
        let child_count = children.len();
        let (mut start_of_line, mut end_of_line) = (0usize, 0usize);
        let mut line_count = 0u32;
        let mut total_line_cross_dim = 0.0f32;
        let mut max_line_main_dim = 0.0f32;
        while end_of_line < child_count {
            let mut items_on_line = 0u32;
            let mut size_consumed = 0.0f32;
            let mut size_consumed_with_min = 0.0f32;
            let mut total_flex_grow = 0.0f32;
            let mut total_flex_shrink_scaled = 0.0f32;
            let mut relative = Vec::new();
            let mut i = start_of_line;
            while i < child_count {
                let c = children[i];
                if self.s(c).display == Display::None {
                    i += 1;
                    end_of_line += 1;
                    continue;
                }
                self.tree.nm(c).line_index = line_count;
                if self.s(c).position_type != PositionType::Absolute {
                    let child_margin_main = self.margin_for_axis(c, main, inner_width);
                    let cs = self.s(c);
                    let with_max = fmin(cs.max_dimensions[dim(main)].resolve(main_parent), self.l(c).computed_flex_basis);
                    let with_min_max = fmax(cs.min_dimensions[dim(main)].resolve(main_parent), with_max);
                    // A wrapping line ends when the next item overflows it.
                    let gap = if items_on_line > 0 { gap_main } else { 0.0 };
                    if size_consumed_with_min + with_min_max + child_margin_main + gap > inner_main && wrap && items_on_line > 0 {
                        break;
                    }
                    size_consumed_with_min += with_min_max + child_margin_main + gap;
                    size_consumed += with_min_max + child_margin_main + gap;
                    items_on_line += 1;
                    if self.is_flex(c) {
                        total_flex_grow += self.resolve_flex_grow(c);
                        // Shrink is scaled by the item's basis.
                        total_flex_shrink_scaled += -self.resolve_flex_shrink(c) * self.l(c).computed_flex_basis;
                    }
                    relative.push(c);
                }
                i += 1;
                end_of_line += 1;
            }
            // Flex factors below 1 are floored to 1.
            if total_flex_grow > 0.0 && total_flex_grow < 1.0 {
                total_flex_grow = 1.0;
            }
            if total_flex_shrink_scaled > 0.0 && total_flex_shrink_scaled < 1.0 {
                total_flex_shrink_scaled = 1.0;
            }

            // No cross measurement needed: skip the flex step.
            let can_skip_flex = !perform_layout && mode_cross == MeasureMode::Exactly;
            let mut leading_main_dim = 0.0f32;
            let mut between_main_dim = 0.0f32;

            // STEP 5: resolve flexible lengths on the main axis. Without
            // an exact main size, respect the container's min and max.
            if mode_main != MeasureMode::Exactly {
                if !undefined(min_inner_main) && size_consumed < min_inner_main {
                    inner_main = min_inner_main;
                } else if !undefined(max_inner_main) && size_consumed > max_inner_main {
                    inner_main = max_inner_main;
                }
            }
            let mut remaining_free_space = 0.0f32;
            if !undefined(inner_main) {
                remaining_free_space = inner_main - size_consumed;
            } else if size_consumed < 0.0 {
                // Content-sized with negative content: the node allocates 0.
                remaining_free_space = -size_consumed;
            }
            let original_remaining_free_space = remaining_free_space;
            let mut delta_free_space = 0.0f32;

            if !can_skip_flex {
                // First pass: items whose min/max constraints trigger are
                // removed from the distribution.
                let mut delta_shrink = 0.0f32;
                let mut delta_grow = 0.0f32;
                for &c in &relative {
                    let cs = self.s(c);
                    let basis = fmin(cs.max_dimensions[dim(main)].resolve(main_parent), fmax(cs.min_dimensions[dim(main)].resolve(main_parent), self.l(c).computed_flex_basis));
                    if remaining_free_space < 0.0 {
                        let factor = -self.resolve_flex_shrink(c) * basis;
                        if factor != 0.0 {
                            let base = basis + remaining_free_space / total_flex_shrink_scaled * factor;
                            let bound = self.bound_axis(c, main, base, inner_main, inner_width);
                            if base != bound {
                                delta_free_space -= bound - basis;
                                delta_shrink -= factor;
                            }
                        }
                    } else if remaining_free_space > 0.0 {
                        let factor = self.resolve_flex_grow(c);
                        if factor != 0.0 {
                            let base = basis + remaining_free_space / total_flex_grow * factor;
                            let bound = self.bound_axis(c, main, base, inner_main, inner_width);
                            if base != bound {
                                delta_free_space -= bound - basis;
                                delta_grow -= factor;
                            }
                        }
                    }
                }
                total_flex_shrink_scaled += delta_shrink;
                total_flex_grow += delta_grow;
                remaining_free_space += delta_free_space;

                // Second pass: resolve the flexible item sizes.
                delta_free_space = 0.0;
                for &c in &relative {
                    let cs = self.s(c);
                    let basis = fmin(cs.max_dimensions[dim(main)].resolve(main_parent), fmax(cs.min_dimensions[dim(main)].resolve(main_parent), self.l(c).computed_flex_basis));
                    let mut updated_main = basis;
                    if remaining_free_space < 0.0 {
                        let factor = -self.resolve_flex_shrink(c) * basis;
                        if factor != 0.0 {
                            let size = if total_flex_shrink_scaled == 0.0 { basis + factor } else { basis + (remaining_free_space / total_flex_shrink_scaled) * factor };
                            updated_main = self.bound_axis(c, main, size, inner_main, inner_width);
                        }
                    } else if remaining_free_space > 0.0 {
                        let factor = self.resolve_flex_grow(c);
                        if factor != 0.0 {
                            updated_main = self.bound_axis(c, main, basis + remaining_free_space / total_flex_grow * factor, inner_main, inner_width);
                        }
                    }
                    delta_free_space -= updated_main - basis;

                    let margin_main = self.margin_for_axis(c, main, inner_width);
                    let margin_cross = self.margin_for_axis(c, cross, inner_width);
                    let mut child_main = updated_main + margin_main;
                    let mut child_main_mode = MeasureMode::Exactly;
                    let (mut child_cross, mut child_cross_mode);
                    let ratio = self.s(c).aspect_ratio;
                    if !undefined(ratio) {
                        child_cross = if main_row { (child_main - margin_main) / ratio } else { (child_main - margin_main) * ratio };
                        child_cross_mode = MeasureMode::Exactly;
                        child_cross += margin_cross;
                    } else if !undefined(inner_cross) && !self.is_style_dim_defined(c, cross, inner_cross) && mode_cross == MeasureMode::Exactly && !(wrap && flex_basis_overflows) && self.align_item(node, c) == Align::Stretch {
                        child_cross = inner_cross;
                        child_cross_mode = MeasureMode::Exactly;
                    } else if !self.is_style_dim_defined(c, cross, inner_cross) {
                        child_cross = inner_cross;
                        child_cross_mode = if undefined(child_cross) { MeasureMode::Undefined } else { MeasureMode::AtMost };
                    } else {
                        let rd = self.tree.n(c).resolved_dimensions[dim(cross)];
                        child_cross = rd.resolve(inner_cross) + margin_cross;
                        let loose_percent = rd.unit == Unit::Percent && mode_cross != MeasureMode::Exactly;
                        child_cross_mode = if undefined(child_cross) || loose_percent { MeasureMode::Undefined } else { MeasureMode::Exactly };
                    }
                    self.constrain_max_size_for_mode(c, main, inner_main, inner_width, &mut child_main_mode, &mut child_main);
                    self.constrain_max_size_for_mode(c, cross, inner_cross, inner_width, &mut child_cross_mode, &mut child_cross);
                    let requires_stretch = !self.is_style_dim_defined(c, cross, inner_cross) && self.align_item(node, c) == Align::Stretch;
                    let (cw, ch) = if main_row { (child_main, child_cross) } else { (child_cross, child_main) };
                    let (cwm, chm) = if main_row { (child_main_mode, child_cross_mode) } else { (child_cross_mode, child_main_mode) };
                    // Lay the child out again with its resolved main size.
                    self.layout_node_internal(c, cw, ch, direction, cwm, chm, inner_width, inner_height, perform_layout && !requires_stretch);
                    let overflow = self.l(c).had_overflow;
                    self.lm(node).had_overflow |= overflow;
                }
            }
            remaining_free_space = original_remaining_free_space + delta_free_space;
            self.lm(node).had_overflow |= remaining_free_space < 0.0;

            // STEP 6: main-axis justification and cross-axis size. With
            // "at most" main rules, the free space is limited by min size.
            if mode_main == MeasureMode::AtMost && remaining_free_space > 0.0 {
                let min = self.s(node).min_dimensions[dim(main)];
                if min.is_defined() && min.resolve(main_parent) >= 0.0 {
                    remaining_free_space = fmax(0.0, min.resolve(main_parent) - (inner_main - remaining_free_space));
                } else {
                    remaining_free_space = 0.0;
                }
            }
            let mut auto_margins = 0u32;
            for &c in &children[start_of_line..end_of_line] {
                if self.s(c).position_type == PositionType::Relative {
                    if self.margin_leading_value(c, main).unit == Unit::Auto {
                        auto_margins += 1;
                    }
                    if self.margin_trailing_value(c, main).unit == Unit::Auto {
                        auto_margins += 1;
                    }
                }
            }
            if auto_margins == 0 {
                match justify {
                    Justify::Center => leading_main_dim = remaining_free_space / 2.0,
                    Justify::FlexEnd => leading_main_dim = remaining_free_space,
                    Justify::SpaceBetween => between_main_dim = if items_on_line > 1 { fmax(remaining_free_space, 0.0) / (items_on_line - 1) as f32 } else { 0.0 },
                    Justify::SpaceEvenly => {
                        between_main_dim = remaining_free_space / (items_on_line + 1) as f32;
                        leading_main_dim = between_main_dim;
                    }
                    Justify::SpaceAround => {
                        // Edges get half the space between items.
                        between_main_dim = remaining_free_space / items_on_line as f32;
                        leading_main_dim = between_main_dim / 2.0;
                    }
                    Justify::FlexStart => {}
                }
            }
            let mut main_dim = leading_pb_main + leading_main_dim;
            let mut cross_dim = 0.0f32;
            let mut gap = 0.0;
            for &c in &children[start_of_line..end_of_line] {
                if self.s(c).display == Display::None {
                    continue;
                }
                if self.s(c).position_type == PositionType::Absolute && self.is_leading_pos_defined(c, main) {
                    if perform_layout {
                        // Absolute with a leading inset: the inset wins.
                        let v = self.leading_position(c, main, inner_main) + self.leading_border(node, main) + self.leading_margin(c, main, inner_width);
                        self.lm(c).position[pos(main)] = v;
                    }
                } else if self.s(c).position_type == PositionType::Relative {
                    main_dim += std::mem::replace(&mut gap, gap_main);
                    if self.margin_leading_value(c, main).unit == Unit::Auto {
                        main_dim += remaining_free_space / auto_margins as f32;
                    }
                    if perform_layout {
                        self.lm(c).position[pos(main)] += main_dim;
                    }
                    if self.margin_trailing_value(c, main).unit == Unit::Auto {
                        main_dim += remaining_free_space / auto_margins as f32;
                    }
                    if can_skip_flex {
                        // Measured dimensions were not computed.
                        main_dim += between_main_dim + self.margin_for_axis(c, main, inner_width) + self.l(c).computed_flex_basis;
                        cross_dim = inner_cross;
                    } else {
                        main_dim += between_main_dim + self.dim_with_margin(c, main, inner_width);
                        cross_dim = fmax(cross_dim, self.dim_with_margin(c, cross, inner_width));
                    }
                } else if perform_layout {
                    let v = self.leading_border(node, main) + leading_main_dim;
                    self.lm(c).position[pos(main)] += v;
                }
            }
            main_dim += trailing_pb_main;

            let mut container_cross_axis = inner_cross;
            if matches!(mode_cross, MeasureMode::Undefined | MeasureMode::AtMost) {
                // The cross size is the largest child's.
                container_cross_axis = self.bound_axis(node, cross, cross_dim + pb_cross, cross_parent, parent_width) - pb_cross;
            }
            // Without wrapping, the container defines the cross size.
            if !wrap && mode_cross == MeasureMode::Exactly {
                cross_dim = inner_cross;
            }
            cross_dim = self.bound_axis(node, cross, cross_dim + pb_cross, cross_parent, parent_width) - pb_cross;

            if line_count > 0 {
                total_line_cross_dim += gap_cross;
            }

            // STEP 7: cross-axis alignment (skipped when only measuring).
            if perform_layout {
                for &c in &children[start_of_line..end_of_line] {
                    if self.s(c).display == Display::None {
                        continue;
                    }
                    if self.s(c).position_type == PositionType::Absolute {
                        // Insets override the computed cross position.
                        let lead_defined = self.is_leading_pos_defined(c, cross);
                        if lead_defined {
                            let v = self.leading_position(c, cross, inner_cross) + self.leading_border(node, cross) + self.leading_margin(c, cross, inner_width);
                            self.lm(c).position[pos(cross)] = v;
                        }
                        if !lead_defined || undefined(self.l(c).position[pos(cross)]) {
                            let v = self.leading_border(node, cross) + self.leading_margin(c, cross, inner_width);
                            self.lm(c).position[pos(cross)] = v;
                        }
                    } else {
                        let mut leading_cross_dim = leading_pb_cross;
                        let align = self.align_item(node, c);
                        let lead_auto = self.margin_leading_value(c, cross).unit == Unit::Auto;
                        let trail_auto = self.margin_trailing_value(c, cross).unit == Unit::Auto;
                        if align == Align::Stretch && !lead_auto && !trail_auto {
                            // Re-lay out stretched children at the line's cross size.
                            if !self.is_style_dim_defined(c, cross, inner_cross) {
                                let mut child_main = self.l(c).measured_dimensions[dim(main)];
                                let ratio = self.s(c).aspect_ratio;
                                let mut child_cross = if !undefined(ratio) { self.margin_for_axis(c, cross, inner_width) + if main_row { child_main / ratio } else { child_main * ratio } } else { cross_dim };
                                child_main += self.margin_for_axis(c, main, inner_width);
                                let (mut mm, mut cm) = (MeasureMode::Exactly, MeasureMode::Exactly);
                                self.constrain_max_size_for_mode(c, main, inner_main, inner_width, &mut mm, &mut child_main);
                                self.constrain_max_size_for_mode(c, cross, inner_cross, inner_width, &mut cm, &mut child_cross);
                                let (cw, ch) = if main_row { (child_main, child_cross) } else { (child_cross, child_main) };
                                let cwm = if undefined(cw) { MeasureMode::Undefined } else { MeasureMode::Exactly };
                                let chm = if undefined(ch) { MeasureMode::Undefined } else { MeasureMode::Exactly };
                                self.layout_node_internal(c, cw, ch, direction, cwm, chm, inner_width, inner_height, true);
                            }
                        } else {
                            let remaining_cross = container_cross_axis - self.dim_with_margin(c, cross, inner_width);
                            if lead_auto && trail_auto {
                                leading_cross_dim += fmax(0.0, remaining_cross / 2.0);
                            } else if trail_auto {
                            } else if lead_auto {
                                leading_cross_dim += fmax(0.0, remaining_cross);
                            } else if align == Align::FlexStart {
                            } else if align == Align::Center {
                                leading_cross_dim += remaining_cross / 2.0;
                            } else {
                                leading_cross_dim += remaining_cross;
                            }
                        }
                        self.lm(c).position[pos(cross)] += total_line_cross_dim + leading_cross_dim;
                    }
                }
            }
            total_line_cross_dim += cross_dim;
            max_line_main_dim = fmax(max_line_main_dim, main_dim);
            line_count += 1;
            start_of_line = end_of_line;
        }

        // STEP 8: multi-line content alignment.
        if perform_layout && (line_count > 1 || self.is_baseline_layout(node)) && !undefined(inner_cross) {
            let remaining = inner_cross - total_line_cross_dim;
            let mut cross_dim_lead = 0.0f32;
            let mut current_lead = leading_pb_cross;
            match self.s(node).align_content {
                Align::FlexEnd => current_lead += remaining,
                Align::Center => current_lead += remaining / 2.0,
                Align::Stretch => {
                    if inner_cross > total_line_cross_dim {
                        cross_dim_lead = remaining / line_count as f32;
                    }
                }
                Align::SpaceAround => {
                    if inner_cross > total_line_cross_dim {
                        current_lead += remaining / (2 * line_count) as f32;
                        if line_count > 1 {
                            cross_dim_lead = remaining / line_count as f32;
                        }
                    } else {
                        current_lead += remaining / 2.0;
                    }
                }
                Align::SpaceBetween => {
                    if inner_cross > total_line_cross_dim && line_count > 1 {
                        cross_dim_lead = remaining / (line_count - 1) as f32;
                    }
                }
                Align::Auto | Align::FlexStart | Align::Baseline => {}
            }
            let mut end_index = 0usize;
            for line in 0..line_count {
                let start_index = end_index;
                let mut line_height = 0.0f32;
                let mut max_ascent = 0.0f32;
                let mut max_descent = 0.0f32;
                let mut ii = start_index;
                while ii < child_count {
                    let c = children[ii];
                    if self.s(c).display == Display::None {
                        ii += 1;
                        continue;
                    }
                    if self.s(c).position_type == PositionType::Relative {
                        if self.tree.n(c).line_index != line {
                            break;
                        }
                        if self.is_layout_dim_defined(c, cross) {
                            line_height = fmax(line_height, self.l(c).measured_dimensions[dim(cross)] + self.margin_for_axis(c, cross, inner_width));
                        }
                        if self.align_item(node, c) == Align::Baseline {
                            let ascent = self.baseline(c) + self.leading_margin(c, Axis::Column, inner_width);
                            let descent = self.l(c).measured_dimensions[HEIGHT] + self.margin_for_axis(c, Axis::Column, inner_width) - ascent;
                            max_ascent = fmax(max_ascent, ascent);
                            max_descent = fmax(max_descent, descent);
                            line_height = fmax(line_height, max_ascent + max_descent);
                        }
                    }
                    ii += 1;
                }
                end_index = ii;
                line_height += cross_dim_lead;

                for &c in &children[start_index..end_index] {
                    if self.s(c).display == Display::None || self.s(c).position_type != PositionType::Relative {
                        continue;
                    }
                    match self.align_item(node, c) {
                        Align::FlexStart => {
                            let v = current_lead + self.leading_margin(c, cross, inner_width);
                            self.lm(c).position[pos(cross)] = v;
                        }
                        Align::FlexEnd => {
                            let v = current_lead + line_height - self.trailing_margin(c, cross, inner_width) - self.l(c).measured_dimensions[dim(cross)];
                            self.lm(c).position[pos(cross)] = v;
                        }
                        Align::Center => {
                            let h = self.l(c).measured_dimensions[dim(cross)];
                            self.lm(c).position[pos(cross)] = current_lead + (line_height - h) / 2.0;
                        }
                        Align::Stretch => {
                            let v = current_lead + self.leading_margin(c, cross, inner_width);
                            self.lm(c).position[pos(cross)] = v;
                            // Measured with the parent's size so far: remeasure
                            // with the line's.
                            if !self.is_style_dim_defined(c, cross, inner_cross) {
                                let md = self.l(c).measured_dimensions;
                                let cw = if main_row { md[WIDTH] + self.margin_for_axis(c, main, inner_width) } else { line_height };
                                let ch = if !main_row { md[HEIGHT] + self.margin_for_axis(c, cross, inner_width) } else { line_height };
                                if !(floats_equal(cw, md[WIDTH]) && floats_equal(ch, md[HEIGHT])) {
                                    self.layout_node_internal(c, cw, ch, direction, MeasureMode::Exactly, MeasureMode::Exactly, inner_width, inner_height, true);
                                }
                            }
                        }
                        Align::Baseline => {
                            let v = current_lead + max_ascent - self.baseline(c) + self.leading_position(c, Axis::Column, inner_cross);
                            self.lm(c).position[Edge::Top as usize] = v;
                        }
                        Align::Auto | Align::SpaceBetween | Align::SpaceAround => {}
                    }
                }
                current_lead += line_height + gap_cross;
            }
        }

        // STEP 9: final dimensions.
        let w = self.bound_axis(node, Axis::Row, available_width - m_row, parent_width, parent_width);
        let h = self.bound_axis(node, Axis::Column, available_height - m_col, parent_height, parent_width);
        self.lm(node).measured_dimensions = [w, h];
        let overflow = self.s(node).overflow;
        // Unspecified sizes come from the children, clamped to min/max
        // and at least the padding and border.
        if mode_main == MeasureMode::Undefined || (overflow != Overflow::Scroll && mode_main == MeasureMode::AtMost) {
            let v = self.bound_axis(node, main, max_line_main_dim, main_parent, parent_width);
            self.lm(node).measured_dimensions[dim(main)] = v;
        } else if mode_main == MeasureMode::AtMost && overflow == Overflow::Scroll {
            let v = fmax(fmin(inner_main + pb_main, self.bound_axis_within_min_and_max(node, main, max_line_main_dim, main_parent)), pb_main);
            self.lm(node).measured_dimensions[dim(main)] = v;
        }
        if mode_cross == MeasureMode::Undefined || (overflow != Overflow::Scroll && mode_cross == MeasureMode::AtMost) {
            let v = self.bound_axis(node, cross, total_line_cross_dim + pb_cross, cross_parent, parent_width);
            self.lm(node).measured_dimensions[dim(cross)] = v;
        } else if mode_cross == MeasureMode::AtMost && overflow == Overflow::Scroll {
            let v = fmax(fmin(inner_cross + pb_cross, self.bound_axis_within_min_and_max(node, cross, total_line_cross_dim + pb_cross, cross_parent)), pb_cross);
            self.lm(node).measured_dimensions[dim(cross)] = v;
        }
        // Lines were wrapped forward: mirror them for wrap-reverse.
        if perform_layout && self.s(node).flex_wrap == Wrap::WrapReverse {
            let node_cross = self.l(node).measured_dimensions[dim(cross)];
            for &c in &children {
                if self.s(c).position_type == PositionType::Relative {
                    let l = self.lm(c);
                    l.position[pos(cross)] = node_cross - l.position[pos(cross)] - l.measured_dimensions[dim(cross)];
                }
            }
        }

        if perform_layout {
            // STEP 10: size and position absolute children.
            let abs_mode = if main_row { mode_main } else { mode_cross };
            for c in absolute_children {
                self.absolute_layout_child(node, c, inner_width, abs_mode, inner_height, direction);
            }
            // STEP 11: trailing positions for reversed axes.
            let needs_main = matches!(main, Axis::RowReverse | Axis::ColumnReverse);
            let needs_cross = matches!(cross, Axis::RowReverse | Axis::ColumnReverse);
            if needs_main || needs_cross {
                for &c in &children {
                    if self.s(c).display == Display::None {
                        continue;
                    }
                    if needs_main {
                        self.set_child_trailing_position(node, c, main);
                    }
                    if needs_cross {
                        self.set_child_trailing_position(node, c, cross);
                    }
                }
            }
        }
    }
}

/// `YGRoundValueToPixelGrid`.
pub(crate) fn round_value_to_pixel_grid(value: f32, scale: f32, force_ceil: bool, force_floor: bool) -> f32 {
    let mut scaled = value * scale;
    let fraction = scaled % 1.0;
    if floats_equal(fraction, 0.0) {
        scaled -= fraction;
    } else if floats_equal(fraction, 1.0) {
        scaled = scaled - fraction + 1.0;
    } else if force_ceil {
        scaled = scaled - fraction + 1.0;
    } else if force_floor {
        scaled -= fraction;
    } else {
        scaled = scaled - fraction + if fraction >= 0.5 { 1.0 } else { 0.0 };
    }
    scaled / scale
}

#[allow(clippy::too_many_arguments)]
fn can_use_cached_measurement(wm: MeasureMode, w: f32, hm: MeasureMode, h: f32, last: &CachedMeasurement, margin_row: f32, margin_col: f32, scale: f32) -> bool {
    let (Some(lwm), Some(lhm)) = (last.width_mode, last.height_mode) else { return false };
    if last.computed_height < 0.0 || last.computed_width < 0.0 {
        return false;
    }
    let round = |v: f32| if scale != 0.0 { round_value_to_pixel_grid(v, scale, false, false) } else { v };
    let same_width = lwm == wm && floats_equal(round(last.available_width), round(w));
    let same_height = lhm == hm && floats_equal(round(last.available_height), round(h));
    let compatible = |mode: MeasureMode, size: f32, last_mode: MeasureMode, last_size: f32, last_computed: f32| {
        (mode == MeasureMode::Exactly && floats_equal(size, last_computed))
            || (mode == MeasureMode::AtMost && last_mode == MeasureMode::Undefined && (size >= last_computed || floats_equal(size, last_computed)))
            || (last_mode == MeasureMode::AtMost && mode == MeasureMode::AtMost && last_size > size && (last_computed <= size || floats_equal(size, last_computed)))
    };
    (same_width || compatible(wm, w - margin_row, lwm, last.available_width, last.computed_width)) && (same_height || compatible(hm, h - margin_col, lhm, last.available_height, last.computed_height))
}

fn round_to_pixel_grid(tree: &mut Tree, n: NodeId, scale: f32, absolute_left: f32, absolute_top: f32) {
    if scale == 0.0 {
        return;
    }
    let node = tree.nm(n);
    let l = &mut node.layout;
    let (left, top) = (l.position[Edge::Left as usize], l.position[Edge::Top as usize]);
    let (width, height) = (l.dimensions[WIDTH], l.dimensions[HEIGHT]);
    let abs_left = absolute_left + left;
    let abs_top = absolute_top + top;
    let abs_right = abs_left + width;
    let abs_bottom = abs_top + height;
    // Never round measured (text) sizes down: it would truncate text.
    let text = node.node_type == NodeType::Text;
    l.position[Edge::Left as usize] = round_value_to_pixel_grid(left, scale, false, text);
    l.position[Edge::Top as usize] = round_value_to_pixel_grid(top, scale, false, text);
    let fractional = |v: f32| {
        let f = (v * scale) % 1.0;
        !floats_equal(f, 0.0) && !floats_equal(f, 1.0)
    };
    let (fw, fh) = (fractional(width), fractional(height));
    l.dimensions[WIDTH] = round_value_to_pixel_grid(abs_right, scale, text && fw, text && !fw) - round_value_to_pixel_grid(abs_left, scale, false, text);
    l.dimensions[HEIGHT] = round_value_to_pixel_grid(abs_bottom, scale, text && fh, text && !fh) - round_value_to_pixel_grid(abs_top, scale, false, text);
    for c in node.children.clone() {
        round_to_pixel_grid(tree, c, scale, abs_left, abs_top);
    }
}

/// `YGNodeCalculateLayout`.
pub(crate) fn calculate(tree: &mut Tree, root: NodeId, parent_width: f32, parent_height: f32, direction: Direction, cb: &mut dyn Callbacks) {
    tree.generation = tree.generation.wrapping_add(1);
    let mut cx = Ctx { tree, cb };
    cx.resolve_dimensions(root);
    let (width, width_mode) = if cx.is_style_dim_defined(root, Axis::Row, parent_width) {
        (cx.tree.n(root).resolved_dimensions[WIDTH].resolve(parent_width) + cx.margin_for_axis(root, Axis::Row, parent_width), MeasureMode::Exactly)
    } else if cx.s(root).max_dimensions[WIDTH].resolve(parent_width) >= 0.0 {
        (cx.s(root).max_dimensions[WIDTH].resolve(parent_width), MeasureMode::AtMost)
    } else {
        (parent_width, if undefined(parent_width) { MeasureMode::Undefined } else { MeasureMode::Exactly })
    };
    let (height, height_mode) = if cx.is_style_dim_defined(root, Axis::Column, parent_height) {
        (cx.tree.n(root).resolved_dimensions[HEIGHT].resolve(parent_height) + cx.margin_for_axis(root, Axis::Column, parent_width), MeasureMode::Exactly)
    } else if cx.s(root).max_dimensions[HEIGHT].resolve(parent_height) >= 0.0 {
        (cx.s(root).max_dimensions[HEIGHT].resolve(parent_height), MeasureMode::AtMost)
    } else {
        (parent_height, if undefined(parent_height) { MeasureMode::Undefined } else { MeasureMode::Exactly })
    };
    if cx.layout_node_internal(root, width, height, direction, width_mode, height_mode, parent_width, parent_height, true) {
        let d = cx.l(root).direction;
        cx.set_position(root, d, parent_width, parent_height, parent_width);
        let scale = cx.tree.config(cx.tree.n(root).config).map(|c| c.point_scale_factor).unwrap_or(1.0);
        round_to_pixel_grid(cx.tree, root, scale, 0.0, 0.0);
    }
}
