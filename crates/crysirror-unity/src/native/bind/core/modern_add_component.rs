// SPDX-License-Identifier: MPL-2.0
//! Original Linux Mono typed GameObject AddComponent. Scope: ordinary scene
//! MonoBehaviours, Canvas components and their dependencies. Unsupported
//! native component construction deliberately remains distinct.
use super::{create_attached_component, modern_gameobject_activation::game_object};
use crate::native::{
    Engine, R, Shared,
    bind::props::mono6::{install_owned_handle_marshaller, matches_call},
    host, loader,
    world::Kind,
};
use crysirror_dotnet::clr::{
    MethodHandle, Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey,
};

const GO: &str = "UnityEngine.GameObject";
const NATIVE: &str = "Internal_AddComponentWithType_Injected";
const WRAPPER: &str = "Internal_AddComponentWithType";
const HELPERS: &str = "UnityEngine.AttributeHelperEngine";
const MAX_COMPONENT_PLAN: usize = 128;
const BAD_TYPE: &str = "AddComponent asking for invalid type";
const BASE_MONO: &str = "AddComponent with MonoBehaviour is not allowed. Create a class that derives from MonoBehaviour and add it instead.";

#[derive(Clone, Copy)]
struct Profile {
    mvid: u128,
    wire: u32,
    wrapper: u32,
    public: u32,
    marshal: u32,
    unmarshal: u32,
    system_type: u32,
    disallow: u32,
    require: u32,
}
fn profile(version: &str) -> Option<Profile> {
    let (mvid, wire, wrapper, marshal, unmarshal, system_type, disallow) = match version {
        "2023.2.22f1" => (
            0xc5c09f0e1d1bdf9f4c555dd4bccdd72c,
            0x06001f85,
            0x06001f4c,
            0x2b000137,
            0x2b00011e,
            0x01000006,
            0x06001dd1,
        ),
        "6000.0.85f2" => (
            0x87c5c6478850618f431bae44afc2c449,
            0x0600211e,
            0x060020df,
            0x2b000141,
            0x2b000128,
            0x01000006,
            0x06001f59,
        ),
        "6000.7.0f1" => (
            0x11e8b35fc869ae884484aa3113cf12a7,
            0x0600241e,
            0x060023d8,
            0x2b000163,
            0x2b000150,
            0x01000009,
            0x06002204,
        ),
        _ => return None,
    };
    Some(Profile {
        mvid,
        wire,
        wrapper,
        public: wrapper + 1,
        marshal,
        unmarshal,
        system_type,
        disallow,
        require: disallow + 1,
    })
}

struct Entry {
    asm: usize,
    p: Profile,
    go: TypeHandle,
    component: TypeHandle,
    mono: TypeHandle,
}

