// SPDX-License-Identifier: MPL-2.0
//! `UnityEngine.Yoga.Native` (UIElements layout, 2018.3–2019.4) over the
//! shared `crysirror_flex` Yoga 1.x layout. Node and config pointers are
//! opaque handles; the native node refers weakly to its managed
//! `YogaNode`, and measure/baseline callbacks call back into the managed
//! `Native.YGNodeMeasureInvoke` / `YGNodeBaselineInvoke` trampolines with a
//! scratch return address, as the player's native trampolines do.
use super::on;
use crate::native::{Engine, R, Shared, host, math::{boolean, f32_arg, put}};
use crysirror_dotnet::clr::{Runtime, Value, heap::WeakObject};
use crysirror_flex::{self as flex, ConfigId, Edge, MeasureMode, NodeId, Tree};
use std::collections::HashMap;
use std::sync::MutexGuard;

const N: &str = "UnityEngine.Yoga.Native";
const NODE_BASE: isize = 0x5947_4e00_0000;
const CONFIG_BASE: isize = 0x5947_4300_0000;

#[derive(Clone)]
enum Owner {
    Mono(WeakObject),
    #[cfg(feature = "il2cpp-guest")]
    Guest(crysirror_guest_x64::il2cpp::Handle),
}

#[derive(Default)]
pub(crate) struct State {
    tree: Tree,
    managed: HashMap<NodeId, Owner>,
    /// Set while a layout runs with the tree moved out of the state.
    in_layout: bool,
}

fn state(e: &Engine) -> R<MutexGuard<'_, State>> {
    e.yoga.lock().map_err(|_| host("Yoga lock"))
}

fn clear_owner(_e: &Engine, state: &mut State, node: NodeId) -> R<()> {
    if let Some(owner) = state.managed.remove(&node) {
        match owner {
            Owner::Mono(_) => {},
            #[cfg(feature = "il2cpp-guest")]
            Owner::Guest(handle) => crate::player_il2cpp::yoga::release(_e, handle)?,
        }
    }
    Ok(())
}

fn flex_err(e: flex::Error) -> crysirror_dotnet::clr::Error {
    host(format!("Yoga: {e}"))
}

fn handle(v: &Value, base: isize) -> R<u32> {
    let p = v.as_native_int()?;
    if p <= base || (p - base) % 8 != 0 {
        return Err(host(format!("Yoga: invalid handle {p:#x}")));
    }
    Ok(((p - base) / 8 - 1) as u32)
}

fn node_of(v: &Value) -> R<NodeId> {
    handle(v, NODE_BASE).map(NodeId)
}

fn config_of(v: &Value) -> R<ConfigId> {
    handle(v, CONFIG_BASE).map(ConfigId)
}

fn node_ptr(n: NodeId) -> Value {
    Value::NativeInt(NODE_BASE + (n.0 as isize + 1) * 8)
}

fn config_ptr(c: ConfigId) -> Value {
    Value::NativeInt(CONFIG_BASE + (c.0 as isize + 1) * 8)
}

/// Run `f` on the tree; re-entry from a managed callback during layout is
/// reported instead of deadlocking.
fn with<T>(e: &Engine, f: impl FnOnce(&mut State) -> R<T>) -> R<T> {
    let mut s = state(e)?;
    if s.in_layout {
        return Err(host("Yoga: native call from a measure callback during layout"));
    }
    f(&mut s)
}

fn tree<T>(e: &Engine, f: impl FnOnce(&mut Tree) -> flex::Result<T>) -> R<T> {
    with(e, |s| f(&mut s.tree).map_err(flex_err))
}

fn edge(v: &Value) -> R<Edge> {
    Edge::from_i32(v.as_i32()?).ok_or_else(|| host("Yoga: edge out of range"))
}

fn enum_arg<T>(v: &Value, f: fn(i32) -> Option<T>, what: &str) -> R<T> {
    f(v.as_i32()?).ok_or_else(|| host(format!("Yoga: {what} out of range")))
}

fn yoga_value(e: &Engine, vm: &mut Runtime, v: flex::Value) -> R<Value> {
    e.layouts.make(vm, "UnityEngine.Yoga.YogaValue", &[v.value, v.unit as i32 as f32])
}

/// Measure/baseline through the managed trampolines.
struct Managed<'a> {
    e: &'a Engine,
    vm: &'a mut Runtime,
    managed: &'a HashMap<NodeId, Owner>,
    error: Option<crysirror_dotnet::clr::Error>,
}

