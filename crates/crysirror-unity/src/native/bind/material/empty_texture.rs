// SPDX-License-Identifier: MPL-2.0
//! Unity 2023.1, 2023.2 and 6 Texture2D(int width, int height) dispatch here only when
//! both are zero. The writable argument is the managed object itself.
//! 6000.7.0f1 Linux Mono UnityPlayer.so 02d10e90: allocate, initialize
//! 120/124/128 to 0/0/8 (R8G8B8A8_UNorm), mip count at 70 to 1,
//! connect to the wrapper at 02d1117a and return true at 02d1119d.
//! Constructor 025fc0d0 sets readable byte 13d, read by 02521d60.
use super::*;
use crate::native::bind::{matches_static_icall, props::mono6};
use crysirror_dotnet::clr::metadata::TypeSig;

const OWNER: &str = "UnityEngine.Texture2D";
const CREATE: &str = "Internal_CreateEmptyImpl";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some((module, asm)) = vm.assemblies().find(|(_, asm)| {
        asm.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, asm.module_version_id)
    }) else {
        return;
    };
    let Ok(ty) = vm.find_type(module, OWNER) else {
        return;
    };
    if !vm
        .find_method(module, OWNER, CREATE, 1)
        .and_then(|h| asm.method(h.token))
        .is_ok_and(|m| {
            m.owner == ty.token
                && matches_static_icall(m, &[TypeSig::Class(ty.token)], &TypeSig::Bool)
        })
    {
        return;
    }
    on(vm, e, OWNER, &[CREATE], 1, true, move |e, vm, args| {
        let wrapper = &args[0];
        // create_texture also supports resizing an existing asset. A
        // malformed constructor call must not discard a live pixel buffer.
        if wrapper.is_null()
            || vm.runtime_type(wrapper)? != ty
            || e.world()?.try_id(wrapper).is_some()
        {
            return Err(host("expected a fresh Texture2D constructor receiver"));
        }
        let id = create_texture(e, vm, wrapper, 0, 0, 4)?;
        set_transfer(e, id, false)?;
        mips::set_count(e, id, 0, 0, 1, false)?;
        Ok(boolean(true))
    });
}

#[test]
#[ignore = "requires original Linux Mono Unity 2023.1, 2023.2 or 6 CoreModule"]
fn original_empty_texture_constructor_and_image_upload() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "Unity.Scripting.dll",
        "UnityEngine.ScriptingModule.dll",
        "UnityEngine.ManagedKernelModule.dll",
    ] {
        let file = dir.join(name);
        if file.is_file() {
            vm.load_assembly(&fs::read(file)?)?;
        }
    }
    let module = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [64, 64], Some(24));
    bind::install(&mut vm, &e);
    let ty = vm.find_type(module, OWNER)?;
    let ctor = vm.find_method(module, OWNER, ".ctor", 2)?;
    let def = vm.assembly(module)?.method(ctor.token)?;
    assert!(def.body.is_some());
    assert_eq!(def.signature.params, [TypeSig::I4, TypeSig::I4]);
    let receiver = Value::Object(vm.new_object(&ty)?);
    let _root = vm.root(receiver.as_object()?)?;
    assert_eq!(
        vm.invoke(ctor, &[receiver.clone(), Value::I32(0), Value::I32(0)])?,
        None
    );
    let id = e.world()?.id(&receiver)?;
    assert_eq!(e.world()?.obj(id)?.class, CLASS_TEXTURE_2D);
    assert_eq!(texture_size(&e, id)?, (0, 0));
    assert_eq!(mips::count(&e, id)?, 1);
    assert_eq!(bind::format_utility::texture_format_of(&e, id)?, 8);
    assert!(cpu_pixels(&e, id)?.rgba.is_empty());
    let rgba = [1, 2, 3, 255, 40, 50, 60, 70];
    let png = crysirror_image::encode_png_pixels(2, 1, &rgba)?;
    assert!(!load_image_into(&e, id, b"invalid", true)?);
    assert_eq!(texture_size(&e, id)?, (0, 0));
    assert!(load_image_into(&e, id, &png, true)?);
    assert_eq!(e.world()?.id(&receiver)?, id);
    assert_eq!(texture_size(&e, id)?, (2, 1));
    assert_eq!(cpu_pixels(&e, id)?.rgba.as_ref(), &rgba);

    // Validate the bool that the original constructor pops, and ensure
    // a repeated host invocation cannot overwrite the uploaded image.
    let create = vm.find_method(module, OWNER, CREATE, 1)?;
    assert!(vm.invoke(create.clone(), &[Value::Null]).is_err());
    let second = Value::Object(vm.new_object(&ty)?);
    assert_eq!(
        vm.invoke(create.clone(), std::slice::from_ref(&second))?,
        boolean(true)
    );
    let other = e.world()?.id(&second)?;
    assert_ne!(other, id);
    assert_eq!(texture_size(&e, other)?, (0, 0));
    assert!(cpu_pixels(&e, other)?.rgba.is_empty());
    assert!(vm.invoke(create, &[receiver]).is_err());
    assert_eq!(cpu_pixels(&e, id)?.rgba.as_ref(), &rgba);
    Ok(())
}