fn installed(vm: &Runtime, e: &Engine) -> Option<Entry> {
    let p = profile(&e.unity_version)?;
    let manager = e.bundles().ok()?.resource_file?;
    if e.files().ok()?.files.get(manager)?.file.platform != 24 {
        return None;
    }
    let (asm, a) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && u128::from_le_bytes(a.module_version_id) == p.mvid
    })?;
    let go = vm.find_type(asm, GO).ok()?;
    let component = vm.find_type(asm, "UnityEngine.Component").ok()?;
    let mono = vm.find_type(asm, "UnityEngine.MonoBehaviour").ok()?;
    let helpers = vm.find_type(asm, HELPERS).ok()?;
    let native = a.method(p.wire).ok()?;
    let wrapper = a.method(p.wrapper).ok()?;
    let public = a.method(p.public).ok()?;
    let params = [TypeSig::Class(p.system_type)];
    let returned = TypeSig::Class(component.token);
    let wc = wrapper.body.as_ref()?.code.as_slice();
    let pc = public.body.as_ref()?.code.as_slice();
    let passes = |offset: usize| pc.get(offset..offset + 4) == Some(&p.wrapper.to_le_bytes());
    if [
        go.assembly,
        component.assembly,
        mono.assembly,
        helpers.assembly,
    ] != [asm; 4]
        || native.owner != go.token
        || native.name != NATIVE
        || native.flags & 7 != 1
        || !matches_call(native, &[TypeSig::I, params[0].clone()], &TypeSig::I)
        || wrapper.owner != go.token
        || wrapper.name != WRAPPER
        || public.owner != go.token
        || public.name != "AddComponent"
        || public.flags & 7 != 6
        || [wrapper, public].iter().any(|m| {
            !m.signature.has_this
                || m.signature.generic_arity != 0
                || m.signature.params != params
                || m.signature.return_type != returned
        })
        || wc.len() != 28
        || wc[..2] != [0x02, 0x28]
        || wc[2..6] != p.marshal.to_le_bytes()
        || wc[16..18] != [0x03, 0x28]
        || wc[18..22] != p.wire.to_le_bytes()
        || wc[22] != 0x28
        || wc[23..27] != p.unmarshal.to_le_bytes()
        || wc[27] != 0x2a
        || !((pc.len() == 13 && pc[..4] == [0x00, 0x02, 0x03, 0x28] && passes(4))
            || (pc.len() == 8 && pc[..3] == [0x02, 0x03, 0x28] && passes(3)))
    {
        return None;
    }
    for (token, name, r) in [
        (
            p.disallow,
            "GetParentTypeDisallowingMultipleInclusion",
            params[0].clone(),
        ),
        (
            p.require,
            "GetRequiredComponents",
            TypeSig::SzArray(Box::new(params[0].clone())),
        ),
    ] {
        let m = a.method(token).ok()?;
        if m.owner != helpers.token
            || m.name != name
            || m.signature.has_this
            || m.signature.params != params
            || m.signature.return_type != r
            || m.signature.generic_arity != 0
            || m.body.is_none()
        {
            return None;
        }
    }
    Some(Entry {
        asm,
        p,
        go,
        component,
        mono,
    })
}

impl Entry {
    fn helper(&self, vm: &mut Runtime, token: u32, ty: &TypeHandle) -> R<Value> {
        let ty = Value::Object(vm.type_object(ty)?);
        vm.invoke(MethodHandle::new(self.asm, token), &[ty])?
            .ok_or_else(|| host("Unity AttributeHelperEngine returned no value"))
    }

    fn requires(&self, e: &Engine, vm: &mut Runtime, ty: &TypeHandle) -> R<Vec<TypeHandle>> {
        if !vm.type_assignable(ty, &self.mono)? {
            // AttributeHelperEngine stops at MonoBehaviour. Engine types
            // instead inherit Component directly, so use native metadata.
            return super::required_components(e, vm, ty);
        }
        let list = self.helper(vm, self.p.require, ty)?;
        if list.is_null() {
            return Ok(Vec::new());
        }
        vm.array_values(&list)?
            .iter()
            .filter(|v| !v.is_null())
            .map(|item| {
                vm.type_of_object(item)?
                    .ok_or_else(|| host("Unity RequireComponent did not yield a Type"))
            })
            .collect()
    }

    fn uniqueness(&self, vm: &mut Runtime, ty: &TypeHandle) -> R<Option<TypeHandle>> {
        if !vm.type_assignable(ty, &self.mono)? {
            let mut cursor = ty.clone();
            let mut parent = None;
            for _ in 0..MAX_COMPONENT_PLAN {
                let a = vm.assembly(cursor.assembly)?;
                if a.custom_attributes_for(cursor.token).any(|attr| {
                    a.custom_attribute_type_name(attr).ok().as_deref()
                        == Some("UnityEngine.DisallowMultipleComponent")
                }) {
                    parent = Some(cursor.clone());
                }
                if cursor == self.component {
                    return Ok(parent);
                }
                let base = a.type_def(cursor.token)?.extends
                    .ok_or_else(|| host("AddComponent: missing Component base"))?;
                cursor = vm.resolve_type(cursor.assembly, base, &cursor.generic_args, &[])?;
            }
            return Err(host("AddComponent: invalid component hierarchy"));
        }
        let v = self.helper(vm, self.p.disallow, ty)?;
        if v.is_null() {
            return Ok(None);
        }
        vm.type_of_object(&v)?
            .map(Some)
            .ok_or_else(|| host("Unity DisallowMultipleComponent did not yield a Type"))
    }

