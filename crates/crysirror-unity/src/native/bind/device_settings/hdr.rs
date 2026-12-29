// SPDX-License-Identifier: MPL-2.0
//! The host currently presents SDR. Unity distinguishes capability checks,
//! which are allowed on an SDR display, from accessing the HDR description,
//! which throws even for a read. See Linux 6000.7.0f1 RVA 0x2971ef0.
use super::*;
use crate::native::{Engine, R, math::bool_arg};
use crysirror_dotnet::clr::Error;

const TYPE: &str = "UnityEngine.HDROutputSettings";

fn unavailable(e: &Engine, display: i32) -> R<Error> {
    let reason = if display == -1 {
        // The separate XR display requires a running display subsystem.
        "Cannot obtain the HDROutputSettings as HDR displays are not supported on this platform."
    } else {
        let (fields, _) = auto::static_fields(e, "UnityEngine.PlayerSettings")?;
        if fields.bool("allowHDRDisplaySupport").unwrap_or(false)
            && fields.bool("useHDRDisplay").unwrap_or(false)
        {
            "Cannot obtain information from an HDR display, check that one is available via HDROutputSettings::available before trying to retrieve data from it."
        } else {
            "Cannot obtain information from an HDR display. HDR is not enabled in the player settings for this project."
        }
    };
    Ok(Error::Managed {
        type_name: "System.InvalidOperationException".into(),
        message: reason.into(),
        stack_trace: Vec::new(),
    })
}

pub(in crate::native::bind) fn install_sdr(vm: &mut Runtime, e: &Shared) {
    // The ordinary display still has an active/available/automatic status
    // on SDR. The XR-specific index doesn't resolve a record at all.
    on(
        vm,
        e,
        TYPE,
        &["GetActive", "GetAvailable", "GetAutomaticHDRTonemapping"],
        1,
        true,
        |e, _, a| {
            let display = a[0].as_i32()?;
            if display == -1 {
                return Err(unavailable(e, display)?);
            }
            Ok(boolean(false))
        },
    );
    on(
        vm,
        e,
        TYPE,
        &[
            "GetDisplayColorGamut",
            "GetGraphicsFormat",
            "GetPaperWhiteNits",
            "GetMaxFullFrameToneMapLuminance",
            "GetMaxToneMapLuminance",
            "GetMinToneMapLuminance",
            "GetHDRModeChangeRequested",
        ],
        1,
        true,
        |e, _, a| Err(unavailable(e, a[0].as_i32()?)?),
    );
    on(
        vm,
        e,
        TYPE,
        &["SetPaperWhiteNits", "RequestHDRModeChangeInternal"],
        2,
        true,
        |e, _, a| Err(unavailable(e, a[0].as_i32()?)?),
    );
    // The native setter rejects enabling automatic tonemapping on an
    // unsupported device *before* attempting to resolve the display.
    on(
        vm,
        e,
        TYPE,
        &["SetAutomaticHDRTonemapping"],
        2,
        true,
        |e, _, a| {
            if bool_arg(&a[1])? {
                e.warn(
                    "Cannot enable automatic HDR tonemapping if the platform doesn't support it.",
                );
                Ok(None)
            } else {
                Err(unavailable(e, a[0].as_i32()?)?)
            }
        },
    );
}
