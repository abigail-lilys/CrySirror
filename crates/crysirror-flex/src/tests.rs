// SPDX-License-Identifier: MPL-2.0
//! Cases from Yoga's generated fixtures (gentest), with their expected
//! layouts.
use super::*;

fn node(t: &mut Tree, f: impl FnOnce(&mut Style)) -> NodeId {
    let n = t.new_node(Tree::DEFAULT_CONFIG).unwrap();
    t.update_style(n, f).unwrap();
    n
}

fn add(t: &mut Tree, parent: NodeId, child: NodeId) {
    let i = t.child_count(parent).unwrap();
    t.insert_child(parent, child, i).unwrap();
}

/// (left, top, width, height)
fn rect(t: &Tree, n: NodeId) -> (f32, f32, f32, f32) {
    let l = &t.node(n).unwrap().layout;
    (l.position[0], l.position[1], l.dimensions[0], l.dimensions[1])
}

fn size(w: f32, h: f32) -> impl FnOnce(&mut Style) {
    move |s| {
        s.dimensions = [Value::point(w), Value::point(h)];
    }
}

#[test]
fn flex_direction_row() {
    let mut t = Tree::new();
    let root = node(&mut t, |s| {
        s.flex_direction = FlexDirection::Row;
        s.dimensions = [Value::point(100.0), Value::point(100.0)];
    });
    let kids: Vec<_> = (0..3).map(|_| node(&mut t, |s| s.dimensions[0] = Value::point(10.0))).collect();
    for &k in &kids {
        add(&mut t, root, k);
    }
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut NoCallbacks).unwrap();
    assert_eq!(rect(&t, root), (0.0, 0.0, 100.0, 100.0));
    assert_eq!(rect(&t, kids[0]), (0.0, 0.0, 10.0, 100.0));
    assert_eq!(rect(&t, kids[1]), (10.0, 0.0, 10.0, 100.0));
    assert_eq!(rect(&t, kids[2]), (20.0, 0.0, 10.0, 100.0));

    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Rtl, &mut NoCallbacks).unwrap();
    assert_eq!(rect(&t, kids[0]), (90.0, 0.0, 10.0, 100.0));
    assert_eq!(rect(&t, kids[2]), (70.0, 0.0, 10.0, 100.0));
}

#[test]
fn justify_content_row_center_and_space_around() {
    let mut t = Tree::new();
    let root = node(&mut t, |s| {
        s.flex_direction = FlexDirection::Row;
        s.justify_content = Justify::Center;
        s.dimensions = [Value::point(102.0), Value::point(102.0)];
    });
    let kids: Vec<_> = (0..3).map(|_| node(&mut t, |s| s.dimensions[0] = Value::point(10.0))).collect();
    for &k in &kids {
        add(&mut t, root, k);
    }
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut NoCallbacks).unwrap();
    assert_eq!(rect(&t, kids[0]).0, 36.0);
    assert_eq!(rect(&t, kids[2]).0, 56.0);

    t.update_style(root, |s| s.justify_content = Justify::SpaceAround).unwrap();
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut NoCallbacks).unwrap();
    assert_eq!(rect(&t, kids[0]).0, 12.0);
    assert_eq!(rect(&t, kids[1]).0, 46.0);
    assert_eq!(rect(&t, kids[2]).0, 80.0);
}

#[test]
fn flex_basis_flex_grow_column() {
    let mut t = Tree::new();
    let root = node(&mut t, size(100.0, 100.0));
    let a = node(&mut t, |s| {
        s.flex_grow = 1.0;
        s.flex_basis = Value::point(50.0);
    });
    let b = node(&mut t, |s| s.flex_grow = 1.0);
    add(&mut t, root, a);
    add(&mut t, root, b);
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut NoCallbacks).unwrap();
    assert_eq!(rect(&t, a), (0.0, 0.0, 100.0, 75.0));
    assert_eq!(rect(&t, b), (0.0, 75.0, 100.0, 25.0));
}

#[test]
fn flex_shrink_to_zero() {
    let mut t = Tree::new();
    let root = node(&mut t, |s| s.dimensions[0] = Value::point(75.0));
    let a = node(&mut t, size(50.0, 50.0));
    let b = node(&mut t, |s| {
        s.flex_shrink = 1.0;
        s.dimensions = [Value::point(50.0), Value::point(50.0)];
    });
    let c = node(&mut t, size(50.0, 50.0));
    t.update_style(root, |s| s.flex_direction = FlexDirection::Row).unwrap();
    for k in [a, b, c] {
        add(&mut t, root, k);
    }
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut NoCallbacks).unwrap();
    assert_eq!(rect(&t, root), (0.0, 0.0, 75.0, 50.0));
    assert_eq!(rect(&t, b), (50.0, 0.0, 0.0, 50.0));
    assert_eq!(rect(&t, c), (50.0, 0.0, 50.0, 50.0));
}

