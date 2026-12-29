// SPDX-License-Identifier: MPL-2.0
//! Unity 2018.1.9f2 CoreModule MethodDefs 988–993. RenderBuffer passes
//! itself by reference for actions, but only its surface handle for the
//! native query. RenderTargetSetup.LoadActions/StoreActions consume and
//! reset the actions in managed code (MethodDefs 4049–4050).
use super::*;
use crate::native::math::deref;
use std::sync::{
    Arc,
    atomic::{AtomicI32, Ordering},
};

const HELPER: &str = "UnityEngine.RenderBufferHelper";
const BUFFER: &str = "UnityEngine.RenderBuffer";

pub(super) fn enabled(e: &Engine) -> bool {
    e.unity_version.starts_with("2018.1.")
}

// Like Graphics.GetActive{Color,Depth}Buffer, rendertexture::buffer
// encodes the *world* id and plane. Do not convert this to a host pointer
// or to a Texture.GetNativeTexturePtr handle (a different namespace).
fn owner(e: &Engine, surface: isize) -> R<i32> {
    let id = i32::try_from(surface >> 1).map_err(|_| host("invalid RenderBuffer surface"))?;
    if id == 0 {
        // Display/backbuffer planes have no RenderTexture wrapper.
        return Ok(0);
    }
    if !is_render_texture(e.world()?.obj(id)?.class) {
        return Err(host("RenderBuffer owner is not a RenderTexture"));
    }
    let gfx = e.gfx()?;
    if !gfx.textures.contains_key(&id)
        || gfx
            .temporary_textures
            .get(&id)
            .is_some_and(|t| t.released.is_some())
    {
        return Err(host("released RenderBuffer surface"));
    }
    Ok(id)
}

// The injected action implementation stores transient per-plane state on
// the texture wrapper. A new allocation/lease must not inherit the old one.
pub(super) fn reset_actions(e: &Engine, id: i32) -> R<()> {
    if enabled(e) {
        props::update_fields(e, id, |fields| {
            fields.0.retain(|(name, _)| {
                !matches!(
                    name.as_str(),
                    "colorLoadAction" | "colorStoreAction" | "depthLoadAction" | "depthStoreAction"
                )
            });
        })?;
    }
    Ok(())
}

fn surface_fields(vm: &Runtime, value: &Value) -> R<(i32, isize)> {
    let Value::Struct(buffer) = deref(vm, value)? else {
        return Err(host("expected RenderBuffer"));
    };
    let (mut id, mut surface) = (None, None);
    for (field, value) in &buffer.fields {
        match vm
            .assembly(field.assembly)?
            .field(field.token)?
            .name
            .as_str()
        {
            "m_RenderTextureInstanceID" => id = Some(value.as_i32()?),
            "m_BufferPtr" => surface = Some(value.as_native_int()?),
            _ => {}
        }
    }
    Ok((
        id.ok_or_else(|| host("missing RenderBuffer owner"))?,
        surface.ok_or_else(|| host("missing RenderBuffer surface"))?,
    ))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !enabled(e) {
        return;
    }
    on(
        vm,
        e,
        HELPER,
        &["INTERNAL_CALL_GetNativeRenderBufferPtr"],
        2,
        true,
        |e, vm, a| {
            let surface = a[0].as_native_int()?;
            owner(e, surface)?;
            put(vm, &a[1], Value::NativeInt(surface))?;
            Ok(None)
        },
    );
    for action in ["Load", "Store"] {
        // No global state: the two backbuffer planes belong to this player.
        let display: Arc<[AtomicI32; 2]> = Arc::default();
        for set in [false, true] {
            let name = format!("{}{action}Action", if set { "Set" } else { "Get" });
            let injected = format!("{name}_Injected");
            let arity = 1 + usize::from(set);
            let display = display.clone();
            on(vm, e, HELPER, &[&name], arity, true, move |e, vm, a| {
                let (id, surface) = surface_fields(vm, &a[0])?;
                if id != owner(e, surface)? {
                    return Err(host("mismatched RenderBuffer surface"));
                }
                if id == 0 {
                    let slot = &display[(surface & 1) as usize];
                    return if set {
                        slot.store(a[1].as_i32()?, Ordering::Relaxed);
                        Ok(None)
                    } else {
                        Ok(Some(Value::I32(slot.load(Ordering::Relaxed))))
                    };
                }
                // framework18 installs the common surface actions after
                // RenderTexture installation. Resolve only at invocation.
                let handler = vm
                    .named_callback(BUFFER, &injected, arity, true)
                    .ok_or_else(|| host("missing RenderBuffer surface action"))?;
                handler(vm, a)
            });
        }
    }
}

