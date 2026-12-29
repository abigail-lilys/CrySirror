// SPDX-License-Identifier: MPL-2.0
//! krkr2 dec49af9 DrawDeviceD3D layer managers. Native pointers are
//! represented by the TJS device object within this runtime.
use crate::natives::{Rt, need_int, object_arg, read_only, this_of};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};

#[derive(Default, Debug, Clone)]
pub(crate) struct Viewport {
    pub size: [i64; 2],
    pub hidden: std::collections::BTreeSet<usize>,
}

pub(crate) fn owner(rt: &Rt, d: H) -> Option<usize> {
    rt.host()
        .windows
        .keys()
        .copied()
        .find(|&id| object_arg(&rt.object_member(H(id), "__drawDevice")) == Some(d))
}

pub(crate) fn repaint(rt: &mut Rt, d: H) {
    if let Some(window) = owner(rt, d) {
        let host = rt.host_mut();
        let w = &host.windows[&window];
        for id in w.primary.into_iter().chain(w.views.iter().map(|v| v.layer)) {
            if let Some(l) = host.layers.get_mut(&id) {
                l.dirty = true;
            }
        }
    }
}

pub(crate) fn validate(rt: &Rt, window: H, d: H) -> Result<Option<[i64; 2]>> {
    let size = if rt
        .object_class_infos(d)
        .iter()
        .any(|name| name == "DrawDeviceD3D" || name == "Irrlicht.DrawDevice")
    {
        if owner(rt, d).is_some_and(|id| id != window.0) {
            return Err(TjsError::runtime("DrawDeviceD3D already attached"));
        }
        Some([
            rt.object_member(d, "__ddWidth").to_integer()?,
            rt.object_member(d, "__ddHeight").to_integer()?,
        ])
    } else {
        None
    };
    if size.is_some_and(|s| s.iter().any(|x| !(1..=i32::MAX as i64).contains(x))) {
        return Err(TjsError::invalid_param());
    }
    Ok(size)
}
pub(crate) fn bind(rt: &mut Rt, window: H, d: H, size: Option<[i64; 2]>) -> Result<()> {
    if let Some(old) = object_arg(&rt.object_member(window, "__drawDevice"))
        && let Some(layer) = rt.object_member(old, "__irrSurface").object_handle()
        && let Some(state) = rt.host_mut().layers.get_mut(&layer.0)
    {
        state.visible = false;
        state.dirty = true;
    }
    let visible = rt.object_member(d, "defaultVisible").is_truthy();
    let host = rt.host_mut();
    let w = host
        .windows
        .get_mut(&window.0)
        .ok_or_else(TjsError::invalid_param)?;
    w.viewport = size.map(|size| Viewport {
        size,
        ..Default::default()
    });
    for id in w.primary.into_iter().chain(w.views.iter().map(|v| v.layer)) {
        if !visible && let Some(view) = &mut w.viewport {
            view.hidden.insert(id);
        }
        if let Some(l) = host.layers.get_mut(&id) {
            l.dirty = true;
        }
    }
    Ok(())
}

pub(crate) fn attach(rt: &mut Rt, window: H, layer: H) {
    if let Some(d) = object_arg(&rt.object_member(window, "__drawDevice"))
        && !rt.object_member(d, "defaultVisible").is_truthy()
        && let Some(view) = rt
            .host_mut()
            .windows
            .get_mut(&window.0)
            .and_then(|w| w.viewport.as_mut())
    {
        view.hidden.insert(layer.0);
    }
}

fn resize(rt: &mut Rt, d: H, size: [i64; 2]) -> Result<()> {
    if size.iter().any(|n| !(1..=i32::MAX as i64).contains(n)) {
        return Err(TjsError::invalid_param());
    }
    rt.set_object_member(d, "__ddWidth", V::Integer(size[0]));
    rt.set_object_member(d, "__ddHeight", V::Integer(size[1]));
    if let Some(window) = owner(rt, d)
        && let Some(v) = rt
            .host_mut()
            .windows
            .get_mut(&window)
            .and_then(|w| w.viewport.as_mut())
    {
        v.size = size;
        repaint(rt, d);
    }
    Ok(())
}

pub(crate) fn d3d(rt: &mut Rt, d: H, args: &[V]) -> Result<()> {
    resize(
        rt,
        d,
        [
            need_int(args, 0, "DrawDeviceD3D")?,
            need_int(args, 1, "DrawDeviceD3D")?,
        ],
    )?;
    rt.set_object_member(d, "defaultVisible", V::Integer(1));
    for (axis, name, key, dest) in [
        (0, "width", "__ddWidth", "destWidth"),
        (1, "height", "__ddHeight", "destHeight"),
    ] {
        rt.register_object_native_property(
            d,
            name,
            move |rt, _| Ok(rt.object_member(d, key)),
            move |rt, _, v| {
                let mut size = [
                    rt.object_member(d, "__ddWidth").to_integer()?,
                    rt.object_member(d, "__ddHeight").to_integer()?,
                ];
                size[axis] = v.to_integer()?;
                resize(rt, d, size)
            },
        );
        rt.register_object_native_property(
            d,
            dest,
            move |rt, _| {
                Ok(V::Integer(
                    owner(rt, d).map_or(0, |id| rt.host().windows[&id].inner[axis]),
                ))
            },
            read_only,
        );
    }
    rt.register_object_native(d, "setSize", |rt: &mut Rt, t, a: Vec<V>| {
        let d = this_of(rt, t, "setSize")?;
        resize(
            rt,
            d,
            [need_int(&a, 0, "setSize")?, need_int(&a, 1, "setSize")?],
        )?;
        Ok(V::Void)
    });
    for (name, set) in [("getVisible", false), ("setVisible", true)] {
        rt.register_object_native(d, name, move |rt: &mut Rt, t, a: Vec<V>| {
            let d = this_of(rt, t, name)?;
            let index = need_int(&a, 0, name)?;
            let visible = if set {
                need_int(&a, 1, name)? != 0
            } else {
                false
            };
            let missing = if set { V::Void } else { V::Integer(0) };
            let Some(id) = owner(rt, d) else {
                return Ok(missing);
            };
            let host = rt.host_mut();
            let w = host.windows.get_mut(&id).unwrap();
            let root = if index == 0 {
                w.primary
            } else {
                w.views
                    .get(index.saturating_sub(1) as usize)
                    .map(|view| view.layer)
            };
            let (Some(root), Some(view)) = (root, &mut w.viewport) else {
                return Ok(missing);
            };
            if !set {
                return Ok(V::Integer((!view.hidden.contains(&root)).into()));
            }
            if visible {
                view.hidden.remove(&root);
            } else {
                view.hidden.insert(root);
            }
            if let Some(layer) = host.layers.get_mut(&root) {
                layer.dirty = true;
            }
            Ok(V::Void)
        });
    }
    Ok(())
}