#[test]
fn wrap_column() {
    let mut t = Tree::new();
    let root = node(&mut t, |s| {
        s.flex_wrap = Wrap::Wrap;
        s.dimensions[1] = Value::point(100.0);
    });
    let kids: Vec<_> = [31.0, 32.0, 33.0, 34.0].iter().map(|&h| node(&mut t, size(30.0, h))).collect();
    for &k in &kids {
        add(&mut t, root, k);
    }
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut NoCallbacks).unwrap();
    assert_eq!(rect(&t, root), (0.0, 0.0, 60.0, 100.0));
    assert_eq!(rect(&t, kids[2]), (0.0, 63.0, 30.0, 33.0));
    assert_eq!(rect(&t, kids[3]), (30.0, 0.0, 30.0, 34.0));
}

#[test]
fn absolute_layout_and_align_center() {
    let mut t = Tree::new();
    let root = node(&mut t, |s| {
        s.dimensions = [Value::point(100.0), Value::point(100.0)];
        s.align_items = Align::Center;
        s.justify_content = Justify::Center;
    });
    let abs = node(&mut t, |s| {
        s.position_type = PositionType::Absolute;
        s.position[Edge::End as usize] = Value::point(10.0);
        s.position[Edge::Bottom as usize] = Value::point(10.0);
        s.dimensions = [Value::point(10.0), Value::point(10.0)];
    });
    let centered = node(&mut t, size(20.0, 20.0));
    add(&mut t, root, abs);
    add(&mut t, root, centered);
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut NoCallbacks).unwrap();
    assert_eq!(rect(&t, abs), (80.0, 80.0, 10.0, 10.0));
    assert_eq!(rect(&t, centered), (40.0, 40.0, 20.0, 20.0));
}

#[test]
fn percentages_margins_and_padding() {
    let mut t = Tree::new();
    let root = node(&mut t, |s| {
        s.flex_direction = FlexDirection::Row;
        s.dimensions = [Value::point(200.0), Value::point(200.0)];
        s.padding[Edge::All as usize] = Value::point(10.0);
    });
    let child = node(&mut t, |s| {
        s.dimensions = [Value::percent(50.0), Value::percent(50.0)];
        s.margin[Edge::Left as usize] = Value::point(5.0);
    });
    add(&mut t, root, child);
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut NoCallbacks).unwrap();
    assert_eq!(rect(&t, child), (15.0, 10.0, 90.0, 90.0));
    assert_eq!(t.layout_padding(root, Edge::Left).unwrap(), 10.0);
    assert_eq!(t.layout_margin(child, Edge::Left).unwrap(), 5.0);
}

struct Text;

impl Callbacks for Text {
    fn measure(&mut self, _: NodeId, w: f32, wm: MeasureMode, _: f32, _: MeasureMode) -> Size {
        // 100 wide unwrapped; wraps to 20-tall lines when narrower.
        let width = if wm == MeasureMode::Undefined { 100.0 } else { w.min(100.0) };
        let lines = (100.0 / width).ceil();
        Size { width, height: 20.0 * lines }
    }
    fn baseline(&mut self, _: NodeId, _: f32, h: f32) -> f32 {
        h / 2.0
    }
}

#[test]
fn measure_callback_wraps_text() {
    let mut t = Tree::new();
    let root = node(&mut t, |s| s.dimensions[0] = Value::point(50.0));
    let text = node(&mut t, |_| {});
    t.set_measure(text, true).unwrap();
    add(&mut t, root, text);
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut Text).unwrap();
    assert_eq!(rect(&t, text), (0.0, 0.0, 50.0, 40.0));
    assert_eq!(rect(&t, root), (0.0, 0.0, 50.0, 40.0));
    assert!(t.insert_child(text, root, 0).is_err());
}