#[test]
#[ignore = "requires original Unity 2018.1.9f2 CoreModule in UNITY_MODULES_2018_1"]
fn installed_render_buffer_helper_2018_1() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{env, fs, path::PathBuf};

    let dir = PathBuf::from(env::var("UNITY_MODULES_2018_1")?);
    let mut vm = Runtime::with_game_config(Default::default());
    if let Some(path) = env::var_os("UNITY_MSCORLIB_2018_1") {
        vm.load_assembly(&fs::read(path)?)?;
    }
    let core = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine("2018.1.9f2", [640, 480]);
    bind::install(&mut vm, &e);
    let rt_type = e.managed_type(&vm, RT)?;
    let rt = vm.new_object(&rt_type)?;
    let other = vm.new_object(&rt_type)?;
    let (_rt, _other) = (vm.root(rt)?, vm.root(other)?);
    let ty = vm.find_type(core, BUFFER)?;
    let get = |vm: &mut Runtime, obj, name: &str| -> anyhow::Result<Value> {
        let h = vm.find_method(core, RT, name, 0)?;
        Ok(vm.invoke(h, &[Value::Object(obj)])?.expect("render buffer"))
    };
    let color = get(&mut vm, rt, "get_colorBuffer")?;
    let alias = get(&mut vm, rt, "get_colorBuffer")?;
    let depth = get(&mut vm, rt, "get_depthBuffer")?;
    let distinct = get(&mut vm, other, "get_colorBuffer")?;
    let action =
        |vm: &mut Runtime, buffer: &Value, name: &str, set: Option<i32>| -> anyhow::Result<Value> {
            let boxed = vm.box_value(buffer.clone(), &ty)?.as_object()?;
            let _root = vm.root(boxed)?;
            let mut args = vec![Value::ByRef(ManagedByRef::Boxed(boxed))];
            if let Some(value) = set {
                args.push(Value::I32(value));
            }
            let h = vm.find_method(core, BUFFER, name, usize::from(set.is_some()))?;
            Ok(vm.invoke(h, &args)?.unwrap_or(Value::Null))
        };
    let native = |vm: &mut Runtime, buffer: &Value| -> anyhow::Result<isize> {
        Ok(action(vm, buffer, "GetNativeRenderBufferPtr", None)?.as_native_int()?)
    };
    let active = |vm: &mut Runtime, name: &str| -> anyhow::Result<Value> {
        Ok(vm
            .invoke_static(core, "UnityEngine.Graphics", name, &[])?
            .expect("active plane"))
    };
    let screen = active(&mut vm, "get_activeColorBuffer")?;
    let z = active(&mut vm, "get_activeDepthBuffer")?;
    action(&mut vm, &screen, "set_loadAction", Some(1))?;
    let copy = active(&mut vm, "get_activeColorBuffer")?;
    assert_eq!(action(&mut vm, &copy, "get_loadAction", None)?.as_i32()?, 1);
    assert_eq!(action(&mut vm, &z, "get_loadAction", None)?.as_i32()?, 0);
    assert_eq!(
        action(&mut vm, &color, "get_loadAction", None)?.as_i32()?,
        0
    );

    let handle = native(&mut vm, &color)?;
    assert_ne!(handle, 0);
    assert_eq!(handle, native(&mut vm, &alias)?);
    assert_ne!(handle, native(&mut vm, &depth)?);
    assert_ne!(handle, native(&mut vm, &distinct)?);
    action(&mut vm, &color, "set_loadAction", Some(2))?;
    action(&mut vm, &depth, "set_storeAction", Some(3))?;
    assert_eq!(
        action(&mut vm, &alias, "get_loadAction", None)?.as_i32()?,
        2
    );
    assert_eq!(
        action(&mut vm, &distinct, "get_loadAction", None)?.as_i32()?,
        0
    );

    // Check an actual managed consumer including ldelema, not just icall pairs.
    let array = vm.new_array(ty.clone(), vec![alias.clone(), depth.clone()])?;
    let _array = vm.root(array)?;
    for (name, expected) in [
        ("LoadActions", [2, 0]),
        ("StoreActions", [0, 3]),
        ("LoadActions", [0, 0]),
        ("StoreActions", [0, 0]),
    ] {
        let actions = vm
            .invoke_static(
                core,
                "UnityEngine.RenderTargetSetup",
                name,
                &[Value::Object(array)],
            )?
            .expect("actions");
        let actual = vm.array_values(&actions)?;
        assert_eq!(actual.len(), 2);
        assert_eq!([actual[0].as_i32()?, actual[1].as_i32()?], expected);
    }
    let Value::Struct(mut forged) = distinct.clone() else {
        panic!("RenderBuffer")
    };
    for (field, value) in &mut forged.fields {
        if vm.assembly(field.assembly)?.field(field.token)?.name == "m_BufferPtr" {
            *value = Value::NativeInt(handle);
        }
    }
    assert!(action(&mut vm, &Value::Struct(forged), "set_loadAction", Some(1)).is_err());
    assert_eq!(
        action(&mut vm, &color, "get_loadAction", None)?.as_i32()?,
        0
    );
    action(&mut vm, &color, "set_storeAction", Some(1))?;
    let release = vm.find_method(core, RT, "Release", 0)?;
    vm.invoke(release, &[Value::Object(rt)])?;
    assert!(native(&mut vm, &color).is_err());
    assert!(action(&mut vm, &alias, "get_storeAction", None).is_err());
    let recreated = get(&mut vm, rt, "get_colorBuffer")?;
    assert_eq!(
        action(&mut vm, &recreated, "get_storeAction", None)?.as_i32()?,
        0
    );
    Ok(())
}
