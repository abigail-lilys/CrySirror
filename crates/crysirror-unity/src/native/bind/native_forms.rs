// SPDX-License-Identifier: MPL-2.0
//! The same native operation changed its InternalCall shape between releases:
//! `get_x` returning a struct (2.x), `INTERNAL_get_x(out)` (3.x–2017),
//! `INTERNAL_CALL_X(self, ref …)` returning a struct (3.x–5.2) or writing it
//! (5.3+), and `x_Injected` (2018+). Types also moved namespace. A handler is
//! registered once; find the declaration this framework really has.
use super::{R, Runtime, Shared, Value, early_wrappers};
use crate::native::host;
use crysirror_dotnet::clr::{TypeHandle, metadata::TypeSig};

/// The name a type had before Unity moved it.
pub(crate) fn historical_type(name: &str) -> Option<String> {
    let short = name.strip_prefix("UnityEngine.")?;
    let old = match short {
        "Profiling.Profiler" => "Profiler".to_owned(),
        "XR.XRSettings" => "VR.VRSettings".to_owned(),
        "XR.XRDevice" => "VR.VRDevice".to_owned(),
        "XR.XRStats" => "VR.VRStats".to_owned(),
        "XR.InputTracking" => "VR.InputTracking".to_owned(),
        "AI.NavMesh" | "AI.NavMeshAgent" | "AI.NavMeshObstacle" | "AI.NavMeshPath" | "AI.NavMeshHit"
        | "AI.OffMeshLink" | "AI.OffMeshLinkData" | "AI.NavMeshTriangulation" | "AI.NavMeshPathStatus"
        | "AI.ObstacleAvoidanceType" | "AI.OffMeshLinkType" => short["AI.".len()..].to_owned(),
        "Networking.UnityWebRequest"
        | "Networking.UploadHandler"
        | "Networking.UploadHandlerRaw"
        | "Networking.DownloadHandler"
        | "Networking.DownloadHandlerBuffer"
        | "Networking.DownloadHandlerScript"
        | "Networking.DownloadHandlerTexture"
        | "Networking.DownloadHandlerAssetBundle" => format!("Experimental.{short}"),
        _ => return None,
    };
    Some(format!("UnityEngine.{old}"))
}

#[derive(Clone)]
pub(super) enum Shape {
    Same,
    /// The handler writes a trailing byref, the declaration returns it.
    Returned(TypeHandle),
    /// The handler returns the value, the declaration has a trailing byref.
    Written,
}

pub(super) struct Form {
    pub name: String,
    pub arity: usize,
    pub is_static: bool,
    pub shape: Shape,
}

/// Other declarations of the operation `handler` implements.
pub(super) fn forms(vm: &mut Runtime, e: &Shared, owner: &str, handler: &str, arity: usize, is_static: bool) -> R<Vec<Form>> {
    let Some(ty) = e.managed_type_if_loaded(vm, owner)? else { return Ok(Vec::new()) };
    if ty.is_builtin() {
        return Ok(Vec::new());
    }
    let (base, affixed) = early_wrappers::public_name(handler);
    let supplied = arity + usize::from(!is_static);
    let asm = vm.assembly(ty.assembly)?;
    let def = asm.type_def(ty.token)?;
    let icalls: Vec<_> = def
        .methods
        .iter()
        .filter_map(|t| asm.method(*t).ok())
        .filter(|m| m.body.is_none() && m.flags & 0x0400 == 0 && m.impl_flags & 0x1000 != 0 && m.impl_flags & 3 != 3)
        .collect();
    let mut found = Vec::new();
    for m in &icalls {
        let (candidate_base, candidate_affixed) = early_wrappers::public_name(&m.name);
        let sig = &m.signature;
        let params = sig.params.len();
        let declared_static = !sig.has_this;
        if candidate_base != base || (m.name == handler && params == arity && declared_static == is_static) {
            continue;
        }
        let arguments = params + usize::from(sig.has_this);
        let shape = if arguments == supplied && (affixed || candidate_affixed) {
            // A by-value struct result and a trailing out argument differ by
            // one operand, so equal counts carry the same operands.
            (None, false)
        } else if affixed && arguments + 1 == supplied && matches!(sig.return_type, TypeSig::ValueType(_)) {
            (Some(sig.return_type.clone()), false)
        } else if !affixed
            && candidate_affixed
            && arguments == supplied + 1
            && sig.return_type == TypeSig::Void
            && matches!(sig.params.last(), Some(TypeSig::ByRef(inner)) if matches!(**inner, TypeSig::ValueType(_)))
        {
            (None, true)
        } else {
            continue;
        };
        // The host key has no parameter types.
        let overloads = icalls
            .iter()
            .filter(|o| o.name == m.name && o.signature.params.len() == params && o.signature.has_this == sig.has_this)
            .count();
        if overloads == 1 {
            found.push((m.name.clone(), params, declared_static, shape));
        }
    }
    let mut out = Vec::with_capacity(found.len());
    for (name, arity, is_static, (returned, written)) in found {
        let shape = match returned {
            Some(sig) => Shape::Returned(vm.signature_type(ty.assembly, &sig, &[], &[])?),
            None if written => Shape::Written,
            None => Shape::Same,
        };
        out.push(Form { name, arity, is_static, shape });
    }
    Ok(out)
}

pub(super) fn call(
    vm: &mut Runtime,
    shape: &Shape,
    args: &[Value],
    f: impl FnOnce(&mut Runtime, &[Value]) -> R<Option<Value>>,
) -> R<Option<Value>> {
    match shape {
        Shape::Same => f(vm, args),
        Shape::Returned(ty) => early_wrappers::call_with_out(vm, ty, args, f),
        Shape::Written => {
            let (out, args) = args.split_last().ok_or_else(|| host("missing output argument"))?;
            let value = f(vm, args)?.ok_or_else(|| host("native handler returned no value"))?;
            crate::native::math::put(vm, out, value)?;
            Ok(None)
        }
    }
}
