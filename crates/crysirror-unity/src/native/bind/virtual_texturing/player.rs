// SPDX-License-Identifier: MPL-2.0
//! Standalone Linux player. The public Resolver and stack constructors are
//! guarded by the original CIL. Native resolver methods do not have that
//! guard. Keep their resources scoped to the caller's managed domain.
use super::{BINDING, Error, Runtime, Shared, register};
use crate::native::{
    R,
    bind::{entity_ids, extras, material},
    host,
};
use crysirror_dotnet::clr::Value;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const RESOLVER: &str = "UnityEngine.Rendering.VirtualTexturing.Resolver";
const LAYER: &str =
    "UnityEngine.Rendering.VirtualTexturing.Procedural+GPUTextureStackRequestLayerParameters";

// 2020.3 144bf20, 2021.3 14b39e0, 2022.3 1559640, 2023.2 14de650,
// 6000.7 2149e30: four readback slots each sized as GraphicsFormat 8
// (R8G8B8A8_UNorm), one mip. Flush clears all four states. No pretending
// a readback completed in the absence of the backend's VT provider.
const SLOTS: usize = 4;
#[derive(Default)]
struct Resolver {
    buffers: Option<usize>,
}
impl Resolver {
    fn flush(&mut self, vm: &mut Runtime) -> R<()> {
        if let Some(p) = self.buffers {
            vm.release_domain_storage(p)?;
            self.buffers = None;
        }
        Ok(())
    }
    fn size(&mut self, vm: &mut Runtime, w: i32, h: i32) -> R<()> {
        if w <= 0 || h <= 0 {
            // 2020.3 UpdateSize does not validate. ComputeMipmapSize
            // (d4e1f0) returns zero in this case. 2021.3+ guards in CIL.
            return self.flush(vm);
        }
        let bytes = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4 * SLOTS))
            .ok_or_else(|| host("VT feedback size overflow"))?;
        self.flush(vm)?;
        self.buffers = Some(vm.allocate_domain_storage(bytes, 16)?);
        Ok(())
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, module: usize) {
    let modern = e.since(2023, 2);
    // Keep ownership separate from writable guest data. A stale or forged
    // pointer must never release another component's domain allocation.
    let table = Arc::new(Mutex::new(HashMap::<usize, Resolver>::new()));
    for (name, arity, is_static) in [
        ("InitNative", 0, true),
        ("ReleaseNative", 1, true),
        if modern {
            ("Flush_Internal_Injected", 1, true)
        } else {
            ("Flush_Internal", 0, false)
        },
        if modern {
            ("Init_Internal_Injected", 3, true)
        } else {
            ("Init_Internal", 2, false)
        },
    ] {
        let live = table.clone();
        register(
            vm,
            e,
            RESOLVER,
            name,
            arity,
            is_static,
            Arc::new(move |_, vm, a| {
                let mut live = live.try_lock().map_err(|_| host("reentrant VT resolver"))?;
                if name == "InitNative" {
                    let handle = vm.allocate_domain_storage(8, 8)?;
                    live.insert(handle, Resolver::default());
                    return Ok(Some(Value::NativeInt(handle as isize)));
                }
                let p = if is_static {
                    a[0].as_native_int()?
                } else {
                    vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?
                } as usize;
                let current = live
                    .get_mut(&p)
                    .ok_or_else(|| host("unknown or released VT resolver"))?;
                if name == "ReleaseNative" {
                    current.flush(vm)?;
                    vm.release_domain_storage(p)?;
                    live.remove(&p);
                } else if name.starts_with("Init_Internal") {
                    current.size(vm, a[1].as_i32()?, a[2].as_i32()?)?;
                } else {
                    current.flush(vm)?;
                }
                Ok(None)
            }),
        );
    }
    // GPUTextureStackRequestLayerParameters looks up dest's instance id
    // and casts to RenderTexture, independently of destX/Y, mip or RT type.
    // Linux 2022.3 1559380/15593a0 -> 120f7c0; 2023.2 14de1d0/14de2d0
    // checks TypeContainer<RenderTexture>+0x30. Missing and stale ids return 0.
    for (axis, name) in if modern {
        [(0, "GetWidth"), (1, "GetHeight")]
    } else {
        [(0, "GetWidth_Injected"), (1, "GetHeight_Injected")]
    } {
        register(
            vm,
            e,
            LAYER,
            name,
            usize::from(!modern),
            !modern,
            Arc::new(move |e, vm, a| {
                let dest = extras::get_field(vm, &a[0], "dest")?;
                let id = entity_ids::field(vm, &dest, &["m_InstanceID", "m_EntityId"])?;
                let object = {
                    let w = e.world()?;
                    w.generation_from_instance_id(id)
                        .filter(|&k| w.obj(k).is_ok_and(|o| matches!(o.class, 84 | 86)))
                };
                let Some(k) = object else {
                    return Ok(Some(Value::I32(0)));
                };
                let (width, height) = material::texture_size(e, k)?;
                Ok(Some(Value::I32(if axis == 0 { width } else { height })))
            }),
        );
    }
    for (name, arity) in [
        ("PopRequests", if e.since(2021, 3) { 3 } else { 2 }),
        ("GetRequestParameters", 3),
        ("UpdateRequestState", 3),
        (
            if modern {
                "UpdateRequestStateWithCommandBuffer_Injected"
            } else {
                "UpdateRequestStateWithCommandBuffer"
            },
            4,
        ),
    ] {
        #[cfg(test)]
        super::super::inventory::accessor(
            vm,
            module,
            BINDING,
            name,
            arity,
            true,
            "vt-request-validation",
        );
        register(
            vm,
            e,
            BINDING,
            name,
            arity,
            true,
            Arc::new(move |_, vm, a| {
                // 1455d0b/14bd44a/156401d/14e936d, 6000.7 214dab4:
                // a zero stack fails before touching the output buffer.
                if name == "PopRequests" {
                    if a[0].as_i64()? == 0 {
                        return Err(exception(
                            "System.InvalidOperationException",
                            "The provided handle is invalid",
                        ));
                    }
                    return Err(host(
                        "VT PopRequests requires a live procedural texture stack provider",
                    ));
                }
                validate(vm, a, name == "GetRequestParameters")?;
                Ok(None)
            }),
        );
    }
    let _ = module;
}

