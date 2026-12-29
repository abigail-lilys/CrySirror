// SPDX-License-Identifier: MPL-2.0
//! The experimental XR subsystem ABI from XRModule 2018.2. Providers own
//! descriptors, the managed module roots instances in its own registry.
use super::*;
const MAN: &str = "UnityEngine.Experimental.SubsystemManager";
const SUB: &str = "UnityEngine.Experimental.Subsystem";
const DESC: &str = "UnityEngine.Experimental.Internal_SubsystemDescriptors";
const INST: &str = "UnityEngine.Experimental.Internal_SubsystemInstances";
const MOCK_DESC: &str = "UnityEngine.Experimental.XR.XRInputSubsystemDescriptor";
const MOCK_INST: &str = "UnityEngine.Experimental.XR.XRInputSubsystem";
#[derive(Default, Clone, Debug)]
pub(super) struct Registry {
    mapped: bool,
    descriptor: Option<isize>,
    generation: isize,
    instance: Option<isize>,
    linked: bool,
    running: bool,
}
impl Registry {
    pub(super) fn suspended(&self) -> bool {
        self.instance.is_some() && !self.running
    }
    fn validate(&self, id: isize) -> R<()> {
        if self.instance != Some(id) {
            return Err(host("XR subsystem instance was destroyed"));
        }
        Ok(())
    }
    fn identity(&self, id: isize) -> R<&'static str> {
        if self.descriptor != Some(id) {
            return Err(host("unknown XR provider descriptor"));
        }
        Ok("VRTestMock")
    }
}
pub(super) fn discover(e: &Engine, vm: &mut Runtime) -> R<()> {
    if !e.since(2018, 1) || e.since(2019, 1) {
        return Ok(());
    }
    {
        let input = e.input()?;
        let r = &input.tracking.registry;
        if !r.mapped || r.descriptor.is_some() || input.tracking.nodes.is_empty() {
            return Ok(());
        }
    }
    let ty = e.managed_type(vm, MOCK_DESC)?;
    let obj = vm.new_object(&ty)?;
    let ptr = vm.allocate_domain_storage(8, 8)? as isize;
    e.input()?.tracking.registry.descriptor = Some(ptr);
    if let Err(err) = vm.invoke_static(
        ty.assembly,
        DESC,
        "Internal_InitializeManagedDescriptor",
        &[Value::NativeInt(ptr), Value::Object(obj)],
    ) {
        e.input()?.tracking.registry.descriptor = None;
        vm.release_domain_storage(ptr as usize)?;
        return Err(err);
    }
    Ok(())
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2018, 1) || e.since(2019, 1) {
        return;
    }
    on(
        vm,
        e,
        MAN,
        &["StaticConstructScriptingClassMap"],
        0,
        true,
        |e, vm, _| {
            for name in [DESC, INST, MOCK_DESC, MOCK_INST] {
                e.managed_type(vm, name)?;
            }
            e.input()?.tracking.registry.mapped = true;
            discover(e, vm)?;
            Ok(None)
        },
    );
    on(vm, e, DESC, &["GetId"], 1, true, |e, vm, a| {
        let name = e
            .input()?
            .tracking
            .registry
            .identity(a[0].as_native_int()?)?;
        e.string(vm, name)
    });
    on(vm, e, DESC, &["Create"], 1, true, |e, vm, a| {
        let ty = e.managed_type(vm, MOCK_INST)?;
        let id = {
            let mut input = e.input()?;
            let r = &mut input.tracking.registry;
            r.identity(a[0].as_native_int()?)?;
            if let Some(id) = r.instance {
                return Ok(Some(Value::NativeInt(id)));
            }
            r.generation = r
                .generation
                .checked_add(1)
                .ok_or_else(|| host("XR handle overflow"))?;
            r.generation
        };
        let obj = vm.new_object(&ty)?;
        e.input()?.tracking.registry.instance = Some(id);
        if let Err(err) = vm.invoke_static(
            ty.assembly,
            INST,
            "Internal_InitializeManagedInstance",
            &[Value::NativeInt(id), Value::Object(obj)],
        ) {
            e.input()?.tracking.registry.instance = None;
            return Err(err);
        }
        Ok(Some(Value::NativeInt(id)))
    });
    on(vm, e, SUB, &["SetHandle"], 1, false, |e, vm, a| {
        if a[0] != a[1] {
            return Err(host("XR handle owner mismatch"));
        }
        let ptr = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
        let mut i = e.input()?;
        let r = &mut i.tracking.registry;
        r.validate(ptr)?;
        r.linked = true;
        Ok(None)
    });
    for (name, start) in [("Start", true), ("Stop", false)] {
        on(vm, e, SUB, &[name], 0, false, move |e, vm, a| {
            let ptr = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
            let mut i = e.input()?;
            let r = &mut i.tracking.registry;
            r.validate(ptr)?;
            if !r.linked {
                return Err(host("unlinked XR subsystem"));
            }
            r.running = start;
            Ok(None)
        });
    }
    on(
        vm,
        e,
        MAN,
        &["DestroyInstance_Internal"],
        1,
        true,
        |e, _, a| {
            let mut i = e.input()?;
            let r = &mut i.tracking.registry;
            r.validate(a[0].as_native_int()?)?;
            r.instance = None;
            r.linked = false;
            r.running = false;
            Ok(None)
        },
    );
}
#[test]
fn stale_handles_and_suspension() {
    let mut r = Registry {
        instance: Some(4),
        descriptor: Some(3),
        ..Default::default()
    };
    assert!(r.identity(4).is_err());
    assert!(r.suspended());
    r.running = true;
    assert!(!r.suspended());
    r.instance = None;
    assert!(r.validate(4).is_err());
}
