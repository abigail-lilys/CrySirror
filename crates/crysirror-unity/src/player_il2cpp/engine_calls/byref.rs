// SPDX-License-Identifier: MPL-2.0
//! Preserve CLR ref/out value arguments across il2cpp_runtime_invoke.
use super::*;

pub(super) struct Slot {
    index: usize,
    target: ManagedByRef,
    ty: TypeHandle,
    bytes: Vec<u8>,
}

impl Slot {
    pub(super) fn new(index: usize, target: ManagedByRef, ty: TypeHandle, size: usize) -> Self {
        Self {
            index,
            target,
            ty,
            bytes: vec![0; size],
        }
    }

    pub(super) fn write_back(self, vm: &mut Runtime) -> crysirror_dotnet::clr::Result<()> {
        let next = vm.native_value_from_image(&self.ty, &self.bytes)?;
        vm.write_byref(&self.target, next)
    }
}

impl GuestBridge {
    pub(super) fn invoke_with_refs(
        &self,
        method: u64,
        this: u64,
        args: &[InvokeArg<'_>],
        refs: &mut [Slot],
    ) -> Res<Outcome> {
        if refs.is_empty() {
            return self.invoke_guest_reentrant(method, this, args);
        }
        let p = self
            .guest
            .prepare_invoke(&mut self.machine.borrow_mut(), method, this, args)?;
        // The third runtime_invoke argument is void **params. Keep aliases
        // together, then snapshot modified pointees before finish frees them.
        let argv = p.args[2];
        let result = (|| -> Res<u64> {
            for (i, slot) in refs.iter().enumerate() {
                if let Some(prev) = refs[..i]
                    .iter()
                    .find(|r| r.target == slot.target && r.ty == slot.ty)
                {
                    let mut m = self.machine.borrow_mut();
                    let ptr = m.r64(argv + prev.index as u64 * 8)?;
                    m.w64(argv + slot.index as u64 * 8, ptr)?;
                }
            }
            let raw = self.drive_guest_call(p.entry, &p.args)?;
            let mut m = self.machine.borrow_mut();
            for slot in refs {
                let ptr = m.r64(argv + slot.index as u64 * 8)?;
                slot.bytes = m.read(ptr, slot.bytes.len())?;
            }
            Ok(raw)
        })();
        let mut m = self.machine.borrow_mut();
        match result {
            Ok(raw) => self.guest.finish_invoke(&mut m, p, raw),
            Err(e) => {
                self.guest.free_invoke(&mut m, p);
                Err(e)
            }
        }
    }
}

#[test]
#[ignore = "requires Win64 2020.3 IL2CPP metadata and player"]
fn original_guest_win64_byref_callbacks() -> Res<()> {
    let (mut vm, b, _) = crate::player_il2cpp::installed::boot()?;
    let _active = ActiveGuard::enter(&b);
    let ty = find(&vm, "UnityEngine.Mathf").unwrap();
    let method = clr(vm.find_method(ty.assembly, "UnityEngine.Mathf", "SmoothDamp", 6))?;
    let scalar = vm.builtin("System.Single");
    let array = clr(vm.new_array(scalar, vec![Value::F32(0.)]))?;
    let slot = ManagedByRef::ArrayElement { array, index: 0 };
    let args = [
        Value::F32(0.),
        Value::F32(1.),
        Value::ByRef(slot.clone()),
        Value::F32(0.5),
        Value::F32(100.),
        Value::F32(0.25),
    ];
    let Some(Value::F32(x)) = clr(b.invoke_guest_from_clr(&mut vm, &method, &args))? else {
        panic!("missing position")
    };
    let Value::F32(v) = clr(vm.read_byref(&slot))? else {
        panic!("missing velocity")
    };
    assert!((x - (1. - 2. / 2.715)).abs() < 1e-5, "{x}");
    assert!((v - 4. / 2.715).abs() < 1e-5, "{v}");
    Ok(())
}

#[test]
#[ignore = "requires Win64 2020.3 IL2CPP metadata and player"]
fn original_guest_win64_byref_structs() -> Res<()> {
    use glam::Vec3;
    let (mut vm, b, _) = crate::player_il2cpp::installed::boot()?;
    let _active = ActiveGuard::enter(&b);
    let layouts = &b.engine.layouts;
    // A managed wrapper reenters the engine with two independent ref Vector3s.
    let ty = find(&vm, "UnityEngine.Vector3").unwrap();
    let method = clr(vm.find_method(ty.assembly, "UnityEngine.Vector3", "OrthoNormalize", 2))?;
    let normal = clr(layouts.new_vec3(&mut vm, Vec3::X * 2.))?;
    let tangent = clr(layouts.new_vec3(&mut vm, Vec3::X + Vec3::Y))?;
    let array = clr(vm.new_array(ty, vec![normal, tangent]))?;
    let slots = [0, 1].map(|index| ManagedByRef::ArrayElement { array, index });
    let args = slots.clone().map(Value::ByRef);
    assert!(clr(b.invoke_guest_from_clr(&mut vm, &method, &args))?.is_none());
    for (slot, expected) in slots.iter().zip([Vec3::X, Vec3::Y]) {
        let value = clr(vm.read_byref(slot))?;
        assert_eq!(clr(layouts.vec3(&mut vm, &value))?, expected);
    }

    // The native parser returns Color32. The shipped managed wrapper
    // converts to float Color, including alpha, and writes the caller's out.
    let ty = find(&vm, "UnityEngine.ColorUtility").unwrap();
    let method = clr(vm.find_method(
        ty.assembly,
        "UnityEngine.ColorUtility",
        "TryParseHtmlString",
        2,
    ))?;
    let color = find(&vm, "UnityEngine.Color").unwrap();
    let sentinel = clr(layouts.new_color(&mut vm, [1.; 4]))?;
    let array = clr(vm.new_array(color, vec![sentinel]))?;
    let slot = ManagedByRef::ArrayElement { array, index: 0 };
    let text = Value::Object(clr(vm.string("#204080C0"))?);
    let args = [text, Value::ByRef(slot.clone())];
    assert_eq!(
        clr(b.invoke_guest_from_clr(&mut vm, &method, &args))?,
        Some(Value::I32(1))
    );
    let value = clr(vm.read_byref(&slot))?;
    for (actual, channel) in clr(layouts.color(&mut vm, &value))?
        .into_iter()
        .zip([32., 64., 128., 192.])
    {
        assert!((actual - channel / 255.).abs() < 1e-6, "{actual}");
    }
    Ok(())
}