    fn invalid(&self, vm: &mut Runtime, ty: &TypeHandle) -> R<Option<String>> {
        if *ty == self.mono {
            return Ok(Some(BASE_MONO.into()));
        }
        let n = vm.type_name(ty)?;
        let leaf = n.rsplit('.').next().unwrap_or(&n);
        if !vm.type_assignable(ty, &self.mono)? {
            if *ty == self.go {
                return Ok(Some(
                    "Can't add component because 'GameObject' is not derived from Component."
                        .into(),
                ));
            }
            if vm.type_assignable(ty, &self.component)? {
                // Canvas components have real native state, including the
                // RectTransform prerequisite. Require the owning engine
                // modules, then run the same dependency plan as scripts.
                if matches!(
                    n.as_str(),
                    "UnityEngine.Canvas"
                        | "UnityEngine.CanvasGroup"
                        | "UnityEngine.CanvasRenderer"
                        | "UnityEngine.RectTransform"
                ) && let Some(ui) = super::super::ui::canvas_abi::for_core(vm, self.asm)
                    && ty.assembly
                        == if n == "UnityEngine.RectTransform" {
                            self.asm
                        } else {
                            ui
                        }
                    && ty.generic_args.is_empty()
                {
                    return Ok(None);
                }
                // Never map an unsupported native component to a generic
                // script or substitute an unverified native initialization.
                return Err(host(format!(
                    "AddComponent: managed script route does not construct native {n}"
                )));
            }
            return Ok(Some(format!(
                "AddComponent asking for \"{leaf}\" which is not a Unity engine type."
            )));
        }
        let a = vm.assembly(ty.assembly)?;
        let d = a.type_def(ty.token)?;
        if !ty.generic_args.is_empty() || a.generic_params.iter().any(|p| p.owner == ty.token) {
            return Ok(Some(format!(
                "Can't add script behaviour '{}'. Generic MonoBehaviours are not supported!",
                d.name
            )));
        }
        if d.flags & 0x80 != 0 {
            return Ok(Some(format!(
                "Can't add script behaviour '{}'. The script class can't be abstract!",
                d.name
            )));
        }
        if d.flags & 0x20 != 0 {
            return Ok(Some(format!(
                "Can't add script behaviour '{}'. The script can't be an interface!",
                d.name
            )));
        }
        if !d.methods.iter().any(|t| {
            a.method(*t).is_ok_and(|m| {
                m.name == ".ctor" && m.signature.has_this && m.signature.params.is_empty()
            })
        }) {
            return Err(host(
                "AddComponent: verified script construction needs the script's parameterless instance constructor",
            ));
        }
        Ok(None)
    }
}

