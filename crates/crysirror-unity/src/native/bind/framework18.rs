// SPDX-License-Identifier: MPL-2.0
//! Unity 2018 legacy rendering descriptors and serialized player service settings.
use super::{auto, material, on, props};
use crate::managed::{Fields, Value as Field};
use crate::native::{
    R, Shared, host,
    math::{bool_arg, deref, put},
    text,
};
use crysirror_dotnet::clr::{Runtime, Value};

const PASS: &str = "UnityEngine.Experimental.Rendering.RenderPassAttachment";
const TARGET: &str = "UnityEngine.Rendering.RenderTargetIdentifier";
const BUFFER: &str = "UnityEngine.RenderBuffer";
pub(super) const CONNECT: &str = "UnityEngine.Connect.UnityConnectSettings";
const ADS: &str = "UnityEngine.Advertisements.UnityAdsSettings";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    settings(vm, e);
    if e.since(2019, 1) {
        connect_2019::install(vm, e);
    }
    attachments(vm, e);
    buffers(vm, e);
    for (owner, member, base) in [
        (
            "UnityEngine.Experimental.Rendering.VisibleLight",
            "GetLightObject",
            "UnityEngine.Light",
        ),
        (
            "UnityEngine.Experimental.Rendering.VisibleReflectionProbe",
            "GetTextureObject",
            "UnityEngine.Texture",
        ),
        (
            "UnityEngine.Experimental.Rendering.VisibleReflectionProbe",
            "GetReflectionProbeObject",
            "UnityEngine.ReflectionProbe",
        ),
    ] {
        on(vm, e, owner, &[member], 1, true, move |e, vm, a| {
            let world = e.world()?;
            let Some(obj) = world.objects.get(&a[0].as_i32()?) else {
                return Ok(Some(Value::Null));
            };
            Ok(Some(if e.derives(vm, &obj.ty, base)? {
                Value::Object(obj.wrapper.object())
            } else {
                Value::Null
            }))
        });
    }
    on(
        vm,
        e,
        "UnityEngine.Experimental.Rendering.ShaderPassName",
        &["Init"],
        1,
        true,
        |e, vm, a| Ok(Some(Value::I32(e.gfx()?.property_id(&text(vm, &a[0])?)))),
    );
}

// Store the entire value, including opaque buffer identity and subresource.
// Keep only primitive fields on the asset so clones never retain managed refs.
fn capture(vm: &Runtime, v: &Value) -> R<Fields> {
    let Value::Struct(s) = deref(vm, v)? else {
        return Err(host("expected render descriptor"));
    };
    let mut fields = Fields::default();
    for (f, v) in &s.fields {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        let raw = match v {
            Value::NativeInt(n) => *n as i64,
            _ => i64::from(v.as_i32()?),
        };
        fields.0.push((name, Field::Int(raw)));
    }
    Ok(fields)
}

fn attachments(vm: &mut Runtime, e: &Shared) {
    use props::P;
    on(
        vm,
        e,
        PASS,
        &["Internal_CreateAttachment"],
        1,
        true,
        |e, vm, a| {
            material::new_asset(e, vm, a[0].as_object()?, 1571458007, "", Fields::default())?;
            Ok(None)
        },
    );
    props::table(
        vm,
        e,
        PASS,
        &[
            ("loadAction", "loadAction", P::Int(2)),
            ("storeAction", "storeAction", P::Int(3)),
            ("format", "format", P::Int(0)),
            ("clearStencil", "clearStencil", P::Int(0)),
            ("clearDepth", "clearDepth", P::Float(1.)),
            ("clearColor", "clearColor", P::Color([0.; 4])),
        ],
    );
    for key in ["loadStoreTarget", "resolveTarget"] {
        on(
            vm,
            e,
            PASS,
            &[&format!("set_{key}_Injected")],
            1,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let fields = capture(vm, &a[1])?;
                props::update_fields(e, id, |f| props::set_field(f, key, Field::Struct(fields)))?;
                Ok(None)
            },
        );
        on(
            vm,
            e,
            PASS,
            &[&format!("get_{key}_Injected")],
            1,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let Some(Field::Struct(fields)) =
                    props::with_fields(e, id, |f, _| f.get(key).cloned())?
                else {
                    return Err(host("attachment target not initialized"));
                };
                let ty = e.managed_type(vm, TARGET)?;
                let Value::Struct(mut s) = vm.default_value(&ty)? else {
                    return Err(host(TARGET));
                };
                for f in vm.instance_fields(&ty)? {
                    let name = &vm.assembly(f.assembly)?.field(f.token)?.name;
                    let n = fields.int(name).unwrap_or_default();
                    s.fields.insert(
                        f,
                        if name == "m_BufferPointer" {
                            Value::NativeInt(n as isize)
                        } else {
                            Value::I32(n as i32)
                        },
                    );
                }
                put(vm, &a[1], Value::Struct(s))?;
                Ok(None)
            },
        );
    }
}

