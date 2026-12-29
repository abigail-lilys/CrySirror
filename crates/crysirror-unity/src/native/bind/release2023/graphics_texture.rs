// SPDX-License-Identifier: MPL-2.0
//! GraphicsTexture owns an ordinary world texture. Both borrowed Texture
//! views and the existing Gfx blit/copy routes use that world's instance ID.
use crate::managed::Value as Field;
use crate::native::bind::{
    self,
    extras::{get_field, put_fields},
    format_utility, graphics_format, material, props, rendertexture,
};
use crate::native::{Engine, R, Shared, anyhow_err, gfx::Pixels, host, lifecycle};
use crysirror_dotnet::clr::{Error, Runtime, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const GT: &str = "UnityEngine.Rendering.GraphicsTexture";
const NAMES: [&str; 9] = [
    "width",
    "height",
    "depth",
    "arrayLength",
    "format",
    "dimension",
    "mipCount",
    "numSamples",
    "flags",
];

#[derive(Clone, Default)]
pub(super) struct Owners(Arc<Mutex<HashMap<i32, usize>>>);

impl Owners {
    pub(super) fn retain(&self, id: i32) -> R<()> {
        if let Some(n) = self
            .0
            .lock()
            .map_err(|_| host("GraphicsTexture lock"))?
            .get_mut(&id)
        {
            *n += 1;
        }
        Ok(())
    }
    fn release(&self, e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
        let mut entries = self.0.lock().map_err(|_| host("GraphicsTexture lock"))?;
        // A view from Texture.graphicsTexture does not own the source Texture.
        let Some(n) = entries.get_mut(&id) else {
            return Ok(());
        };
        *n -= 1;
        if *n == 0 {
            entries.remove(&id);
            drop(entries);
            lifecycle::destroy_now(e, vm, id)?;
        }
        Ok(())
    }
}
fn exception(msg: impl Into<String>) -> Error {
    Error::Managed {
        type_name: "System.Exception".into(),
        message: msg.into(),
        stack_trace: vec![],
    }
}
fn validate([w, h, d, layers, fmt, dim, mips, samples, flags]: [i32; 9]) -> R<()> {
    if !(1..=8192).contains(&w)
        || !(1..=8192).contains(&h)
        || !(1..=w.max(h).ilog2() as i32 + 1).contains(&mips)
    {
        return Err(exception(
            "GraphicsTexture: Failed to initialize with provided descriptor",
        ));
    }
    if (d, layers, dim, samples) != (1, 1, 2, 1)
        || !matches!(fmt, 1..=8 | 57 | 59)
        || !matches!(flags, 0 | 1)
    {
        return Err(Error::Unsupported(
            "GraphicsTexture requires single-sample 2D byte color storage without random writes"
                .into(),
        ));
    }
    Ok(())
}
fn allocate(e: &Engine, vm: &mut Runtime, desc: &Value) -> R<i32> {
    // 2023.1's seven-field descriptor predates numSamples and flags.
    let mut v = [0; 9];
    v[7] = 1;
    let count = if e.since(2023, 2) { 9 } else { 7 };
    for (out, name) in v.iter_mut().zip(NAMES).take(count) {
        *out = get_field(vm, desc, name)?.as_i32()?;
    }
    validate(v)?;
    let [w, h, _, _, fmt, _, mips, _, flags] = v;
    let rt = flags == 1;
    let ty = e.managed_type(
        vm,
        if rt {
            "UnityEngine.RenderTexture"
        } else {
            "UnityEngine.Texture2D"
        },
    )?;
    let obj = vm.new_object(&ty)?;
    let id = if rt {
        let mut fields = rendertexture::defaults(w, h);
        for (k, n) in [
            ("m_Depth", 0),
            ("m_DepthStencilFormat", 0),
            ("m_Flags", i32::from(mips > 1)),
        ] {
            props::set_field(&mut fields, k, Field::Int(n.into()));
        }
        let id = material::new_asset(e, vm, obj, rendertexture::CLASS_RENDER_TEXTURE, "", fields)?;
        if let Err(err) = rendertexture::ensure_pixels(e, id) {
            lifecycle::destroy_now(e, vm, id)?;
            return Err(err);
        }
        id
    } else {
        material::create_texture(
            e,
            vm,
            &Value::Object(obj),
            w,
            h,
            graphics_format::texture_id(fmt)?,
        )?
    };
    let srgb = format_utility::need(fmt)?.srgb;
    props::update_fields(e, id, |f| {
        for (key, n) in [
            ("m_GraphicsFormat", fmt),
            ("m_ColorSpace", i32::from(srgb)),
            ("m_MipCount", mips),
            ("m_Dimension", 2),
        ] {
            props::set_field(f, key, Field::Int(n.into()));
        }
    })?;
    Ok(id)
}
fn describe(e: &Engine, id: i32) -> R<[i32; 9]> {
    let class = e.world()?.obj(id)?.class;
    let target = rendertexture::is_render_texture(class);
    if !target && class != material::CLASS_TEXTURE_2D {
        return Err(Error::Unsupported(
            "GraphicsTexture view requires a 2D texture".into(),
        ));
    }
    let (w, h) = material::texture_size(e, id)?;
    Ok([
        w,
        h,
        1,
        1,
        format_utility::texture_format_of(e, id)?,
        props::get_num(e, id, "m_Dimension", 2.)? as i32,
        material::mips::count(e, id)?,
        props::get_num(e, id, "m_AntiAliasing", 1.)? as i32,
        i32::from(target),
    ])
}
// 6000.7 Linux 0x2d7a680/0x2d7a6d0 both enter 0x2c89f60. Reject
// render targets and short data. Extra bytes do not belong to this chain.
fn upload(e: &Engine, vm: &mut Runtime, id: i32, ptr: usize, len: u64) -> R<()> {
    let desc = describe(e, id)?;
    let [w, h, _, _, fmt, _, levels, _, flags] = desc;
    if flags & 1 != 0 {
        return Err(exception(
            "GraphicsTexture: Cannot upload data to graphics texture initialized as a render target.",
        ));
    }
    validate(desc)?;
    let mut layout = vec![];
    let mut total = 0;
    for level in 0..levels as u32 {
        let (x, y) = (((w as u32) >> level).max(1), ((h as u32) >> level).max(1));
        let size = format_utility::mip_size(fmt, x, y, 1)? as usize;
        layout.push((level, x, y, total..total + size));
        total += size;
    }
    if len < total as u64 {
        return Err(exception(format!(
            "GraphicsTexture: Insufficient data size {len} to upload to graphics texture with total size {total}"
        )));
    }
    vm.check_owned_guest_range(ptr, total)?;
    let mut copies = Vec::with_capacity(layout.len());
    for (level, width, height, range) in layout {
        let data = vm.read_native(ptr + range.start, range.len())?;
        let img = crate::unity6::decode_texture_level(
            width,
            height,
            graphics_format::texture_id(fmt)?,
            data,
        )
        .map_err(anyhow_err)?;
        copies.push((
            level,
            Pixels {
                width,
                height,
                rgba: img.rgba.into(),
                revision: 0,
            },
        ));
    }
    material::mips::copy_levels(e, id, copies)
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) -> Owners {
    let owners = Owners::default();
    let Some(module) = vm.assemblies().find_map(|(i, a)| {
        (a.name == "UnityEngine.CoreModule"
            && props::mono6::verified_linux_core(e, a.module_version_id))
        .then_some(i)
    }) else {
        return owners;
    };
    let legacy = e.unity_version == "2023.1.22f1";
    for (name, n) in [
        ("get_state", 0),
        ("ReleaseBuffer", 0),
        ("InitBuffer_Injected", 1),
        ("get_descriptor_Injected", 2),
        ("get_state_Injected", 1),
        ("ReleaseBuffer_Injected", 1),
        ("ReleaseBufferOnMain_Injected", 1),
        ("UploadBuffer_Injected", 3),
        ("UploadBuffer_Array_Injected", 2),
    ] {
        let instance = n == 0;
        if !bind::native_entry(vm, module, GT, name, n).is_some_and(|s| s.has_this == instance) {
            continue;
        }
        let refs = owners.clone();
        bind::register(
            vm,
            e,
            GT,
            name,
            n,
            !instance,
            Arc::new(move |e, vm, a| {
                if name == "InitBuffer_Injected" {
                    let id = allocate(e, vm, &a[0])?;
                    refs.0
                        .lock()
                        .map_err(|_| host("GraphicsTexture lock"))?
                        .insert(id, 1);
                    return Ok(Some(Value::NativeInt(id as isize)));
                }
                // 2023.1 passes a managed receiver even to the static
                // get_descriptor_Injected. Later wrappers pass m_Ptr.
                let ptr = if legacy {
                    vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?
                } else {
                    a[0].as_native_int()?
                };
                let id = i32::try_from(ptr).map_err(|_| host("GraphicsTexture pointer"))?;
                match name {
                    "get_descriptor_Injected" => {
                        let fields = NAMES
                            .into_iter()
                            .zip(describe(e, id)?.map(Value::I32))
                            .take(if legacy { 7 } else { 9 })
                            .collect::<Vec<_>>();
                        put_fields(vm, &a[1], &fields)?;
                    }
                    "get_state" | "get_state_Injected" => {
                        let ready = material::pixels(e, id)?.is_some();
                        return Ok(Some(Value::I32(if ready { 2 } else { 0 })));
                    }
                    "ReleaseBuffer" | "ReleaseBuffer_Injected" | "ReleaseBufferOnMain_Injected" => {
                        refs.release(e, vm, id)?
                    }
                    _ => {
                        let (ptr, len) = if n == 3 {
                            (a[1].as_native_int()?, a[2].as_i64()? as u64)
                        } else {
                            let size = get_field(vm, &a[1], "length")?.as_i32()?;
                            (
                                get_field(vm, &a[1], "begin")?.as_native_int()?,
                                u64::try_from(size).map_err(|_| host("negative upload size"))?,
                            )
                        };
                        upload(e, vm, id, ptr as usize, len)?;
                        return Ok(Some(Value::I32(1)));
                    }
                }
                Ok(None)
            }),
        );
    }
    owners
}

#[test]
#[ignore = "requires an original Linux Mono CoreModule"]
fn original_graphics_texture_lifetime() -> anyhow::Result<()> {
    use crate::native::session;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let ver = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "Unity.Scripting",
        "UnityEngine.CoreModule",
    ] {
        let path = dir.join(format!("{name}.dll"));
        if path.is_file() {
            vm.load_assembly(&std::fs::read(path)?)?;
        }
    }
    let e = session::empty_engine_for_target(&ver, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let gt = e.managed_type(&vm, GT)?;
    let dt = "UnityEngine.Rendering.GraphicsTextureDescriptor";
    let ty = e.managed_type(&vm, dt)?;
    let ctor = vm.find_method_by_signature(&gt, ".ctor", &[ty])?;
    let instance = |vm: &mut Runtime, obj: &Value, name: &str| -> R<Value> {
        let m = vm.find_method(gt.assembly, GT, name, 0)?;
        Ok(vm
            .invoke(m, std::slice::from_ref(obj))?
            .unwrap_or(Value::Null))
    };
    let count = if ver == "2023.1.22f1" { 7 } else { 9 };
    let create = |vm: &mut Runtime, w: i32, flag: i32| -> R<Value> {
        let fields = NAMES
            .into_iter()
            .zip([w, 2, 1, 1, 8, 2, 2, 1, flag].map(Value::I32))
            .take(count)
            .collect::<Vec<_>>();
        let desc = bind::text::make_struct(&e, vm, dt, &fields)?;
        let obj = Value::Object(vm.new_object(&gt)?);
        vm.invoke(ctor.clone(), &[obj.clone(), desc])?;
        Ok(obj)
    };
    assert!(create(&mut vm, 0, 0).is_err());
    let obj = create(&mut vm, 2, 0)?;
    let _root = vm.root(obj.as_object()?)?;
    let id = vm.get_field(obj.as_object()?, "m_Ptr")?.as_native_int()? as i32;
    let desc = instance(&mut vm, &obj, "get_descriptor")?;
    for (k, v) in NAMES
        .into_iter()
        .zip([2, 2, 1, 1, 8, 2, 2, 1, 0])
        .take(count)
    {
        assert_eq!(get_field(&vm, &desc, k)?, Value::I32(v), "{k}");
    }
    assert_eq!(instance(&mut vm, &obj, "get_state")?, Value::I32(2));
    if count == 7 {
        instance(&mut vm, &obj, "Dispose")?;
        assert_eq!(vm.get_field(obj.as_object()?, "m_Ptr")?.as_native_int()?, 0);
        assert!(!e.gfx()?.textures.contains_key(&id));
        return Ok(());
    }
    // A borrowed GraphicsTexture wraps an ordinary Texture2D; its
    // finalizer branch must not destroy the underlying texture.
    let source_ty = e.managed_type(&vm, "UnityEngine.Texture2D")?;
    let source = Value::Object(vm.new_object(&source_ty)?);
    let borrowed = material::create_texture(&e, &mut vm, &source, 3, 1, 4)?;
    let get = vm.find_method(gt.assembly, "UnityEngine.Texture", "get_graphicsTexture", 0)?;
    let view = vm.invoke(get, &[source])?.unwrap();
    let _view = vm.root(view.as_object()?)?;
    let view_desc = instance(&mut vm, &view, "get_descriptor")?;
    assert_eq!(get_field(&vm, &view_desc, "width")?, Value::I32(3));
    let finalize = vm.find_method(gt.assembly, GT, "Dispose", 1)?;
    vm.invoke(finalize, &[view, Value::I32(0)])?;
    assert!(e.gfx()?.textures.contains_key(&borrowed));
    lifecycle::destroy_now(&e, &mut vm, borrowed)?;
    let rt = create(&mut vm, 2, 1)?;
    let _target = vm.root(rt.as_object()?)?;
    let target = vm.get_field(rt.as_object()?, "m_Ptr")?.as_native_int()? as i32;
    if e.since(6000, 0) {
        let bytes = vm.find_method(gt.assembly, GT, "UploadData", 1)?;
        let ptr = vm.find_method(gt.assembly, GT, "UploadData", 2)?;
        let image = Value::Object(vm.new_byte_array((0u8..22).collect())?);
        let _image = vm.root(image.as_object()?)?;
        vm.invoke(bytes.clone(), &[obj.clone(), image.clone()])?;
        let level = material::mips::published(&e, id, 0)?;
        assert_eq!(
            &*level.rgba,
            &[8, 9, 10, 11, 12, 13, 14, 15, 0, 1, 2, 3, 4, 5, 6, 7]
        );
        assert_eq!(
            &*material::mips::published(&e, id, 1)?.rgba,
            &[16, 17, 18, 19]
        );
        assert!(
            vm.invoke(bytes.clone(), &[rt.clone(), image.clone()])
                .is_err()
        );
        let short = Value::Object(vm.new_byte_array(vec![9; 19])?);
        assert!(vm.invoke(bytes.clone(), &[obj.clone(), short]).is_err());
        assert_eq!(
            material::mips::published(&e, id, 0)?.revision,
            level.revision
        );
        let address = vm.allocate_domain_storage(20, 8)?;
        vm.write_native(address, &[63; 20])?;
        vm.invoke(
            ptr,
            &[
                obj.clone(),
                Value::NativeInt(address as isize),
                Value::I32(20),
            ],
        )?;
        vm.release_domain_storage(address)?;
        assert_eq!(&*material::mips::published(&e, id, 0)?.rgba, &[63; 16]);
        assert_eq!(&*material::mips::published(&e, id, 1)?.rgba, &[63; 4]);
        instance(&mut vm, &obj, "Dispose")?;
        assert!(vm.invoke(bytes, &[obj.clone(), image]).is_err());
    } else {
        instance(&mut vm, &obj, "Dispose")?;
    }
    assert_eq!(vm.get_field(obj.as_object()?, "m_Ptr")?.as_native_int()?, 0);
    assert!(!e.gfx()?.textures.contains_key(&id));
    vm.invoke_static(gt.assembly, GT, "set_active", &[rt.clone()])?;
    assert_eq!(e.gfx()?.active_render_texture, Some(target));
    let alias = vm
        .invoke_static(gt.assembly, GT, "get_active", &[])?
        .unwrap();
    let _alias = vm.root(alias.as_object()?)?;
    instance(&mut vm, &rt, "Dispose")?;
    rendertexture::clear_color(&e, target, [1., 0., 0., 1.])?;
    assert_eq!(
        &material::pixels(&e, target)?.unwrap().rgba[..4],
        &[255, 0, 0, 255]
    );
    instance(&mut vm, &alias, "Dispose")?;
    assert!(!e.gfx()?.textures.contains_key(&target));
    assert_eq!(e.gfx()?.active_render_texture, None);
    Ok(())
}
