// SPDX-License-Identifier: MPL-2.0
//! In the 2022.3 Linux player the instance-ID entries (9a26f0, 9a2dd0)
//! tail-call the object registration bodies with a null cached pointer.
//! Both look up the same group-local ID and retain its reference count.
use super::*;

#[derive(Default)]
pub(super) struct Registry {
    next: u32,
    by_object: BTreeMap<i32, u32>,
    live: BTreeMap<u32, (i32, u32)>,
}

impl Registry {
    pub(super) fn retain(&mut self, object: i32) -> R<u32> {
        if let Some(&id) = self.by_object.get(&object) {
            let (_, count) = self
                .live
                .get_mut(&id)
                .ok_or_else(|| host("lost BRG registration"))?;
            *count = count
                .checked_add(1)
                .ok_or_else(|| host("BRG reference count overflow"))?;
            return Ok(id);
        }
        // Zero is invalid. Do not alias a retired ID on counter wrap.
        self.next = self
            .next
            .checked_add(1)
            .ok_or_else(|| host("BRG resource IDs exhausted"))?;
        self.live.insert(self.next, (object, 1));
        self.by_object.insert(object, self.next);
        Ok(self.next)
    }
    fn release(&mut self, id: u32) {
        let Some((object, count)) = self.live.get_mut(&id) else {
            return;
        };
        *count -= 1;
        if *count == 0 {
            self.by_object.remove(object);
            self.live.remove(&id);
        }
    }
    pub(super) fn get(&self, id: &u32) -> Option<&i32> {
        self.live.get(id).map(|(object, _)| object)
    }
}

#[derive(Clone, Copy)]
enum Resource {
    Mesh,
    Material,
}
impl Resource {
    fn container(self, g: &mut Group) -> &mut Registry {
        match self {
            Self::Mesh => &mut g.meshes,
            Self::Material => &mut g.materials,
        }
    }
    fn ty(self) -> &'static str {
        match self {
            Self::Mesh => "UnityEngine.Rendering.BatchMeshID",
            Self::Material => "UnityEngine.Rendering.BatchMaterialID",
        }
    }
    fn class(self) -> i32 {
        match self {
            Self::Mesh => 43,
            Self::Material => 21,
        }
    }
    fn resolve(self, e: &Engine, v: &Value) -> R<Option<i32>> {
        let w = e.world()?;
        let id = match v {
            Value::I32(raw) => w.generation_from_instance_id(*raw),
            _ if v.is_null() => None,
            _ => Some(w.id(v)?),
        };
        Ok(id.filter(|&id| w.obj(id).is_ok_and(|o| o.class == self.class())))
    }
    fn register(self, e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
        let h = handle(vm, &a[0])?;
        let obj = self.resolve(e, &a[1])?;
        let id = {
            let mut gfx = e.gfx()?;
            let g = gfx
                .brg
                .live
                .get_mut(&h)
                .ok_or_else(|| host("destroyed BatchRendererGroup"))?;
            match obj {
                Some(obj) => self.container(g).retain(obj)?,
                None => 0,
            }
        };
        let value = encode_u32_id(e, vm, self.ty(), id)?;
        if let Some(dest) = a.get(2) {
            crate::native::math::put(vm, dest, value)?;
            Ok(None)
        } else {
            Ok(Some(value))
        }
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (resource, suffix) in [(Resource::Mesh, "Mesh"), (Resource::Material, "Material")] {
        let register = format!("Register{suffix}");
        let injected = format!("{register}_Injected");
        on(
            vm,
            e,
            BRG,
            &[&register, &injected],
            1,
            false,
            move |e, vm, a| resource.register(e, vm, a),
        );
        on(vm, e, BRG, &[&injected], 2, false, move |e, vm, a| {
            resource.register(e, vm, a)
        });
        if e.unity_version.starts_with("2022.3.") {
            on(
                vm,
                e,
                BRG,
                &[&format!("{register}_InstanceID_Injected")],
                2,
                false,
                move |e, vm, a| resource.register(e, vm, a),
            );
        }
        let remove = format!("Unregister{suffix}");
        on(
            vm,
            e,
            BRG,
            &[&remove, &format!("{remove}_Injected")],
            1,
            false,
            move |e, vm, a| {
                let h = handle(vm, &a[0])?;
                let id = decode_u32_id(vm, &a[1])?;
                if let Some(group) = e.gfx()?.brg.live.get_mut(&h) {
                    resource.container(group).release(id)
                }
                Ok(None)
            },
        );
        let get = format!("GetRegistered{suffix}");
        on(
            vm,
            e,
            BRG,
            &[&get, &format!("{get}_Injected")],
            1,
            false,
            move |e, vm, a| {
                let h = handle(vm, &a[0])?;
                let id = decode_u32_id(vm, &a[1])?;
                let obj = e
                    .gfx()?
                    .brg
                    .live
                    .get_mut(&h)
                    .and_then(|g| resource.container(g).get(&id).copied());
                Ok(Some(e.world()?.wrapper_opt(obj)))
            },
        );
    }
}

