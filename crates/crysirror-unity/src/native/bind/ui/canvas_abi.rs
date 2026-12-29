// SPDX-License-Identifier: MPL-2.0
//! Pair the inspected Linux player modules. Tokens shift between releases,
//! so each caller checks the actual MethodDef, return and by-ref types.
use crate::native::bind::props::mono6::VERIFIED_LINUX_CORE_MVIDS;
use crysirror_dotnet::clr::Runtime;

pub(crate) fn modules(vm: &Runtime, version: &str) -> Option<(usize, usize)> {
    let ui_mvid = match version {
        "2023.2.22f1" => 0x02e147e720ea7ca54611f4e9fa52009c,
        "6000.0.85f2" => 0x86617efe660045864a59ea7506b36279,
        "6000.1.17f1" => 0xc442a65d34642fb6492e0436933431ab,
        "6000.2.15f1" => 0xdfc1e7c86c8cdfbb4ad041c6635e4f6d,
        "6000.3.30f1" => 0xf966fa71eddad5954a64edea4f17f36a,
        "6000.4.12f1" => 0x70d5840e1d04659a4f5df34a15b16fb4,
        "6000.5.11f1" => 0x32791a702fb104a74f07576b3493677e,
        "6000.6.12f1" => 0xac3ad649d3667f9d49b51d60e3579882,
        "6000.7.0f1" => 0xe1f82c2360b8ccad4b595319daa42801,
        _ => return None,
    };
    let (ui, _) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.UIModule" && u128::from_le_bytes(a.module_version_id) == ui_mvid
    })?;
    let (core, _) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.CoreModule"
            && VERIFIED_LINUX_CORE_MVIDS.contains(&(version, a.module_version_id))
    })?;
    Some((ui, core))
}

pub(crate) fn for_core(vm: &Runtime, asm: usize) -> Option<usize> {
    let guid = vm.assembly(asm).ok()?.module_version_id;
    let (version, _) = VERIFIED_LINUX_CORE_MVIDS
        .iter()
        .find(|(_, id)| *id == guid)?;
    let (ui, core) = modules(vm, version)?;
    (core == asm).then_some(ui)
}