impl Managed<'_> {
    /// Invoke `Native.<name>(node, args…, returnValueAddress)` and read
    /// `size` bytes from the return address.
    fn call(&mut self, node: NodeId, name: &str, args: &[Value], size: usize) -> Option<Vec<u8>> {
        if self.error.is_some() {
            return None;
        }
        let r = (|| -> R<Option<Vec<u8>>> {
            let Some(weak) = self.managed.get(&node) else { return Ok(None) };
            let weak = match weak {
                Owner::Mono(w) => w,
                #[cfg(feature = "il2cpp-guest")]
                Owner::Guest(h) => return crate::player_il2cpp::yoga::invoke(
                    self.e, self.vm, *h, name, args, size,
                ),
            };
            let Some(root) = weak.upgrade(&self.vm.heap)? else { return Ok(None) };
            let ty = self.e.managed_type(self.vm, N)?;
            let m = self.vm.find_method(ty.assembly, N, name, args.len() + 2)?;
            let ret = self.vm.allocate_domain_storage(size, 8)?;
            self.vm.write_native(ret, &vec![0; size])?;
            let mut all = vec![Value::Object(root.object())];
            all.extend_from_slice(args);
            all.push(Value::NativeInt(ret as isize));
            let what = format!("Yoga.Native.{name}");
            let called = crate::native::lifecycle::guarded(self.e, self.vm, &what, |vm| vm.invoke(m, &all));
            let bytes = self.vm.read_native(ret, size);
            self.vm.release_domain_storage(ret)?;
            called?;
            Ok(Some(bytes?))
        })();
        match r {
            Ok(v) => v,
            Err(err) => {
                self.error = Some(err);
                None
            }
        }
    }
}

fn f32_at(b: &[u8], i: usize) -> f32 {
    f32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

impl flex::Callbacks for Managed<'_> {
    fn measure(&mut self, node: NodeId, w: f32, wm: MeasureMode, h: f32, hm: MeasureMode) -> flex::Size {
        let args = [Value::F32(w), Value::I32(wm as i32), Value::F32(h), Value::I32(hm as i32)];
        match self.call(node, "YGNodeMeasureInvoke", &args, 8) {
            Some(b) => flex::Size { width: f32_at(&b, 0), height: f32_at(&b, 4) },
            None => flex::Size::default(),
        }
    }

    fn baseline(&mut self, node: NodeId, w: f32, h: f32) -> f32 {
        match self.call(node, "YGNodeBaselineInvoke", &[Value::F32(w), Value::F32(h)], 4) {
            Some(b) => f32_at(&b, 0),
            None => h,
        }
    }
}

