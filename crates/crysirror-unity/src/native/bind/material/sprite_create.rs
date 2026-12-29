// SPDX-License-Identifier: MPL-2.0
//! The internal Sprite.Create overload, independent of the public, texture-first one.
use super::*;
use crate::native::bind::matches_static_icall;
use crysirror_dotnet::clr::metadata::TypeSig;

const SPRITE: &str = "UnityEngine.Sprite";
const CREATE: &str = "Create_Injected";
const RENAMED: &str = "CreateSpriteWithoutTextureScripting_Injected";

// 2018.1.9f2 CoreModule 060009B9 explicitly names the FreeFunction
// CreateSpriteWithoutTextureScripting. It takes the addresses of the two
// structs and passes the float and optional Texture2D (default null) directly
// to 060009BC, returning Sprite. 2018.2.21f1 calls the renamed entry instead.
fn legacy_entry(vm: &Runtime) -> bool {
    let Some((module, asm)) = vm
        .assemblies()
        .find(|(_, a)| a.name == "UnityEngine.CoreModule")
    else {
        return false;
    };
    let Ok(method) = vm
        .find_method(module, SPRITE, CREATE, 4)
        .and_then(|h| asm.method(h.token))
    else {
        return false;
    };
    let (Ok(rect), Ok(pivot), Ok(texture), Ok(sprite)) = (
        vm.find_type(module, "UnityEngine.Rect"),
        vm.find_type(module, "UnityEngine.Vector2"),
        vm.find_type(module, "UnityEngine.Texture2D"),
        vm.find_type(module, SPRITE),
    ) else {
        return false;
    };
    let byref = |token| TypeSig::ByRef(Box::new(TypeSig::ValueType(token)));
    matches_static_icall(
        method,
        &[
            byref(rect.token),
            byref(pivot.token),
            TypeSig::R4,
            TypeSig::Class(texture.token),
        ],
        &TypeSig::Class(sprite.token),
    )
}

pub(super) fn install(
    vm: &mut Runtime,
    e: &Shared,
    factory: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
) {
    let names: &[&str] = if legacy_entry(vm) {
        &[RENAMED, CREATE]
    } else {
        &[RENAMED]
    };
    on(vm, e, SPRITE, names, 4, true, factory);
}

#[test]
#[ignore = "requires Unity 2018.1, 2018.2 or 2019.4 Mono CoreModule"]
fn original_sprite_create_optional_texture() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let module = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine(&version, [320, 180]);
    let legacy = version.starts_with("2018.1.");
    assert_eq!(legacy_entry(&vm), legacy);
    bind::install(&mut vm, &e);

    // Create(Texture2D, Rect, Vector2, float) has the same arity.
    let owner = vm.find_type(module, SPRITE)?;
    let texture_ty = vm.find_type(module, "UnityEngine.Texture2D")?;
    let params = [
        vm.find_type(module, "UnityEngine.Rect")?,
        vm.find_type(module, "UnityEngine.Vector2")?,
        vm.builtin("System.Single"),
        texture_ty.clone(),
    ];
    let wrapper = vm.find_method_by_signature(&owner, "Create", &params)?;
    assert!(vm.assembly(module)?.method(wrapper.token)?.body.is_some());
    let native = vm.find_method(module, SPRITE, if legacy { CREATE } else { RENAMED }, 4)?;
    let texture = Value::Object(vm.new_object(&texture_ty)?);
    create_texture(&e, &mut vm, &texture, 64, 32, 4)?;
    let rect = [4., 7., 32., 16.];
    let mut args = [
        e.layouts.new_rect(&mut vm, rect)?,
        e.layouts.new_vec2(&mut vm, Vec2::new(0.25, 0.75))?,
        Value::F32(8.),
        Value::Null,
    ];
    let mut ids = Vec::new();
    for optional in [Value::Null, texture] {
        args[3] = optional;
        let value = vm.invoke(wrapper.clone(), &args)?.unwrap();
        assert_eq!(vm.runtime_type(&value)?, owner);
        ids.push(e.world()?.id(&value)?);
        let get = |vm: &mut Runtime, name: &str| -> R<Value> {
            let m = vm.find_method(module, SPRITE, name, 0)?;
            Ok(vm.invoke(m, std::slice::from_ref(&value))?.unwrap())
        };
        assert_eq!(get(&mut vm, "get_texture")?, args[3]);
        assert_eq!(get(&mut vm, "get_pixelsPerUnit")?, Value::F32(8.));
        let r = get(&mut vm, "get_rect")?;
        assert_eq!(e.layouts.rect(&mut vm, &r)?, rect);
        let p = get(&mut vm, "get_pivot")?;
        assert_eq!(e.layouts.vec2(&mut vm, &p)?, Vec2::new(8., 12.));
        let b = get(&mut vm, "get_border")?;
        assert_eq!(e.layouts.vec4(&mut vm, &b)?, Vec4::ZERO);
        let bounds = get(&mut vm, "get_bounds")?;
        let (center, extents) = bind::mesh::read_bounds(&e, &mut vm, &bounds)?;
        assert_eq!(center.truncate(), Vec2::new(1., -0.5));
        assert_eq!(extents.truncate(), Vec2::new(2., 1.));
    }
    assert_ne!(ids[0], ids[1]);
    // Malformed host input must fail before publishing an asset. This is
    // an adapter boundary check, not a claim about native numeric limits.
    let count = e.world()?.objects.len();
    args[0] = Value::Null;
    assert!(vm.invoke(native, &args).is_err());
    assert_eq!(e.world()?.objects.len(), count);
    Ok(())
}
