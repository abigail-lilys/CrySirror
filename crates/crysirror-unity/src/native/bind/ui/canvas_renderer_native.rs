// SPDX-License-Identifier: MPL-2.0
//! Reviewed Linux Mono CanvasRenderer static marshalling ABI. The original
//! managed wrappers run; they update the existing per-renderer draw state.
use super::{CLASS_CANVAS_GROUP, CLASS_CANVAS_RENDERER, parent_go, renderer, update};
use crate::native::{
    Engine, R, Shared,
    bind::props::mono6::{component_receiver, matches_call, valid_reference},
    host,
    math::{bool_arg, boolean},
    world::Kind,
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey};

#[cfg(test)]
const CORE: &str = "UnityEngine.CoreModule";
const OWNER: &str = "UnityEngine.CanvasRenderer";
const COLOR: &str = "UnityEngine.Color";
const RECT: &str = "UnityEngine.Rect";

#[derive(Clone, Copy)]
enum Op {
    Cull,
    SetCull,
    Color,
    SetColor,
    InheritedAlpha,
    HasClip,
    EnableClip,
    DisableClip,
}

const CALLS: [(&str, Op); 8] = [
    ("get_hasRectClipping_Injected", Op::HasClip),
    ("get_cull_Injected", Op::Cull),
    ("set_cull_Injected", Op::SetCull),
    ("SetColor_Injected", Op::SetColor),
    ("GetColor_Injected", Op::Color),
    ("EnableRectClipping_Injected", Op::EnableClip),
    ("DisableRectClipping_Injected", Op::DisableClip),
    ("GetInheritedAlpha_Injected", Op::InheritedAlpha),
];

type Bindings = (TypeHandle, Vec<(MethodKey, Op, Option<TypeHandle>)>);

fn profile(vm: &mut Runtime, version: &str) -> Option<Bindings> {
    let (ui, core) = super::canvas_abi::modules(vm, version)?;
    let owner = vm.find_type(ui, OWNER).ok()?;
    if owner.assembly != ui {
        return None;
    }
    let color = vm.find_type(core, COLOR).ok()?;
    let rect = vm.find_type(core, RECT).ok()?;
    if color.assembly != core || rect.assembly != core {
        return None;
    }
    let mut calls = Vec::with_capacity(CALLS.len());
    for (name, op) in CALLS {
        let arity = if matches!(
            op,
            Op::HasClip | Op::Cull | Op::DisableClip | Op::InheritedAlpha
        ) {
            1
        } else {
            2
        };
        let token = vm.find_method(ui, OWNER, name, arity).ok()?.token;
        let kind = match op {
            Op::Color | Op::SetColor => Some((&color, "UnityEngine.Color&")),
            Op::EnableClip => Some((&rect, "UnityEngine.Rect&")),
            _ => None,
        };
        let (key, byref) = {
            let method = vm.assembly(ui).ok()?.method(token).ok()?;
            let mut sig = vec![TypeSig::I];
            let mut names = vec!["System.IntPtr"];
            let ret = match op {
                Op::Cull | Op::HasClip => TypeSig::Bool,
                Op::InheritedAlpha => TypeSig::R4,
                _ => TypeSig::Void,
            };
            let mut byref = None;
            if matches!(op, Op::SetCull) {
                sig.push(TypeSig::Bool);
                names.push("System.Boolean");
            }
            if let Some((_, key_name)) = kind {
                let TypeSig::ByRef(inner) = method.signature.params.get(1)? else {
                    return None;
                };
                let TypeSig::ValueType(reference) = **inner else {
                    return None;
                };
                byref = Some(reference);
                sig.push(TypeSig::ByRef(Box::new(TypeSig::ValueType(reference))));
                names.push(key_name);
            }
            if method.owner != owner.token
                || method.name != name
                || method.flags & 7 != 1
                || !matches_call(method, &sig, &ret)
                || vm.has_any_binding(OWNER, name, sig.len(), true)
            {
                return None;
            }
            (MethodKey::new(OWNER, name, &names, true), byref)
        };
        let ref_type = match (byref, kind) {
            (Some(reference), Some((expected, _))) => {
                let got = vm.resolve_type(ui, reference, &[], &[]).ok()?;
                if got != *expected {
                    return None;
                }
                Some(got)
            }
            (None, None) => None,
            _ => return None,
        };
        calls.push((key, op, ref_type));
    }
    Some((owner, calls))
}

