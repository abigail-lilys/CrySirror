// SPDX-License-Identifier: MPL-2.0
//! The 2019.4 integrated subsystem registry. Native descriptors come only
//! from plugin `UnitySubsystemsManifest.json` files; the player loads no
//! provider plugin, so the registry is empty and no managed descriptor is
//! published. Handles reaching these calls therefore never name a live
//! native descriptor or instance.
//!
//! - `Internal_SubsystemDescriptors.Create/GetId` (275AE0/39CDD0) read the
//!   native descriptor: an unknown pointer is a host error.
//! - `SubsystemManager.DestroyInstance_Internal` (275E80) ignores null.
//! - Instance and descriptor accessors use the generated `_unity_self`
//!   check (ArgumentNullException) for a null `m_Ptr`.
//! - Subsystem analytics are not reported.
use super::*;
use crate::native::text;

const DESC: &str = "UnityEngine.Internal_SubsystemDescriptors";
const MAN: &str = "UnityEngine.SubsystemManager";
const INTEGRATED: &str = "UnityEngine.IntegratedSubsystem";
const EXAMPLE: &str = "UnityEngine.Subsystems.ExampleSubsystem";
const EXAMPLE_DESC: &str = "UnityEngine.Subsystems.ExampleSubsystemDescriptor";

fn unity_self(vm: &mut Runtime, this: &Value) -> R<isize> {
    let ptr = if this.is_null() {
        0
    } else {
        vm.get_field(this.as_object()?, "m_Ptr")?.as_native_int()?
    };
    if ptr == 0 {
        return Err(crysirror_dotnet::clr::Error::Managed {
            type_name: "System.ArgumentNullException".into(),
            message: "_unity_self".into(),
            stack_trace: Vec::new(),
        });
    }
    Ok(ptr)
}

fn no_native(kind: &str, ptr: isize) -> crysirror_dotnet::clr::Error {
    host(format!(
        "no native subsystem {kind} at {ptr:#x}: no provider plugin is loaded"
    ))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2019, 1) {
        return;
    }
    // 277D10 builds the managed class map before publishing descriptors.
    on(
        vm,
        e,
        MAN,
        &["StaticConstructScriptingClassMap"],
        0,
        true,
        |e, vm, _| {
            for name in [INTEGRATED, "UnityEngine.IntegratedSubsystemDescriptor"] {
                e.managed_type(vm, name)?;
            }
            Ok(None)
        },
    );
    on(vm, e, MAN, &["ReportSingleSubsystemAnalytics"], 1, true, |_, vm, a| {
        if !a[0].is_null() {
            text(vm, &a[0])?;
        }
        Ok(None)
    });
    on(vm, e, MAN, &["DestroyInstance_Internal"], 1, true, |_, _, a| {
        match a[0].as_native_int()? {
            0 => Ok(None),
            ptr => Err(no_native("instance", ptr)),
        }
    });
    on(vm, e, DESC, &["Create", "GetId"], 1, true, |_, _, a| {
        Err(no_native("descriptor", a[0].as_native_int()?))
    });

    on(vm, e, INTEGRATED, &["SetHandle"], 1, false, |_, vm, a| {
        Err(no_native("instance", unity_self(vm, &a[0])?))
    });
    on(
        vm,
        e,
        INTEGRATED,
        &["Start", "Stop", "Internal_IsRunning"],
        0,
        false,
        |_, vm, a| Err(no_native("instance", unity_self(vm, &a[0])?)),
    );
    on(vm, e, EXAMPLE, &["PrintExample", "GetBool"], 0, false, |_, vm, a| {
        Err(no_native("instance", unity_self(vm, &a[0])?))
    });
    on(
        vm,
        e,
        EXAMPLE_DESC,
        &[
            "get_supportsEditorMode",
            "get_disableBackbufferMSAA",
            "get_stereoscopicBackbuffer",
            "get_usePBufferEGL",
        ],
        0,
        false,
        |_, vm, a| Err(no_native("descriptor", unity_self(vm, &a[0])?)),
    );
}