fn calculate(e: &Engine, vm: &mut Runtime, root: NodeId, w: f32, h: f32, dir: flex::Direction) -> R<()> {
    let (mut t, managed) = {
        let mut s = state(e)?;
        if s.in_layout {
            return Err(host("Yoga: nested CalculateLayout from a measure callback"));
        }
        s.in_layout = true;
        (std::mem::take(&mut s.tree), s.managed.clone())
    };
    let mut cb = Managed { e, vm, managed: &managed, error: None };
    let r = t.calculate_layout(root, w, h, dir, &mut cb).map_err(flex_err);
    let error = cb.error.take();
    let mut s = state(e)?;
    s.tree = t;
    s.in_layout = false;
    r?;
    error.map_or(Ok(()), Err)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    // ----------------------------------------------------------- configs
    on(vm, e, N, &["YGConfigGetDefault"], 0, true, |_, _, _| Ok(Some(config_ptr(Tree::DEFAULT_CONFIG))));
    on(vm, e, N, &["YGConfigNew"], 0, true, |e, _, _| with(e, |s| Ok(Some(config_ptr(s.tree.new_config())))));
    on(vm, e, N, &["YGConfigFreeInternal"], 1, true, |e, _, a| {
        let c = config_of(&a[0])?;
        tree(e, |t| t.free_config(c))?;
        Ok(None)
    });
    on(vm, e, N, &["YGConfigGetInstanceCount"], 0, true, |e, _, _| with(e, |s| Ok(Some(Value::I32(s.tree.config_count() as i32)))));
    on(vm, e, N, &["YGConfigSetExperimentalFeatureEnabled"], 3, true, |e, _, a| {
        let (c, feature, on_) = (config_of(&a[0])?, a[1].as_i32()?, a[2].as_i32()? != 0);
        // WebFlexBasis is the only experimental feature.
        tree(e, |t| {
            if feature == 0 {
                t.config_mut(c)?.web_flex_basis = on_;
            }
            Ok(())
        })?;
        Ok(None)
    });
    on(vm, e, N, &["YGConfigIsExperimentalFeatureEnabled"], 2, true, |e, _, a| {
        let (c, feature) = (config_of(&a[0])?, a[1].as_i32()?);
        Ok(boolean(tree(e, |t| Ok(feature == 0 && t.config(c)?.web_flex_basis))?))
    });
    on(vm, e, N, &["YGConfigSetUseWebDefaults"], 2, true, |e, _, a| {
        let (c, v) = (config_of(&a[0])?, a[1].as_i32()? != 0);
        tree(e, |t| Ok(t.config_mut(c)?.use_web_defaults = v))?;
        Ok(None)
    });
    on(vm, e, N, &["YGConfigGetUseWebDefaults"], 1, true, |e, _, a| {
        let c = config_of(&a[0])?;
        Ok(boolean(tree(e, |t| Ok(t.config(c)?.use_web_defaults))?))
    });
    on(vm, e, N, &["YGConfigSetPointScaleFactor"], 2, true, |e, _, a| {
        let (c, v) = (config_of(&a[0])?, f32_arg(&a[1])?);
        if v < 0.0 {
            return Err(host("Yoga: scale factor should not be less than zero"));
        }
        tree(e, |t| Ok(t.config_mut(c)?.point_scale_factor = v))?;
        Ok(None)
    });

    // ------------------------------------------------------------- nodes
    on(vm, e, N, &["YGNodeNew"], 0, true, |e, _, _| Ok(Some(node_ptr(tree(e, |t| t.new_node(Tree::DEFAULT_CONFIG))?))));
    on(vm, e, N, &["YGNodeNewWithConfig"], 1, true, |e, _, a| {
        let c = config_of(&a[0])?;
        Ok(Some(node_ptr(tree(e, |t| t.new_node(c))?)))
    });
    on(vm, e, N, &["YGNodeSetConfig"], 2, true, |e, _, a| {
        let (n, c) = (node_of(&a[0])?, config_of(&a[1])?);
        tree(e, |t| t.set_config(n, c))?;
        Ok(None)
    });
    on(vm, e, N, &["YGConfigGetPointScaleFactor"], 1, true, |e, _, a| {
        let c = config_of(&a[0])?;
        Ok(Some(Value::F32(tree(e, |t| Ok(t.config(c)?.point_scale_factor))?)))
    });
    on(vm, e, N, &["YGNodeFreeInternal"], 1, true, |e, _, a| {
        let n = node_of(&a[0])?;
        with(e, |s| {
            s.tree.free_node(n).map_err(flex_err)?;
            clear_owner(e, s, n)
        })?;
        Ok(None)
    });
    on(vm, e, N, &["YGNodeReset"], 1, true, |e, _, a| {
        let n = node_of(&a[0])?;
        tree(e, |t| t.reset_node(n))?;
        Ok(None)
    });
    on(vm, e, N, &["YGNodeGetInstanceCount"], 0, true, |e, _, _| with(e, |s| Ok(Some(Value::I32(s.tree.node_count() as i32)))));
    on(vm, e, N, &["YGSetManagedObject"], 2, true, |e, vm, a| {
        let n = node_of(&a[0])?;
        with(e, |s| {
            s.tree.node(n).map_err(flex_err)?;
            let next = match &a[1] {
                Value::Object(o) => Some(Owner::Mono(vm.heap.downgrade(*o)?)),
                Value::Null | Value::NativeInt(0) => None,
                #[cfg(feature = "il2cpp-guest")]
                Value::NativeInt(p) => Some(Owner::Guest(crate::player_il2cpp::yoga::weak(e, *p as u64)?)),
                _ => return Err(host("Yoga: invalid managed node")),
            };
            clear_owner(e, s, n)?;
            if let Some(owner) = next {
                s.managed.insert(n, owner);
            }
            Ok(())
        })?;
        Ok(None)
    });
    on(vm, e, N, &["YGNodeInsertChild"], 3, true, |e, _, a| {
        let (n, c, i) = (node_of(&a[0])?, node_of(&a[1])?, a[2].as_i32()? as u32 as usize);
        tree(e, |t| t.insert_child(n, c, i))?;
        Ok(None)
    });
    on(vm, e, N, &["YGNodeRemoveChild"], 2, true, |e, _, a| {
        let (n, c) = (node_of(&a[0])?, node_of(&a[1])?);
        tree(e, |t| t.remove_child(n, c))?;
        Ok(None)
    });
    on(vm, e, N, &["YGNodeCalculateLayout"], 4, true, |e, vm, a| {
        let n = node_of(&a[0])?;
        let dir = enum_arg(&a[3], flex::Direction::from_i32, "direction")?;
        calculate(e, vm, n, f32_arg(&a[1])?, f32_arg(&a[2])?, dir)?;
        Ok(None)
    });
    on(vm, e, N, &["YGNodeMarkDirty"], 1, true, |e, _, a| {
        let n = node_of(&a[0])?;
        tree(e, |t| t.mark_dirty(n))?;
        Ok(None)
    });
    on(vm, e, N, &["YGNodeIsDirty"], 1, true, |e, _, a| {
        let n = node_of(&a[0])?;
        Ok(boolean(tree(e, |t| Ok(t.node(n)?.is_dirty))?))
    });
    on(vm, e, N, &["YGNodePrint"], 2, true, |e, _, a| {
        let (n, options) = (node_of(&a[0])?, a[1].as_i32()?);
        let text = tree(e, |t| t.print(n, options))?;
        log::info!("Yoga node:\n{text}");
        Ok(None)
    });
    on(vm, e, N, &["YGNodeCopyStyle"], 2, true, |e, _, a| {
        let (dst, src) = (node_of(&a[0])?, node_of(&a[1])?);
        tree(e, |t| t.copy_style(dst, src))?;
        Ok(None)
    });
    for (name, measure, enabled) in [("YGNodeSetMeasureFunc", true, true), ("YGNodeRemoveMeasureFunc", true, false), ("YGNodeSetBaselineFunc", false, true), ("YGNodeRemoveBaselineFunc", false, false)] {
        on(vm, e, N, &[name], 1, true, move |e, _, a| {
            let n = node_of(&a[0])?;
            tree(e, |t| if measure { t.set_measure(n, enabled) } else { t.set_baseline(n, enabled) })?;
            Ok(None)
        });
    }
    on(vm, e, N, &["YGNodeSetHasNewLayout"], 2, true, |e, _, a| {
        let (n, v) = (node_of(&a[0])?, a[1].as_i32()? != 0);
        tree(e, |t| Ok(t.node_mut(n)?.has_new_layout = v))?;
        Ok(None)
    });
    on(vm, e, N, &["YGNodeGetHasNewLayout"], 1, true, |e, _, a| {
        let n = node_of(&a[0])?;
        Ok(boolean(tree(e, |t| Ok(t.node(n)?.has_new_layout))?))
    });
    on(vm, e, N, &["YGNodeGetComputedFlexBasis"], 1, true, |e, _, a| {
        let n = node_of(&a[0])?;
        Ok(Some(Value::F32(tree(e, |t| Ok(t.node(n)?.layout.computed_flex_basis))?)))
    });

    // -------------------------------------------------------- enum style
    macro_rules! enum_style {
        ($set:literal, $get:literal, $field:ident, $ty:ty) => {
            on(vm, e, N, &[$set], 2, true, |e, _, a| {
                let n = node_of(&a[0])?;
                let v = enum_arg(&a[1], <$ty>::from_i32, stringify!($field))?;
                tree(e, |t| t.update_style(n, |s| s.$field = v))?;
                Ok(None)
            });
            on(vm, e, N, &[$get], 1, true, |e, _, a| {
                let n = node_of(&a[0])?;
                Ok(Some(Value::I32(tree(e, |t| Ok(t.node(n)?.style.$field))? as i32)))
            });
        };
    }
    enum_style!("YGNodeStyleSetDirection", "YGNodeStyleGetDirection", direction, flex::Direction);
    enum_style!("YGNodeStyleSetFlexDirection", "YGNodeStyleGetFlexDirection", flex_direction, flex::FlexDirection);
    enum_style!("YGNodeStyleSetJustifyContent", "YGNodeStyleGetJustifyContent", justify_content, flex::Justify);
    enum_style!("YGNodeStyleSetAlignContent", "YGNodeStyleGetAlignContent", align_content, flex::Align);
    enum_style!("YGNodeStyleSetAlignItems", "YGNodeStyleGetAlignItems", align_items, flex::Align);
    enum_style!("YGNodeStyleSetAlignSelf", "YGNodeStyleGetAlignSelf", align_self, flex::Align);
    enum_style!("YGNodeStyleSetPositionType", "YGNodeStyleGetPositionType", position_type, flex::PositionType);
    enum_style!("YGNodeStyleSetFlexWrap", "YGNodeStyleGetFlexWrap", flex_wrap, flex::Wrap);
    enum_style!("YGNodeStyleSetOverflow", "YGNodeStyleGetOverflow", overflow, flex::Overflow);
    enum_style!("YGNodeStyleSetDisplay", "YGNodeStyleGetDisplay", display, flex::Display);

    // ------------------------------------------------------- float style
    macro_rules! float_style {
        ($set:literal, $field:ident) => {
            on(vm, e, N, &[$set], 2, true, |e, _, a| {
                let (n, v) = (node_of(&a[0])?, f32_arg(&a[1])?);
                tree(e, |t| t.update_style(n, |s| s.$field = v))?;
                Ok(None)
            });
        };
    }
    float_style!("YGNodeStyleSetFlex", flex);
    float_style!("YGNodeStyleSetFlexGrow", flex_grow);
    float_style!("YGNodeStyleSetFlexShrink", flex_shrink);
    float_style!("YGNodeStyleSetAspectRatio", aspect_ratio);
    on(vm, e, N, &["YGNodeStyleGetFlexGrow"], 1, true, |e, _, a| {
        let n = node_of(&a[0])?;
        Ok(Some(Value::F32(tree(e, |t| t.style_flex_grow(n))?)))
    });
    on(vm, e, N, &["YGNodeStyleGetFlexShrink"], 1, true, |e, _, a| {
        let n = node_of(&a[0])?;
        Ok(Some(Value::F32(tree(e, |t| t.style_flex_shrink(n))?)))
    });
    on(vm, e, N, &["YGNodeStyleGetAspectRatio"], 1, true, |e, _, a| {
        let n = node_of(&a[0])?;
        Ok(Some(Value::F32(tree(e, |t| Ok(t.node(n)?.style.aspect_ratio))?)))
    });

    // ------------------------------------------- flex basis, dimensions
    type Pick = fn(&mut flex::Style) -> &mut flex::Value;
    let dims: [(&str, Pick); 7] = [
        ("FlexBasis", |s| &mut s.flex_basis),
        ("Width", |s| &mut s.dimensions[0]),
        ("Height", |s| &mut s.dimensions[1]),
        ("MinWidth", |s| &mut s.min_dimensions[0]),
        ("MinHeight", |s| &mut s.min_dimensions[1]),
        ("MaxWidth", |s| &mut s.max_dimensions[0]),
        ("MaxHeight", |s| &mut s.max_dimensions[1]),
    ];
    for (prop, pick) in dims {
        let set = move |e: &Engine, n: NodeId, v: flex::Value| tree(e, |t| t.update_style(n, |s| *pick(s) = v));
        on(vm, e, N, &[&format!("YGNodeStyleSet{prop}")], 2, true, move |e, _, a| {
            set(e, node_of(&a[0])?, flex::Value::point(f32_arg(&a[1])?))?;
            Ok(None)
        });
        on(vm, e, N, &[&format!("YGNodeStyleSet{prop}Percent")], 2, true, move |e, _, a| {
            set(e, node_of(&a[0])?, flex::Value::percent(f32_arg(&a[1])?))?;
            Ok(None)
        });
        // Only flex basis, width and height accept auto.
        if matches!(prop, "FlexBasis" | "Width" | "Height") {
            on(vm, e, N, &[&format!("YGNodeStyleSet{prop}Auto")], 1, true, move |e, _, a| {
                set(e, node_of(&a[0])?, flex::Value::AUTO)?;
                Ok(None)
            });
        }
        on(vm, e, N, &[&format!("YGNodeStyleGet{prop}_Injected")], 2, true, move |e, vm, a| {
            let n = node_of(&a[0])?;
            let v = tree(e, |t| Ok(*pick(&mut t.node_mut(n)?.style)))?;
            let out = yoga_value(e, vm, v)?;
            put(vm, &a[1], out)?;
            Ok(None)
        });
    }

    // -------------------------------------------------------- edge style
    type PickEdges = fn(&mut flex::Style) -> &mut [flex::Value; 9];
    let edges: [(&str, PickEdges, bool, bool); 3] = [
        ("Position", |s| &mut s.position, true, false),
        ("Margin", |s| &mut s.margin, true, true),
        ("Padding", |s| &mut s.padding, true, false),
    ];
    for (prop, pick, percent, auto) in edges {
        let set = move |e: &Engine, n: NodeId, edge: Edge, v: flex::Value| tree(e, |t| t.update_style(n, |s| pick(s)[edge as usize] = v));
        on(vm, e, N, &[&format!("YGNodeStyleSet{prop}")], 3, true, move |e, _, a| {
            set(e, node_of(&a[0])?, edge(&a[1])?, flex::Value::point(f32_arg(&a[2])?))?;
            Ok(None)
        });
        if percent {
            on(vm, e, N, &[&format!("YGNodeStyleSet{prop}Percent")], 3, true, move |e, _, a| {
                set(e, node_of(&a[0])?, edge(&a[1])?, flex::Value::percent(f32_arg(&a[2])?))?;
                Ok(None)
            });
        }
        if auto {
            on(vm, e, N, &[&format!("YGNodeStyleSet{prop}Auto")], 2, true, move |e, _, a| {
                set(e, node_of(&a[0])?, edge(&a[1])?, flex::Value::AUTO)?;
                Ok(None)
            });
        }
        on(vm, e, N, &[&format!("YGNodeStyleGet{prop}_Injected")], 3, true, move |e, vm, a| {
            let (n, edge) = (node_of(&a[0])?, edge(&a[1])?);
            let v = tree(e, |t| Ok(pick(&mut t.node_mut(n)?.style)[edge as usize]))?;
            let out = yoga_value(e, vm, v)?;
            put(vm, &a[2], out)?;
            Ok(None)
        });
    }
    // Borders are points only.
    on(vm, e, N, &["YGNodeStyleSetBorder"], 3, true, |e, _, a| {
        let (n, edge, v) = (node_of(&a[0])?, edge(&a[1])?, f32_arg(&a[2])?);
        tree(e, |t| t.update_style(n, |s| s.border[edge as usize] = flex::Value::point(v)))?;
        Ok(None)
    });
    on(vm, e, N, &["YGNodeStyleGetBorder"], 2, true, |e, _, a| {
        let (n, edge) = (node_of(&a[0])?, edge(&a[1])?);
        Ok(Some(Value::F32(tree(e, |t| t.style_border(n, edge))?)))
    });

    // ------------------------------------------------------------ layout
    type Get = fn(&flex::Layout) -> f32;
    let getters: [(&str, Get); 6] = [
        ("Left", |l| l.position[Edge::Left as usize]),
        ("Top", |l| l.position[Edge::Top as usize]),
        ("Right", |l| l.position[Edge::Right as usize]),
        ("Bottom", |l| l.position[Edge::Bottom as usize]),
        ("Width", |l| l.dimensions[0]),
        ("Height", |l| l.dimensions[1]),
    ];
    for (prop, get) in getters {
        on(vm, e, N, &[&format!("YGNodeLayoutGet{prop}")], 1, true, move |e, _, a| {
            let n = node_of(&a[0])?;
            Ok(Some(Value::F32(tree(e, |t| Ok(get(&t.node(n)?.layout)))?)))
        });
    }
    on(vm, e, N, &["YGNodeLayoutGetDirection"], 1, true, |e, _, a| {
        let n = node_of(&a[0])?;
        Ok(Some(Value::I32(tree(e, |t| Ok(t.node(n)?.layout.direction))? as i32)))
    });
    on(vm, e, N, &["YGNodeLayoutGetMargin"], 2, true, |e, _, a| {
        let (n, edge) = (node_of(&a[0])?, edge(&a[1])?);
        Ok(Some(Value::F32(tree(e, |t| t.layout_margin(n, edge))?)))
    });
    on(vm, e, N, &["YGNodeLayoutGetBorder"], 2, true, |e, _, a| {
        let (n, edge) = (node_of(&a[0])?, edge(&a[1])?);
        Ok(Some(Value::F32(tree(e, |t| t.layout_border(n, edge))?)))
    });
    on(vm, e, N, &["YGNodeLayoutGetPadding"], 2, true, |e, _, a| {
        let (n, edge) = (node_of(&a[0])?, edge(&a[1])?);
        Ok(Some(Value::F32(tree(e, |t| t.layout_padding(n, edge))?)))
    });
}