struct Plan {
    have: Vec<TypeHandle>,
    order: Vec<TypeHandle>,
    visiting: Vec<TypeHandle>,
}
impl Plan {
    fn has(&self, vm: &mut Runtime, ty: &TypeHandle) -> R<bool> {
        for cur in self.have.iter().chain(&self.order) {
            if vm.type_assignable(cur, ty)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn conflict(
        &self,
        entry: &Entry,
        vm: &mut Runtime,
        ty: &TypeHandle,
        name: &str,
    ) -> R<Option<String>> {
        if let Some(parent) = entry.uniqueness(vm, ty)? {
            for cur in self.have.iter().chain(&self.order) {
                if vm.type_assignable(cur, &parent)? {
                    return Ok(Some(format!(
                        "Can't add '{}' to {name} because a '{}' is already added to the game object!",
                        vm.type_name(ty)?,
                        vm.type_name(cur)?
                    )));
                }
            }
        }
        Ok(None)
    }

    /// Preflight all required types before calling any constructor or altering
    /// membership. A missing native prerequisite is not a fake Component.
    fn add(
        &mut self,
        entry: &Entry,
        e: &Engine,
        vm: &mut Runtime,
        ty: &TypeHandle,
        name: &str,
    ) -> R<Option<String>> {
        if self.visiting.contains(ty)
            || self.order.len() + self.visiting.len() >= MAX_COMPONENT_PLAN
        {
            return Err(host(
                "AddComponent: cyclic or oversized required-component plan",
            ));
        }
        if let Some(reason) = entry.invalid(vm, ty)? {
            return Ok(Some(reason));
        }
        if let Some(reason) = self.conflict(entry, vm, ty, name)? {
            return Ok(Some(reason));
        }
        self.visiting.push(ty.clone());
        for req in entry.requires(e, vm, ty)? {
            if !self.has(vm, &req)? {
                if let Some(reason) = self.add(entry, e, vm, &req, name)? {
                    return Ok(Some(reason));
                }
            }
        }
        self.visiting.pop();
        // A required sibling may itself introduce a disallowed instance.
        if let Some(reason) = self.conflict(entry, vm, ty, name)? {
            return Ok(Some(reason));
        }
        self.order.push(ty.clone());
        Ok(None)
    }
}

fn live_components(e: &Engine, go: i32) -> R<(String, Vec<TypeHandle>)> {
    let w = e.world()?;
    let g = w.go(go)?;
    if g.scene == loader::ASSET_SCENE || !w.scene(g.scene).is_some_and(|s| s.loaded) {
        return Err(host(
            "AddComponent: target is not an owned loaded-scene GameObject",
        ));
    }
    let mut have = Vec::with_capacity(g.components.len());
    for id in &g.components {
        let o = w.obj(*id)?;
        if matches!(&o.kind, Kind::Script(s) if s.destroying) {
            return Err(host(
                "AddComponent: construction during current component teardown is not verified",
            ));
        }
        have.push(o.ty.clone());
    }
    Ok((w.obj(go)?.name.clone(), have))
}

fn run(entry: &Entry, e: &Engine, vm: &mut Runtime, args: &[Value]) -> R<Option<Value>> {
    let [receiver @ Value::NativeInt(_), raw_ty] = args else {
        return Err(host(
            "AddComponent requires IntPtr and a reflected System.Type",
        ));
    };
    let go = game_object(e, vm, &entry.go, receiver)?;
    let (name, have) = live_components(e, go)?;
    let rejected = |why: String| {
        e.warn(why);
        Ok(Some(Value::NativeInt(0)))
    };
    if raw_ty.is_null() {
        return rejected(BAD_TYPE.into());
    }
    let ty = vm
        .type_of_object(raw_ty)?
        .ok_or_else(|| host("AddComponent needs an actual reflected System.Type"))?;
    let mut plan = Plan {
        have,
        order: Vec::new(),
        visiting: Vec::new(),
    };
    if let Some(reason) = plan.add(entry, e, vm, &ty, &name)? {
        return rejected(reason);
    }
    let mut result = None;
    for next in plan.order {
        // Constructors/Awake can synchronously modify membership. Never
        // return a now-retired wrapper or add past an invalidated requirement.
        let (_, have) = live_components(e, go)?;
        let current = Plan {
            have,
            order: Vec::new(),
            visiting: Vec::new(),
        };
        for req in entry.requires(e, vm, &next)? {
            if !current.has(vm, &req)? {
                return Err(host(
                    "AddComponent: a required component retired before publication",
                ));
            }
        }
        if let Some(reason) = current.conflict(entry, vm, &next, &name)? {
            return rejected(reason);
        }
        result = Some(create_attached_component(e, vm, go, &next)?);
    }
    let id = result.ok_or_else(|| host("AddComponent: empty checked construction plan"))?;
    let mut w = e.world()?;
    if w.owner(id).ok() != Some(go) || !w.go(go)?.components.contains(&id) {
        return Ok(Some(Value::NativeInt(0)));
    }
    Ok(Some(Value::NativeInt(w.marshal_handle(vm, id)?)))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) -> bool {
    let Some(entry) = installed(vm, e) else {
        return false;
    };
    if vm.has_any_binding(GO, NATIVE, 2, true) || !install_owned_handle_marshaller(vm, e) {
        return false;
    }
    let e = e.clone();
    vm.bind(
        MethodKey::new(GO, NATIVE, &["System.IntPtr", "System.Type"], true),
        move |vm, args| run(&entry, &e, vm, args),
    );
    true
}

#[cfg(test)]
#[path = "modern_add_component_tests.rs"]
mod tests;