fn inherited_alpha(e: &Engine, id: i32) -> R<f32> {
    let w = e.world()?;
    let mut node = Some(w.owner(id)?);
    let mut alpha = 1.0;
    while let Some(go) = node {
        // The native lookup finds the first CanvasGroup on this object.
        // A disabled group is then skipped, not replaced by another group.
        let group = w.go(go)?.components.iter().find_map(|&id| {
            let object = w.objects.get(&id)?;
            match &object.kind {
                Kind::Component(state) if object.class == CLASS_CANVAS_GROUP => Some(state),
                _ => None,
            }
        });
        if let Some(group) = group.filter(|g| g.enabled) {
            alpha *= group.fields.float("m_Alpha").unwrap_or(1.0) as f32;
            if group.fields.bool("m_IgnoreParentGroups").unwrap_or(false) {
                break;
            }
        }
        node = parent_go(&w, go);
    }
    Ok(alpha)
}

// The Linux 6000.7 player shares the submitted geometry (+0x40) with
// a separate lazy Mesh (+0x148). Replacing or clearing the submission
// destroys that view, even if the same source Mesh is submitted again.
pub(super) fn replace_mesh(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    mesh: Option<std::sync::Arc<crate::native::gfx::MeshData>>,
) -> R<()> {
    let old = {
        let mut gfx = e.gfx()?;
        let state = gfx.renderers.entry(id).or_default();
        state.mesh = mesh;
        state.mesh_view.take()
    };
    if let Some(view) = old
        && let Some(obj) = e.world()?.forget(vm, view)?
    {
        e.gfx()?.forget_asset(view, obj.class);
    }
    Ok(())
}

// 2022.3.62f3 player.so UI::CanvasRenderer::GetMesh (0x1438140)
// retains the view at +0x130, sharing vertex data (+0x48) with the
// submission, then calls Mesh::RecalculateBounds at 0x1438866.
fn mesh_view(e: &Engine, vm: &mut Runtime, id: i32, mesh_type: &TypeHandle) -> R<Option<i32>> {
    let (mesh, view) = {
        let gfx = e.gfx()?;
        let Some(state) = gfx.renderers.get(&id) else {
            return Ok(None);
        };
        let Some(mesh) = state.mesh.clone() else {
            return Ok(None);
        };
        (mesh, state.mesh_view)
    };
    let mut w = e.world()?;
    let view = if let Some(existing) = view.filter(|v| w.obj(*v).is_ok()) {
        existing
    } else {
        let wrapper = vm.new_object(mesh_type)?;
        let view = w.allocate_id(false);
        w.insert(
            vm,
            view,
            wrapper,
            crate::native::bind::mesh::CLASS_MESH,
            mesh_type.clone(),
            String::new(),
            Kind::Asset(crate::native::world::Asset {
                source: None,
                fields: None,
            }),
        )?;
        // Preserve the shared revision until one Mesh writes via copy-on-write.
        let mut gfx = e.gfx()?;
        let mut mesh = mesh;
        let bounds = mesh.geometry_bounds();
        if mesh.bounds != bounds {
            std::sync::Arc::make_mut(&mut mesh).bounds = bounds;
        }
        gfx.meshes.insert(view, mesh);
        gfx.renderers.entry(id).or_default().mesh_view = Some(view);
        view
    };
    Ok(Some(view))
}

fn install_direct_mesh(vm: &mut Runtime, e: &Shared) {
    let Ok(owner) = e.managed_type(vm, OWNER) else {
        return;
    };
    let Ok(get) = vm.find_method(owner.assembly, OWNER, "GetMesh", 0) else {
        return;
    };
    let Ok(image) = vm.assembly(owner.assembly) else {
        return;
    };
    let Ok(method) = image.method(get.token) else {
        return;
    };
    let sig = &method.signature;
    if method.owner != owner.token
        || !sig.has_this
        || method.impl_flags != 0x1000
        || method.body.is_some()
        || sig.generic_arity != 0
        || !sig.params.is_empty()
        || !matches!(sig.return_type, TypeSig::Class(t) if image.type_name(t).is_ok_and(|n| n=="UnityEngine.Mesh"))
        || vm.has_any_binding(OWNER, "GetMesh", 0, false)
    {
        return;
    }
    let Ok(mesh_type) = e.managed_type(vm, "UnityEngine.Mesh") else {
        return;
    };
    let e = e.clone();
    vm.bind(
        MethodKey::new(OWNER, "GetMesh", &[], false),
        move |vm, a| {
            let id = e.world()?.id(&a[0])?;
            if e.world()?.obj(id)?.class != CLASS_CANVAS_RENDERER {
                return Err(host("CanvasRenderer.GetMesh requires a CanvasRenderer"));
            }
            let view = mesh_view(&e, vm, id, &mesh_type)?;
            Ok(Some(e.world()?.wrapper_opt(view)))
        },
    );
}

