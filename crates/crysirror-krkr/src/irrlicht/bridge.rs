// SPDX-License-Identifier: MPL-2.0
//! IrrWrapper<T> in drawdeviceIrrlicht/Main.cpp:622-715. A zero-arg
//! wrapper owns no driver resource. Only factories supply a live target.
//! Class-qualified calls use the TJS receiver, not the last device created.
use super::*;
use V::{Integer as I, Object as O};
use interfaces::{INTERFACES, NODE};

fn receiver(rt: &Rt, t: Option<H>, class: &str, member: &str) -> Result<H> {
    let h = this_of(rt, t, member)?;
    if !rt.object_valid(h)
        || rt.has_object_member(h, "__irrUnbound")
        || !rt.object_class_infos(h).iter().any(|c| c == class)
        || !rt.has_object_member(h, member)
    {
        return Err(err(format!("{class}.{member} requires a live {class}")));
    }
    Ok(h)
}
fn members(
    rt: &mut Rt,
    target: H,
    class: &'static str,
    methods: &'static str,
    props: &'static str,
) {
    for name in methods.split_whitespace() {
        rt.register_object_native(target, name, move |rt: &mut Rt, t, a| {
            let h = receiver(rt, t, class, name)?;
            rt.call_object_method(h, name, a)
        });
    }
    for name in props.split_whitespace() {
        rt.register_object_native_property(
            target,
            name,
            move |rt, t| {
                let h = receiver(rt, t, class, name)?;
                rt.resolve_object_member(h, name)
            },
            move |rt, t, v| {
                let h = receiver(rt, t, class, name)?;
                rt.put_object_member(h, name, v)
            },
        );
    }
}
pub(super) fn install(rt: &mut Rt, module: H) {
    for &(name, base, methods, props) in INTERFACES {
        let bind = move |rt: &mut Rt, h: H| {
            rt.add_object_class_info(h, name);
            if base || !methods.is_empty() || !props.is_empty() {
                rt.set_object_member(h, "__irrUnbound", I(1));
                if base {
                    members(rt, h, name, NODE.0, NODE.1);
                }
                members(rt, h, name, methods, props);
            }
        };
        let class = rt.alloc_native_constructor(move |rt: &mut Rt, _, a: Vec<V>| {
            let h = rt.alloc_ordinary_object();
            bind(rt, h);
            if matches!(name, "IAttributes" | "IGUIFont" | "IAnimationEndCallBack")
                && let Some(o) = a.first().and_then(object_arg)
            {
                for (k, v) in rt.object_members(o) {
                    rt.set_object_member(h, k, v);
                }
            }
            Ok(O(h))
        });
        bind(rt, class);
        rt.set_object_member(module, name, O(class));
    }
}