#[test]
fn rounding_flex_grow_thirds() {
    let mut t = Tree::new();
    let root = node(&mut t, |s| {
        s.flex_direction = FlexDirection::Row;
        s.dimensions = [Value::point(100.0), Value::point(100.0)];
    });
    let kids: Vec<_> = (0..3).map(|_| node(&mut t, |s| s.flex_grow = 1.0)).collect();
    for &k in &kids {
        add(&mut t, root, k);
    }
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut NoCallbacks).unwrap();
    assert_eq!(rect(&t, kids[0]), (0.0, 0.0, 33.0, 100.0));
    assert_eq!(rect(&t, kids[1]), (33.0, 0.0, 34.0, 100.0));
    assert_eq!(rect(&t, kids[2]), (67.0, 0.0, 33.0, 100.0));
}

#[test]
fn display_none_and_dirty_tracking() {
    let mut t = Tree::new();
    let root = node(&mut t, |s| {
        s.flex_direction = FlexDirection::Row;
        s.dimensions = [Value::point(100.0), Value::point(100.0)];
    });
    let a = node(&mut t, |s| s.flex_grow = 1.0);
    let b = node(&mut t, |s| {
        s.flex_grow = 1.0;
        s.display = Display::None;
    });
    add(&mut t, root, a);
    add(&mut t, root, b);
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut NoCallbacks).unwrap();
    assert_eq!(rect(&t, a), (0.0, 0.0, 100.0, 100.0));
    assert_eq!(rect(&t, b), (0.0, 0.0, 0.0, 0.0));
    assert!(!t.node(root).unwrap().is_dirty);
    t.update_style(b, |s| s.display = Display::Flex).unwrap();
    assert!(t.node(root).unwrap().is_dirty);
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut NoCallbacks).unwrap();
    assert_eq!(rect(&t, b), (50.0, 0.0, 50.0, 100.0));
    assert!(t.mark_dirty(root).is_err());
    t.free_node(b).unwrap();
    assert_eq!(t.child_count(root).unwrap(), 1);
    assert_eq!(t.node_count(), 2);
}

#[test]
fn align_baseline_row() {
    let mut t = Tree::new();
    let root = node(&mut t, |s| {
        s.flex_direction = FlexDirection::Row;
        s.align_items = Align::Baseline;
        s.dimensions = [Value::point(100.0), Value::point(100.0)];
    });
    let a = node(&mut t, size(50.0, 50.0));
    let b = node(&mut t, size(50.0, 20.0));
    add(&mut t, root, a);
    add(&mut t, root, b);
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut NoCallbacks).unwrap();
    assert_eq!(rect(&t, b), (50.0, 30.0, 50.0, 20.0));
}

#[test]
fn gaps_separate_items_and_lines() {
    let mut t = Tree::new();
    let root = node(&mut t, |s| {
        s.flex_direction = FlexDirection::Row;
        s.flex_wrap = Wrap::Wrap;
        s.dimensions = [Value::point(80.0), Value::point(100.0)];
        s.gap = [Value::point(10.0), Value::point(20.0)];
    });
    let kids: Vec<_> = (0..3).map(|_| node(&mut t, size(20.0, 20.0))).collect();
    for &k in &kids {
        add(&mut t, root, k);
    }
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut NoCallbacks).unwrap();
    assert_eq!(kids.iter().map(|&k| rect(&t, k).0).collect::<Vec<_>>(), [0.0, 30.0, 60.0]);
    // 75 no longer holds three items and two gaps.
    t.update_style(root, |s| s.dimensions[0] = Value::point(75.0)).unwrap();
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut NoCallbacks).unwrap();
    assert_eq!(rect(&t, kids[1]), (30.0, 0.0, 20.0, 20.0));
    assert_eq!(rect(&t, kids[2]), (0.0, 40.0, 20.0, 20.0));
}

#[test]
fn growing_items_share_what_the_gaps_leave() {
    let mut t = Tree::new();
    let root = node(&mut t, |s| {
        s.flex_direction = FlexDirection::Row;
        s.dimensions = [Value::point(110.0), Value::point(10.0)];
        s.gap = [Value::point(10.0), Value::UNDEFINED];
    });
    let kids: Vec<_> = (0..2).map(|_| node(&mut t, |s| s.flex_grow = 1.0)).collect();
    for &k in &kids {
        add(&mut t, root, k);
    }
    t.calculate_layout(root, f32::NAN, f32::NAN, Direction::Ltr, &mut NoCallbacks).unwrap();
    assert_eq!(rect(&t, kids[0]), (0.0, 0.0, 50.0, 10.0));
    assert_eq!(rect(&t, kids[1]), (60.0, 0.0, 50.0, 10.0));
}
