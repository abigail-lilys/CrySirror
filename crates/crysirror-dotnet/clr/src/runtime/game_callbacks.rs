// SPDX-License-Identifier: MPL-2.0
//! Game domains exchange opaque, typed handles with the embedding host.
//! No handle is an address. No foreign import or native thunk is involved.
use super::*;
use std::sync::atomic::{AtomicIsize, Ordering};

const TOKEN: u32 = 0xf9e3_0002;
const LIMIT: usize = 8192;
static NEXT: AtomicIsize = AtomicIsize::new(-1);

#[derive(Default)]
pub(super) struct Registry {
    objects: HashMap<isize, ObjectRef>,
    reverse: HashMap<ObjectRef, isize>,
    host: HashMap<isize, (RootedObject, HostCallback, MethodSig)>,
}

impl Runtime {
    fn reserve_game_handle(&mut self) -> Result<isize> {
        if !self.game_host {
            return Err(invalid("callback requires a game domain"));
        }
        if self.game_callbacks.objects.len() >= LIMIT {
            let domain = &mut **self;
            let registry = &mut domain.game_callbacks;
            registry.objects.retain(|_, obj| domain.heap.is_live(*obj));
            registry
                .reverse
                .retain(|_, id| registry.objects.contains_key(id));
            if registry.objects.len() >= LIMIT {
                return Err(Error::ResourceLimit("game callback table full".into()));
            }
        }
        self.game_callbacks
            .objects
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        self.game_callbacks
            .reverse
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |x| x.checked_sub(1))
            .map_err(|_| Error::ResourceLimit("game callback handle exhaustion".into()))
    }
    /// Publish a host implementation of a concrete managed delegate for this
    /// domain. The registry owns one delegate root for the domain lifetime.
    pub fn register_game_callback(
        &mut self,
        ty: &TypeHandle,
        callback: HostCallback,
    ) -> Result<isize> {
        if ty.is_builtin() || !ty.generic_args.is_empty() || !self.delegate_type(ty)? {
            return Err(invalid("host callback requires a concrete delegate"));
        }
        let image = self.assembly(ty.assembly)?;
        let invoke = image
            .type_def(ty.token)?
            .methods
            .iter()
            .filter_map(|t| image.method(*t).ok())
            .find(|m| m.name == "Invoke")
            .ok_or_else(|| invalid("missing callback Invoke"))?;
        let mut sig = invoke.signature.clone();
        if !sig.has_this
            || sig.explicit_this
            || sig.generic_arity != 0
            || sig.sentinel.is_some()
            || sig.params.len() > 64
        {
            return Err(invalid("unsupported game callback signature"));
        }
        sig.has_this = false;
        sig.params.insert(0, TypeSig::I);
        let handle = self.reserve_game_handle()?;
        self.game_callbacks
            .host
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        let mut method = MethodHandle::new(usize::MAX, TOKEN);
        method.type_args.push(ty.clone());
        let obj = self.heap.allocate(ObjectData::Delegate {
            ty: ty.clone(),
            invocations: vec![DelegateTarget {
                method,
                target: Value::NativeInt(handle),
            }],
        })?;
        let root = self.root(obj)?;
        self.game_callbacks
            .host
            .insert(handle, (root, callback, sig));
        self.game_callbacks.objects.insert(handle, obj);
        self.game_callbacks.reverse.insert(obj, handle);
        Ok(handle)
    }
    /// Managed callers keep their delegates alive. Native consumers that
    /// retain one after the call must hold a root until unregistration.
    pub fn game_callback_handle(&mut self, object: ObjectRef) -> Result<isize> {
        let ObjectData::Delegate { ty, .. } = self.heap.get(object)? else {
            return Err(invalid("not a managed delegate"));
        };
        if !ty.generic_args.is_empty() {
            return Err(managed("System.ArgumentException", "generic delegate type"));
        }
        if let Some(id) = self.game_callbacks.reverse.get(&object) {
            return Ok(*id);
        }
        let handle = self.reserve_game_handle()?;
        self.game_callbacks.objects.insert(handle, object);
        self.game_callbacks.reverse.insert(object, handle);
        Ok(handle)
    }
    /// Resolve the exact delegate type and heap generation in this domain.
    pub fn game_callback(&self, handle: isize, ty: &TypeHandle) -> Result<ObjectRef> {
        let obj = *self
            .game_callbacks
            .objects
            .get(&handle)
            .ok_or_else(|| Error::InvalidHandle("unknown game callback".into()))?;
        match self.heap.get(obj)? {
            ObjectData::Delegate { ty: actual, .. } if actual == ty => Ok(obj),
            _ => Err(managed(
                "System.InvalidCastException",
                "incompatible game callback type",
            )),
        }
    }
    /// Resolve only a live game-domain delegate with the exact requested
    /// primitive signature. Never interpret an address as a function pointer.
    pub fn game_callback_for_signature(
        &self,
        handle: isize,
        params: &[TypeSig],
        result: TypeSig,
    ) -> Result<ObjectRef> {
        let obj = *self.game_callbacks.objects.get(&handle)
            .ok_or_else(|| Error::InvalidHandle("unknown game callback".into()))?;
        let ObjectData::Delegate { ty, .. } = self.heap.get(obj)? else {
            return Err(invalid("expected a live game delegate"));
        };
        let image = self.assembly(ty.assembly)?;
        let sig = &image.type_def(ty.token)?.methods.iter()
            .filter_map(|t| image.method(*t).ok()).find(|m| m.name == "Invoke")
            .ok_or_else(|| invalid("missing delegate Invoke"))?.signature;
        if !sig.has_this || sig.explicit_this || sig.generic_arity != 0 || sig.sentinel.is_some()
            || sig.calling_convention != 0 || sig.params != params || sig.return_type != result
        {
            return Err(managed("System.InvalidCastException", "incompatible game callback signature"));
        }
        Ok(obj)
    }

    pub(super) fn game_callback_target(
        &mut self,
        inv: &DelegateTarget,
        arguments: &[Value],
    ) -> Option<VmResult<(CallTarget, Vec<Value>)>> {
        if inv.method.assembly != usize::MAX || inv.method.token != TOKEN {
            return None;
        }
        Some((|| {
            let ty = inv
                .method
                .type_args
                .first()
                .ok_or_else(|| invalid("missing game delegate type"))?;
            let id = inv.target.as_native_int()?;
            self.game_callback(id, ty)?;
            let (_, _, sig) = self
                .game_callbacks
                .host
                .get(&id)
                .ok_or_else(|| invalid("unregistered host callback"))?;
            if sig.params.len() != arguments.len() + 1 {
                return Err(invalid("wrong host argument count").into());
            }
            let signature = sig.clone();
            let mut owner = self.builtin_type("UnityClr.GameCallback");
            owner.generic_args.push(ty.clone());
            let method = ExternalMethod {
                owner,
                signature,
                assembly: ty.assembly,
                name: "Invoke".into(),
                method_args: vec![],
                method_token: Some(TOKEN),
            };
            let mut args = vec![inv.target.clone()];
            args.extend_from_slice(arguments);
            Ok((CallTarget::External(Arc::new(method)), args))
        })())
    }
    pub(super) fn game_callback_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if e.method_token != Some(TOKEN) || !e.owner.is_builtin() {
            return None;
        }
        Some((|| {
            let ty = e
                .owner
                .generic_args
                .first()
                .ok_or_else(|| invalid("host callback type"))?;
            let id = args
                .first()
                .ok_or_else(|| invalid("host callback handle"))?
                .as_native_int()?;
            self.game_callback(id, ty)?;
            let (_, callback, sig) = self
                .game_callbacks
                .host
                .get(&id)
                .ok_or_else(|| invalid("missing host callback"))?;
            if e.signature != *sig
                || e.assembly != ty.assembly
                || e.name != "Invoke"
                || self.base_type_name(&e.owner)? != "UnityClr.GameCallback"
            {
                return Err(invalid("host callback signature mismatch").into());
            }
            let callback = callback.clone();
            self.call_host_binding(&callback, &args[1..])
                .map_err(Into::into)
        })())
    }
}