fn buffers(vm: &mut Runtime, e: &Shared) {
    // See rendertexture::buffer. Copies alias the same surface, but depth
    // and colour actions remain independent even on one RenderTexture.
    if e.unity_version == "2017.4.24f1" || e.unity_version.starts_with("5.") {
        // EC UnityPlayer RVA 0x645900 resolves a surface with the active
        // graphics device and writes its identity to an explicit out slot.
        // CrySirror keeps that identity opaque; no host graphics pointer
        // crosses into the managed guest.
        on(
            vm,
            e,
            "UnityEngine.RenderBufferHelper",
            &["INTERNAL_CALL_GetNativeRenderBufferPtr"],
            2,
            true,
            |e, vm, a| {
                let ptr = a[0].as_native_int()?;
                if ptr != 0 {
                    let id = i32::try_from(ptr >> 1)
                        .map_err(|_| host("invalid RenderBuffer surface"))?;
                    if id == 0 || !super::rendertexture::is_render_texture(e.world()?.obj(id)?.class) {
                        return Err(host("invalid RenderBuffer surface"));
                    }
                }
                put(vm, &a[1], Value::NativeInt(ptr))?;
                Ok(None)
            },
        );
    }
    on(
        vm,
        e,
        BUFFER,
        &["GetNativeRenderBufferPtr_Injected"],
        1,
        true,
        |_, vm, a| {
            Ok(Some(Value::NativeInt(
                capture(vm, &a[0])?.int("m_BufferPtr").unwrap_or_default() as isize,
            )))
        },
    );
    for action in ["Load", "Store"] {
        for set in [false, true] {
            let base = format!("{}{action}Action", if set { "Set" } else { "Get" });
            let name = format!("{base}_Injected");
            let action_call = move |e: &crate::native::Engine, vm: &mut Runtime, a: &[Value]| {
                    let f = capture(vm, &a[0])?;
                    let id = f.int("m_RenderTextureInstanceID").unwrap_or_default() as i32;
                    let ptr = f.int("m_BufferPtr").unwrap_or_default() as isize;
                    if ptr >> 1 != id as isize
                        || id == 0
                        || !super::rendertexture::is_render_texture(e.world()?.obj(id)?.class)
                    {
                        return Err(host("invalid RenderBuffer surface"));
                    }
                    let key = format!(
                        "{}{}Action",
                        if ptr & 1 == 0 { "color" } else { "depth" },
                        action
                    );
                    if set {
                        let n = a[1].as_i32()?;
                        // EC's original RVAs 0x645840 / 0x645880 write a
                        // byte, and the corresponding getters zero extend.
                        let n = if e.unity_version == "2017.4.24f1" { n as u8 as i32 } else { n };
                        props::update_fields(e, id, |f| {
                            props::set_field(f, &key, Field::Int(i64::from(n)))
                        })?;
                        Ok(None)
                    } else {
                        Ok(Some(Value::I32(props::get_num(e, id, &key, 0.)? as i32)))
                    }
            };
            on(vm, e, BUFFER, &[&name], 1 + usize::from(set), true, action_call.clone());
            if e.unity_version == "2017.4.24f1" {
                // EC routes the same byref RenderBuffer through the separate
                // RenderBufferHelper instead of RenderBuffer.*_Injected.
                on(vm, e, "UnityEngine.RenderBufferHelper", &[&base], 1 + usize::from(set), true, action_call);
            }
        }
    }
}