pub(super) fn install_mesh(vm: &mut Runtime, e: &Shared) {
    install_direct_mesh(vm, e);
    const GET: &str = "GetMesh_Injected";
    // A procedural submission has no dependency on globalgamemanagers.
    // Require the player target and both exact managed modules.
    if e.build_target != Some(24) {
        return;
    }
    let Some((ui, core)) = super::canvas_abi::modules(vm, &e.unity_version) else {
        return;
    };
    let Ok(owner) = vm.find_type(ui, OWNER) else {
        return;
    };
    if owner.assembly != ui {
        return;
    }
    let Ok(get) = vm.find_method(ui, OWNER, GET, 1) else {
        return;
    };
    if !vm
        .assembly(ui)
        .and_then(|a| a.method(get.token))
        .is_ok_and(|m| {
            m.owner == owner.token
                && m.flags & 7 == 1
                && matches_call(m, &[TypeSig::I], &TypeSig::I)
        })
        || vm.has_any_binding(OWNER, GET, 1, true)
        || !crate::native::bind::props::mono6::install_owned_handle_marshaller(vm, e)
    {
        return;
    }
    let Ok(mesh_type) = vm.find_type(core, "UnityEngine.Mesh") else {
        return;
    };
    let e = e.clone();
    vm.bind(
        MethodKey::new(OWNER, GET, &["System.IntPtr"], true),
        move |vm, a| {
            let [this] = a else {
                return Err(host("CanvasRenderer.GetMesh expects a receiver"));
            };
            let this = component_receiver(&e, vm, &owner, CLASS_CANVAS_RENDERER, this)?;
            let id = e.world()?.id(&this)?;
            let Some(view) = mesh_view(&e, vm, id, &mesh_type)? else {
                return Ok(Some(Value::NativeInt(0)));
            };
            let mut w = e.world()?;
            Ok(Some(Value::NativeInt(w.marshal_handle(vm, view)?)))
        },
    );
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) -> bool {
    let Some(file) = e.bundles().ok().and_then(|b| b.resource_file) else {
        return false;
    };
    if !e
        .files()
        .is_ok_and(|files| files.files.get(file).is_some_and(|f| f.file.platform == 24))
    {
        return false;
    }
    let Some((owner, calls)) = profile(vm, &e.unity_version) else {
        return false;
    };
    for (key, op, ref_type) in calls {
        let e = e.clone();
        let owner = owner.clone();
        vm.bind(key, move |vm, args| {
            let Some((this, args)) = args.split_first() else {
                return Err(host("CanvasRenderer call needs an owner cookie"));
            };
            let this = component_receiver(&e, vm, &owner, CLASS_CANVAS_RENDERER, this)?;
            let id = e.world()?.id(&this)?;
            if let Some(ty) = &ref_type
                && !matches!(args, [r] if valid_reference(vm, r, Some(ty))?)
            {
                return Err(host(
                    "CanvasRenderer call needs an exact owned managed ByRef",
                ));
            }
            match (op, args) {
                (Op::Cull, []) => Ok(boolean(renderer(&e, id)?.cull)),
                (Op::SetCull, [value]) => {
                    let value = bool_arg(value)?;
                    update(&e, id, |state| state.cull = value)?;
                    Ok(None)
                }
                (Op::SetColor, [value]) => {
                    let value = e.layouts.color(vm, value)?;
                    // Store Color.a with RGB, not in the separate old-ABI
                    // alpha slot. The managed GetAlpha and SetAlpha call
                    // these Color wrappers, and draw multiplies by it once.
                    update(&e, id, |state| {
                        if state.color != value {
                            state.color = value;
                        }
                    })?;
                    Ok(None)
                }
                (Op::Color, [out]) => {
                    e.layouts.put_color(vm, out, renderer(&e, id)?.color)?;
                    Ok(None)
                }
                (Op::InheritedAlpha, []) => Ok(Some(Value::F32(inherited_alpha(&e, id)?))),
                (Op::HasClip, []) => Ok(boolean(renderer(&e, id)?.clip.is_some())),
                (Op::EnableClip, [rect]) => {
                    let [x, y, width, height] = e.layouts.rect(vm, rect)?;
                    // Managed Rect is xywh; the CPU canvas compositor takes
                    // corners in the existing root-canvas coordinate space.
                    update(&e, id, |state| {
                        state.clip = Some([x, y, x + width, y + height])
                    })?;
                    Ok(None)
                }
                (Op::DisableClip, []) => {
                    update(&e, id, |state| state.clip = None)?;
                    Ok(None)
                }
                _ => Err(host("unexpected CanvasRenderer call arity")),
            }
        });
    }
    true
}

#[cfg(test)]
mod tests;