fn exception(ty: &str, message: impl Into<String>) -> Error {
    Error::Managed {
        type_name: ty.to_owned(),
        message: message.into(),
        stack_trace: vec![],
    }
}

// Distinct from the feature guard. 2023.2 14f0b60/14f0c60 and 6000.7
// 214dd30/2146670 check the pointers before count, then the pointer in
// each 16-byte handle. No request from a live provider exists here, so
// stop on a non-null native stack rather than following it or writing output.
fn validate(vm: &mut Runtime, a: &[Value], get: bool) -> R<()> {
    let null = "System.NullReferenceException";
    let handles = a[0].as_native_int()? as usize;
    if handles == 0 {
        return Err(exception(null, "invalid handle array"));
    }
    if a[1].as_native_int()? == 0 {
        return Err(exception(
            null,
            if get {
                "invalid parameter array"
            } else {
                "invalid status array"
            },
        ));
    }
    match a[2].as_i32()? {
        0 => Err(exception("System.ArgumentException", "Length is zero")),
        n if n < 0 => Ok(()), // signed jle exits without visiting any slots
        _ => {
            let first = vm.read_native(handles, 16)?;
            if first[8..16] == [0; 8] {
                Err(exception(null, "Invalid handle passes at array slot 0"))
            } else {
                Err(host(
                    "VT request requires a live procedural texture stack provider",
                ))
            }
        }
    }
}