// These are local settings, not a connection to an ad provider. Load the
// serialized class 310 before the first write as well as before the first read.
mod services5;
fn settings(vm: &mut Runtime, e: &Shared) {
    if e.unity_version.starts_with("5.") {
        services5::install(vm, e);
    }
    if e.unity_version == "2017.4.24f1" {
        // The retail platform gate at 0x56DD00 always returns true and
        // SetPlatformEnabled (0x8B98A0) leaves it unchanged. The separate
        // enabled flag below controls whether the Ads service should run.
        on(vm, e, ADS, &["IsPlatformEnabled"], 1, true, |_, _, _| {
            Ok(Some(Value::I32(1)))
        });
    }
    for (owner, name, path) in [
        (CONNECT, "enabled", "m_Enabled"),
        (CONNECT, "testMode", "m_TestMode"),
        (CONNECT, "testInitMode", "m_TestInitMode"),
        (CONNECT, "testEventUrl", "m_TestEventUrl"),
        (CONNECT, "testConfigUrl", "m_TestConfigUrl"),
        (ADS, "enabled", "UnityAdsSettings.m_Enabled"),
        (
            ADS,
            "initializeOnStartup",
            "UnityAdsSettings.m_InitializeOnStartup",
        ),
        (ADS, "testMode", "UnityAdsSettings.m_TestMode"),
    ] {
        let string = name.ends_with("Url");
        on(
            vm,
            e,
            owner,
            &[&format!("get_{name}")],
            0,
            true,
            move |e, vm, _| {
                let fields = auto::static_fields(e, CONNECT)?.0;
                let v = props::field(&fields, path);
                if string {
                    return e.string(
                        vm,
                        match v {
                            Some(Field::String(s)) => s,
                            _ => "",
                        },
                    );
                }
                Ok(Some(Value::I32(props::num(v).unwrap_or_default() as i32)))
            },
        );
        on(
            vm,
            e,
            owner,
            &[&format!("set_{name}")],
            1,
            true,
            move |e, vm, a| {
                let _ = auto::static_fields(e, CONNECT)?;
                let v = if string {
                    Field::String(text(vm, &a[0])?)
                } else if name == "testInitMode" {
                    Field::Int(i64::from(a[0].as_i32()?))
                } else {
                    Field::Bool(bool_arg(&a[0])?)
                };
                auto::store(e, CONNECT, None, path, v)?;
                Ok(None)
            },
        );
    }
    // The player layout contains one built ID for Application.platform
    // (WindowsPlayer). Explicit overrides for other platforms are independent.
    fn game_id(platform: i32) -> String {
        if platform == 2 {
            "UnityAdsSettings.m_GameId".into()
        } else {
            format!("UnityAdsSettings.platform{platform}")
        }
    }
    on(vm, e, ADS, &["GetGameId"], 1, true, |e, vm, a| {
        let fields = auto::static_fields(e, CONNECT)?.0;
        let id = props::field(&fields, &game_id(a[0].as_i32()?));
        e.string(
            vm,
            match id {
                Some(Field::String(s)) => s,
                _ => "",
            },
        )
    });
    on(vm, e, ADS, &["SetGameId"], 2, true, |e, vm, a| {
        let _ = auto::static_fields(e, CONNECT)?;
        auto::store(
            e,
            CONNECT,
            None,
            &game_id(a[0].as_i32()?),
            Field::String(text(vm, &a[1])?),
        )?;
        Ok(None)
    });
}

#[path = "framework18/connect_2019.rs"]
mod connect_2019;

#[cfg(test)]
mod tests;
