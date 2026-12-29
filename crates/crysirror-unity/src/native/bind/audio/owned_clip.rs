// SPDX-License-Identifier: MPL-2.0
//! Original AudioSource CIL clip references backed by the live audio asset.
use super::{CLASS_AUDIO_CLIP, CLASS_AUDIO_SOURCE, Shared, props, random_container};
use crate::native::{
    bind::props::mono6::{
        asset_receiver, component_receiver, install_owned_handle_marshaller, matches_call,
        verified_linux_core,
    },
    host, world,
};
use crysirror_dotnet::clr::{Runtime, Value, metadata::TypeSig, runtime::MethodKey};

const SOURCE: &str = "UnityEngine.AudioSource";
const CLIP: &str = "UnityEngine.AudioClip";

#[rustfmt::skip]
const AUDIO_PROFILES: &[(&str, [u8;16])] = &[
    ("2023.1.22f1", [0x0d, 0x52, 0xa3, 0x80, 0x28, 0x96, 0xc3, 0x48, 0xb7, 0xe6, 0xe9, 0xfd, 0x23, 0x63, 0x55, 0x69]),
    ("2023.2.22f1", [0x9d, 0xf2, 0x66, 0x46, 0x5b, 0x93, 0xe0, 0x41, 0x93, 0xa9, 0x7b, 0x78, 0xa8, 0x28, 0xc4, 0xfc]),
    ("6000.0.85f2", [0xf9, 0x61, 0x6e, 0x99, 0x25, 0xd1, 0xe7, 0x48, 0x8b, 0x4d, 0xb4, 0xcd, 0xa9, 0xf9, 0xcd, 0xa2]),
    ("6000.1.17f1", [0xb5, 0x3a, 0x68, 0xae, 0x8d, 0x6e, 0x32, 0x46, 0x95, 0x17, 0x3c, 0xdb, 0xdd, 0xa3, 0xf7, 0x7d]),
    ("6000.2.15f1", [0xce, 0x67, 0xf8, 0x01, 0xc7, 0x15, 0xb8, 0x4c, 0x9f, 0x91, 0x0c, 0x9f, 0xd2, 0x5e, 0x5e, 0x12]),
    ("6000.3.30f1", [0xd0, 0xa7, 0x94, 0x86, 0xe6, 0x8d, 0xee, 0x42, 0xab, 0xe4, 0x42, 0x29, 0x44, 0xa8, 0xf7, 0x09]),
    ("6000.4.12f1", [0x52, 0x8f, 0xa5, 0xb1, 0xd5, 0x79, 0x2d, 0x4e, 0x97, 0xf5, 0x32, 0x1b, 0x8c, 0x7d, 0x25, 0xcb]),
    ("6000.5.11f1", [0x0f, 0x7f, 0x60, 0x8f, 0x8b, 0x9c, 0x17, 0x4c, 0x80, 0x18, 0x41, 0xeb, 0x8c, 0x7e, 0x00, 0x76]),
    ("6000.6.12f1", [0x12, 0x74, 0x17, 0xcc, 0xdb, 0x47, 0x53, 0x4b, 0xa4, 0x34, 0xef, 0x6b, 0xab, 0x6a, 0x92, 0xdf]),
    ("6000.7.0f1", [0xb8, 0x31, 0xb7, 0x35, 0x11, 0xa1, 0xf1, 0x4a, 0x97, 0x72, 0xfc, 0xb6, 0x98, 0xca, 0x4c, 0x94]),
];

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !vm.assemblies().any(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && verified_linux_core(e, a.module_version_id)
    }) {
        return;
    }
    let version = e.unity_version.as_str();
    let Some((asm, _)) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.AudioModule"
            && AUDIO_PROFILES.contains(&(version, a.module_version_id))
    }) else {
        return;
    };
    let (Ok(source), Ok(clip)) = (vm.find_type(asm, SOURCE), vm.find_type(asm, CLIP)) else {
        return;
    };
    let direct = version == "2023.1.22f1";
    if !direct && !install_owned_handle_marshaller(vm, e) {
        return;
    }
    super::control_context::install(vm, e);
    super::modern_clip::install(vm, e, asm, &clip, direct);
    super::modern_transport::install(vm, e, asm, &source);
    let slots: &[&str] = match version {
        "2023.1.22f1" => &["clip"],
        "2023.2.22f1" => &["clip", "resource"],
        "6000.0.85f2" | "6000.1.17f1" | "6000.2.15f1" => &["resource"],
        _ => &["generatorObject"],
    };
    for slot in slots {
        let resource = *slot != "clip";
        for setter in [false, true] {
            let name = format!("{}_{slot}_Injected", if setter { "set" } else { "get" });
            let (params, names, ret): (&[TypeSig], &[&str], TypeSig) = if setter {
                (
                    &[TypeSig::I, TypeSig::I],
                    &["System.IntPtr", "System.IntPtr"],
                    TypeSig::Void,
                )
            } else {
                (
                    &[TypeSig::I],
                    &["System.IntPtr"],
                    if direct {
                        TypeSig::Class(clip.token)
                    } else {
                        TypeSig::I
                    },
                )
            };
            if !vm
                .find_method(asm, SOURCE, &name, params.len())
                .and_then(|method| vm.assembly(asm)?.method(method.token))
                .is_ok_and(|method| {
                    method.owner == source.token && matches_call(method, params, &ret)
                })
                || vm.has_any_binding(SOURCE, &name, params.len(), true)
            {
                continue;
            }
            let (e, source, clip) = (e.clone(), source.clone(), clip.clone());
            vm.bind(
                MethodKey::new(SOURCE, &name, names, true),
                move |vm, args| {
                    let [raw, values @ ..] = args else {
                        return Err(host("AudioSource receiver is missing"));
                    };
                    let receiver = component_receiver(&e, vm, &source, CLASS_AUDIO_SOURCE, raw)?;
                    let id = e.world()?.id(&receiver)?;
                    match (setter, values) {
                        (true, [ptr]) => {
                            if resource && let Value::NativeInt(raw) = ptr && *raw != 0 {
                                let cid = i32::try_from(*raw).map_err(|_| world::destroyed())?;
                                let class = e.world()?.obj(cid)?.class;
                                if class == random_container::CLASS_ARC {
                                    let ty = vm.find_type(asm, random_container::ARC)?;
                                    asset_receiver(&e, vm, &ty, class, ptr)?;
                                    random_container::assign(&e, vm, id, cid)?;
                                    return Ok(None);
                                }
                            }
                            let value = if *ptr == Value::NativeInt(0) {
                                Value::Null
                            } else {
                                asset_receiver(&e, vm, &clip, CLASS_AUDIO_CLIP, ptr)?
                            };
                            props::set_object(&e, id, "m_audioClip", &value)?;
                            random_container::clear(&e, id)?;
                            Ok(None)
                        }
                        (false, []) => {
                            if resource && let Some(cid) = random_container::assigned(&e, id)? {
                                let ty = vm.find_type(asm, random_container::ARC)?;
                                asset_receiver(&e, vm, &ty, random_container::CLASS_ARC, &Value::NativeInt(cid as isize))?;
                                return Ok(Some(Value::NativeInt(e.world()?.marshal_handle(vm, cid)?)));
                            }
                            let object = props::get_object(&e, vm, id, "m_audioClip")?;
                            if object.is_null() {
                                return Ok(Some(if direct { object } else { Value::NativeInt(0) }));
                            }
                            let clip_id =
                                e.world()?.try_id(&object).ok_or_else(world::destroyed)?;
                            if asset_receiver(
                                &e,
                                vm,
                                &clip,
                                CLASS_AUDIO_CLIP,
                                &Value::NativeInt(clip_id as isize),
                            )? != object
                            {
                                return Err(world::destroyed());
                            }
                            Ok(Some(if direct {
                                object
                            } else {
                                Value::NativeInt(e.world()?.marshal_handle(vm, clip_id)?)
                            }))
                        }
                        _ => Err(host("unexpected AudioSource clip ABI")),
                    }
                },
            );
        }
    }
}

#[cfg(test)]
#[path = "owned_clip_tests.rs"]
mod tests;