#[cfg(test)]
pub(super) fn check(e: &Shared, vm: &mut Runtime, module: usize) -> anyhow::Result<()> {
    use crate::{
        managed::{Fields, Value as F},
        native::bind::commandbuffer,
    };
    use Value::{I32 as I, NativeInt as N};
    use crysirror_dotnet::clr::value::ManagedByRef;
    let ty = vm.find_type(module, RESOLVER)?;
    let obj = vm.new_object(&ty)?;
    let receiver = Value::Object(obj);
    let invoke = |vm: &mut Runtime, name: &str, args: &[Value]| -> R<Option<Value>> {
        let method = vm.find_method(module, RESOLVER, name, args.len())?;
        let mut all = vec![receiver.clone()];
        all.extend_from_slice(args);
        vm.invoke(method, &all)
    };
    // Public construction must fail before allocating a native resolver.
    let err = invoke(vm, ".ctor", &[]).unwrap_err().to_string();
    assert!(
        err.contains("InvalidOperationException") && err.contains(super::DISABLED),
        "{err}"
    );
    assert_eq!(vm.get_field(obj, "m_Ptr")?, N(0));

    // Independently exercise the internal entry points using the same IL
    // UpdateSize/Process/Dispose methods. This does not enable VT.
    let handle = vm
        .invoke_static(module, RESOLVER, "InitNative", &[])?
        .unwrap();
    vm.set_field(obj, "m_Ptr", handle.clone())?;
    let baseline = vm.resource_usage()?.native_buffer_bytes;
    for (w, h) in [(5, 7), (5, 7), (3, 2)] {
        invoke(vm, "UpdateSize", &[I(w), I(h)])?;
        assert_eq!(
            vm.resource_usage()?.native_buffer_bytes,
            baseline + 16 * (w * h) as usize
        );
        assert_eq!(invoke(vm, "get_CurrentWidth", &[])?, Some(I(w)));
        assert_eq!(invoke(vm, "get_CurrentHeight", &[])?, Some(I(h)));
    }
    if e.since(2021, 3) {
        let error = invoke(vm, "UpdateSize", &[I(0), I(2)])
            .unwrap_err()
            .to_string();
        assert!(error.contains("ArgumentException"), "{error}");
    } else {
        invoke(vm, "UpdateSize", &[I(0), I(2)])?;
        assert_eq!(invoke(vm, "get_CurrentWidth", &[])?, Some(I(0)));
        assert_eq!(vm.resource_usage()?.native_buffer_bytes, baseline);
        invoke(vm, "UpdateSize", &[I(3), I(2)])?;
    }
    assert_eq!(invoke(vm, "get_CurrentWidth", &[])?, Some(I(3)));
    let cb = e.managed_type(vm, "UnityEngine.Rendering.CommandBuffer")?;
    let cmd = Value::Object(vm.new_object(&cb)?);
    let ctor = vm.find_method(
        cb.assembly,
        "UnityEngine.Rendering.CommandBuffer",
        ".ctor",
        0,
    )?;
    vm.invoke(ctor, std::slice::from_ref(&cmd))?;
    let rti = e.managed_type(vm, "UnityEngine.Rendering.RenderTargetIdentifier")?;
    let target = vm.default_value(&rti)?;
    assert!(invoke(vm, "Process", &[Value::Null, target.clone()]).is_err());
    invoke(vm, "Process", &[cmd.clone(), target.clone()])?;
    invoke(
        vm,
        "Process",
        &[
            cmd.clone(),
            target.clone(),
            I(1),
            I(2),
            I(0),
            I(1),
            I(3),
            I(4),
        ],
    )?;
    let commands = commandbuffer::snapshot(e, vm, &cmd)?;
    // ProcessVTFeedback first calls ValidateAgainstExecutionFlags(0, 2)
    // in the original CoreModule. The recorder keeps those calls too.
    let feedback: Vec<_> = commands
        .iter()
        .filter(|c| !c.name.starts_with("ValidateAgainstExecutionFlags"))
        .collect();
    assert_eq!(
        feedback.len(),
        2,
        "{:?}",
        commands.iter().map(|c| &c.name).collect::<Vec<_>>()
    );
    for (c, expected) in feedback
        .iter()
        .zip([[0, 0, 3, 0, 2, 0], [4, 1, 2, 0, 1, 3]])
    {
        assert!(
            c.name.starts_with("Internal_ProcessVTFeedback"),
            "{}",
            c.name
        );
        assert_eq!(c.args[1], handle);
        assert_eq!(c.args[2..], expected.map(I));
    }
    invoke(vm, "Flush_Internal", &[])?;
    assert_eq!(vm.resource_usage()?.native_buffer_bytes, baseline);
    invoke(vm, "Dispose", &[])?;
    invoke(vm, "Dispose", &[])?;
    assert_eq!(vm.get_field(obj, "m_Ptr")?, N(0));
    assert!(
        vm.invoke_static(module, RESOLVER, "ReleaseNative", &[handle])
            .is_err()
    );

    let layer = vm.find_type(module, LAYER)?;
    let initial = vm.default_value(&layer)?;
    let array = vm.new_array(layer, vec![initial])?;
    let row = Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 });
    for (class, name, expected) in [(28, "Texture2D", [0, 0]), (84, "RenderTexture", [13, 21])] {
        let ty = e.managed_type(vm, &format!("UnityEngine.{name}"))?;
        let wrapper = vm.new_object(&ty)?;
        let id = material::new_asset(
            e,
            vm,
            wrapper,
            class,
            name,
            Fields(vec![
                ("m_Width".into(), F::Int(13)),
                ("m_Height".into(), F::Int(21)),
            ]),
        )?;
        let Value::Struct(mut dest) = target.clone() else {
            panic!()
        };
        for (k, v) in &mut dest.fields {
            if matches!(
                vm.assembly(k.assembly)?.field(k.token)?.name.as_str(),
                "m_InstanceID" | "m_EntityId"
            ) {
                *v = I(e.world()?.instance_id(id)?);
            }
        }
        entity_ids::fit(vm, &mut dest)?;
        extras::put_fields(
            vm,
            &row,
            &[
                ("dest", Value::Struct(dest)),
                ("destX", I(2)),
                ("destY", I(8)),
            ],
        )?;
        for (name, n) in ["GetWidth", "GetHeight"].into_iter().zip(expected) {
            let method = vm.find_method(module, LAYER, name, 0)?;
            assert_eq!(vm.invoke(method, std::slice::from_ref(&row))?, Some(I(n)));
        }
    }
    let data = vm.allocate_domain_storage(64, 16)?;
    vm.write_native(data + 16, &[0xab; 48])?;
    let mut pop = vec![Value::I64(0), N(data as isize + 16)];
    if e.since(2021, 3) {
        pop.push(I(0));
    }
    let error = vm
        .invoke_static(module, BINDING, "PopRequests", &pop)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("InvalidOperationException")
            && error.contains("The provided handle is invalid"),
        "{error}"
    );
    let h = N(data as isize);
    let p = N(data as isize + 16);
    for name in [
        "GetRequestParameters",
        "UpdateRequestState",
        if e.since(2023, 2) {
            "UpdateRequestStateWithCommandBuffer_Injected"
        } else {
            "UpdateRequestStateWithCommandBuffer"
        },
    ] {
        for (a, b, len, detail) in [
            (N(0), N(0), 0, "invalid handle array"),
            (
                h.clone(),
                N(0),
                0,
                if name == "GetRequestParameters" {
                    "invalid parameter array"
                } else {
                    "invalid status array"
                },
            ),
            (h.clone(), p.clone(), 0, "Length is zero"),
            (
                h.clone(),
                p.clone(),
                1,
                "Invalid handle passes at array slot 0",
            ),
        ] {
            let mut args = vec![a, b, I(len)];
            if name.contains("CommandBuffer") {
                args.push(if e.since(2023, 2) { N(0) } else { Value::Null });
            }
            let error = vm
                .invoke_static(module, BINDING, name, &args)
                .unwrap_err()
                .to_string();
            assert!(error.contains(detail), "{name}: {error}");
        }
    }
    assert_eq!(vm.read_native(data + 16, 48)?, [0xab; 48]);
    vm.release_domain_storage(data)?;
    Ok(())
}