#[test]
#[ignore = "requires 2022.3 player UnityEngine.CoreModule"]
fn original_brg_registration() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use anyhow::Context;
    let mut vm = Runtime::with_game_config(Default::default());
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let e = session::empty_engine_for_target(&version, [640, 360], Some(24));
    bind::install(&mut vm, &e);
    let brg = vm.find_type(asm, BRG)?;
    let int = vm.builtin("System.Int32");
    let group = vm.new_object(&brg)?;
    let obj = Value::Object(group);
    let ptr = vm
        .invoke_static(asm, BRG, "Create", &[obj.clone(), Value::NativeInt(0)])?
        .context("create")?;
    vm.set_field(group, "m_GroupHandle", ptr.clone())?;
    let h = handle(&mut vm, &obj)?;
    for (kind, suffix) in [(Resource::Mesh, "Mesh"), (Resource::Material, "Material")] {
        let ty = vm.find_type(asm, &format!("UnityEngine.{suffix}"))?;
        let asset = vm.new_object(&ty)?;
        let generation = bind::material::new_asset(
            &e,
            &mut vm,
            asset,
            kind.class(),
            "registered",
            Default::default(),
        )?;
        let raw = e.world()?.instance_id(generation)?;
        let reg =
            vm.find_method_by_signature(&brg, &format!("Register{suffix}"), &[int.clone()])?;
        let reg_obj = vm.find_method_by_signature(&brg, &format!("Register{suffix}"), &[ty])?;
        let get = vm.find_method(asm, BRG, &format!("GetRegistered{suffix}"), 1)?;
        let drop_ref = vm.find_method(asm, BRG, &format!("Unregister{suffix}"), 1)?;
        let zero = vm
            .invoke(reg.clone(), &[obj.clone(), Value::I32(0)])?
            .context("null id")?;
        assert_eq!(decode_u32_id(&mut vm, &zero)?, 0);
        let id = vm
            .invoke(reg.clone(), &[obj.clone(), Value::I32(raw)])?
            .context("instance ID")?;
        let key = decode_u32_id(&mut vm, &id)?;
        assert_ne!(key, 0);
        let second = vm
            .invoke(reg.clone(), &[obj.clone(), Value::I32(raw)])?
            .context("second retain")?;
        let third = vm
            .invoke(reg_obj, &[obj.clone(), Value::Object(asset)])?
            .context("object retain")?;
        assert_eq!(id, second);
        assert_eq!(id, third);
        for remaining in [2, 1, 0] {
            vm.invoke(drop_ref.clone(), &[obj.clone(), id.clone()])?;
            let visible = vm
                .invoke(get.clone(), &[obj.clone(), id.clone()])?
                .context("lookup")?;
            assert_eq!(
                visible,
                if remaining == 0 {
                    Value::Null
                } else {
                    Value::Object(asset)
                }
            );
            let mut gfx = e.gfx()?;
            let table = kind.container(gfx.brg.live.get_mut(&h).unwrap());
            assert_eq!(
                table.get(&key).copied(),
                (remaining > 0).then_some(generation)
            );
        }
        let fresh = vm
            .invoke(reg, &[obj.clone(), Value::I32(raw)])?
            .context("register again")?;
        assert_ne!(decode_u32_id(&mut vm, &fresh)?, key);
        assert_eq!(vm.invoke(get, &[obj.clone(), id])?, Some(Value::Null));
    }
    vm.invoke_static(asm, BRG, "Destroy", &[ptr])?;
    assert!(!e.gfx()?.brg.live.contains_key(&h));
    Ok(())
}
