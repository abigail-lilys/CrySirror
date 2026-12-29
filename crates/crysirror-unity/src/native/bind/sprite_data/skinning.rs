// SPDX-License-Identifier: MPL-2.0
//! SpriteSkin uploads final skinning matrices, not joint local transforms.
//! The simple sprite pass applies them to the same vertices as blend shapes.
use super::*;
use crate::native::bind::{matches_static_icall, player_buffer, props::mono6, sprite_shape};
use crysirror_dotnet::clr::metadata::TypeSig;
use glam::Mat4;

const SHAPE: &str = "UnityEngine.U2D.SpriteShapeRenderer";
const RENDERER: &str = "UnityEngine.SpriteRenderer";
const BATCH: &str = "SetBoneTransformsArray";
const SINGLE: &str = "SetBoneTransforms_Injected";
const SPLINES: &str = "GetSplineMeshCount_Injected";

fn upload(
    e: &Engine,
    vm: &mut Runtime,
    rid: i32,
    p: usize,
    n: i32,
    bounds: Option<(Vec3, Vec3)>,
) -> R<()> {
    // Linux 2023.2.22f1 SpriteRenderer::SetBoneTransforms 0xa8d431:
    // null or zero retains state, other uploads copy count * 64 bytes.
    if p == 0 || n == 0 {
        return Ok(());
    }
    let bytes = player_buffer::read(e, vm, p, count(n)? * 64)?;
    let matrices = bytes
        .chunks_exact(64)
        .map(|m| Mat4::from_cols_array(&std::array::from_fn(|i| scalar(&m[i * 4..]))))
        .collect();
    let sid = props::object_id(e, vm, rid, "m_Sprite")?.unwrap_or_default();
    if sid != 0 {
        initial(e, vm, sid)?;
    }
    let mut g = e.gfx()?;
    let s = &mut g.sprites;
    if s.deform.get(&rid).is_some_and(|d| d.sprite != sid) {
        s.clear_renderer(vm, rid)?;
    }
    let d = s.deform.entry(rid).or_default();
    d.sprite = sid;
    d.matrices = matrices;
    if d.borrowed_2019.take().is_some() || d.published.is_some() {
        d.published = None;
        d.bounds = None;
    }
    if let Some(b) = bounds {
        d.bounds = Some(b);
    }
    Ok(())
}

fn batch(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    // 0x889790: each row is pointer, matrix count (not byte count), Bounds.
    let n = a[4].as_i32()?;
    if n <= 0 {
        return Ok(None);
    }
    let n = count(n)?;
    let rows = vm.array_values(&a[0])?;
    if rows.len() < n {
        return Err(host("SpriteRenderer bone batch exceeds renderer array"));
    }
    let pointers = player_buffer::read(e, vm, a[1].as_native_int()? as usize, n * 8)?;
    let sizes = player_buffer::read(e, vm, a[2].as_native_int()? as usize, n * 4)?;
    let bounds = player_buffer::read(e, vm, a[3].as_native_int()? as usize, n * 24)?;
    for (i, r) in rows.iter().take(n).enumerate() {
        if r.is_null() {
            continue;
        }
        let p = u64::from_le_bytes(pointers[i * 8..][..8].try_into().unwrap()) as usize;
        let size = i32::from_le_bytes(sizes[i * 4..][..4].try_into().unwrap());
        if p == 0 || size <= 0 {
            continue;
        }
        let rid = {
            let w = e.world()?;
            let id = w.id(r)?;
            if w.obj(id)?.class != 212 {
                return Err(host("bone batch expected SpriteRenderer"));
            }
            id
        };
        let v = |at: usize| {
            Vec3::from_array(std::array::from_fn(|k| {
                scalar(&bounds[24 * i + 4 * (at + k)..])
            }))
        };
        upload(e, vm, rid, p, size, Some((v(0), v(3))))?;
    }
    Ok(None)
}

fn receiver(
    e: &Engine,
    vm: &mut Runtime,
    ty: &crysirror_dotnet::clr::TypeHandle,
    class: i32,
    arg: &Value,
) -> R<i32> {
    #[cfg(feature = "il2cpp-guest")]
    let converted = crate::player_il2cpp::guest_object_id(e, arg.as_native_int()? as u64)?
        .map(|id| Value::NativeInt(id as isize));
    #[cfg(feature = "il2cpp-guest")]
    let arg = converted.as_ref().unwrap_or(arg);
    let obj = mono6::component_receiver(e, vm, ty, class, arg)?;
    e.world()?.id(&obj)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // Check the exact metadata below for both Mono and reflected IL2CPP.
    // No binding is installed on releases lacking the injected ABI.
    use TypeSig::{I, I4, Void};
    let ptr = TypeSig::Ptr(Box::new(Void));
    let signature = |vm: &Runtime, owner: &str, name: &str, params: &[TypeSig], ret: &TypeSig| {
        let Ok(Some(t)) = e.managed_type_if_loaded(vm, owner) else {
            return false;
        };
        vm.find_method(t.assembly, owner, name, params.len())
            .and_then(|h| vm.assembly(t.assembly)?.method(h.token))
            .is_ok_and(|m| m.owner == t.token && matches_static_icall(m, params, ret))
    };
    if let Ok(Some(ty)) = e.managed_type_if_loaded(vm, RENDERER)
        && signature(vm, RENDER_2019, SINGLE, &[I, ptr.clone(), I4], &Void)
    {
        let rows = TypeSig::SzArray(Box::new(TypeSig::Class(ty.token)));
        if signature(
            vm,
            RENDER_2019,
            BATCH,
            &[rows, ptr.clone(), ptr.clone(), ptr, I4],
            &Void,
        ) {
            on(vm, e, RENDER_2019, &[BATCH], 5, true, batch);
        }
        let engine = e.clone();
        vm.bind_named(RENDER_2019, SINGLE, 3, true, move |vm, a| {
            let rid = receiver(&engine, vm, &ty, 212, &a[0])?;
            upload(
                &engine,
                vm,
                rid,
                a[1].as_native_int()? as usize,
                a[2].as_i32()?,
                None,
            )?;
            Ok(None)
        });
    }
    if let Ok(Some(ty)) = e.managed_type_if_loaded(vm, SHAPE)
        && signature(vm, SHAPE, SPLINES, &[I], &I4)
    {
        let engine = e.clone();
        vm.bind_named(SHAPE, SPLINES, 1, true, move |vm, a| {
            let id = receiver(&engine, vm, &ty, sprite_shape::CLASS, &a[0])?;
            // 0x131e3a0 reads the published render data's +0xd8 vector
            // length. SetSegmentCount only reserves a staging buffer.
            let g = engine.gfx()?;
            let n = g.shapes.get(&id).map_or(0, |s| {
                s.mesh
                    .submeshes
                    .iter()
                    .filter(|m| !m.indices.is_empty())
                    .count()
            });
            Ok(Some(Value::I32(n as i32)))
        });
    }
}

#[cfg(all(test, feature = "il2cpp-guest"))]
pub(crate) use tests::sprite as test_sprite;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        managed::{Fields, Value as Field},
        native::{bind, lifecycle, session},
    };
    use std::{env, fs, path::PathBuf};
    fn setup(shape: bool) -> anyhow::Result<(Runtime, Shared, usize)> {
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "mscorlib.dll",
            "netstandard.dll",
            "UnityEngine.ManagedKernelModule.dll",
            "UnityEngine.ScriptingModule.dll",
        ] {
            let file = dir.join(name);
            if file.is_file() {
                vm.load_assembly(&fs::read(file)?)?;
            }
        }
        let mut asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        if shape {
            asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.SpriteShapeModule.dll"))?)?;
        }
        let target = if version.starts_with("2019.") { 19 } else { 24 };
        let e = session::empty_engine_for_target(&version, [320, 180], Some(target));
        bind::install(&mut vm, &e);
        let scene = e.world()?.new_scene("Skin", "Skin.unity", 0);
        e.world()?.active_scene = scene;
        Ok((vm, e, asm))
    }

    pub(crate) fn sprite() -> Fields {
        let desc = (0..14)
            .map(|k| {
                let (offset, format, dimension) = match k {
                    0 => (0, 0, 3),
                    12 => (12, 0, 4),
                    13 => (28, 10, 4),
                    _ => (0, 0, 0),
                };
                Field::Struct(Fields(vec![
                    ("stream".into(), Field::Int(0)),
                    ("offset".into(), Field::Int(offset)),
                    ("format".into(), Field::Int(format)),
                    ("dimension".into(), Field::Int(dimension)),
                ]))
            })
            .collect();
        let mut vertices = vec![];
        for p in [Vec3::X, Vec3::Y, Vec3::ZERO] {
            vertices.extend(
                p.to_array()
                    .into_iter()
                    .chain([0.25, 0.75, 0., 0.])
                    .flat_map(f32::to_le_bytes),
            );
            vertices.extend([0u32, 1, 99, 99].into_iter().flat_map(u32::to_le_bytes));
        }
        let vd = Fields(vec![
            ("m_VertexCount".into(), Field::Int(3)),
            ("m_Channels".into(), Field::Array(desc)),
            ("m_DataSize".into(), Field::Bytes(vertices)),
        ]);
        let rd = Fields(vec![
            ("m_VertexData".into(), Field::Struct(vd)),
            ("m_IndexBuffer".into(), Field::Bytes(vec![0, 0, 1, 0, 2, 0])),
        ]);
        Fields(vec![("m_RD".into(), Field::Struct(rd))])
    }

    #[test]
    #[ignore = "requires original 2023.1 through 6000.4 CoreModule"]
    fn original_sprite_bone_transforms() -> anyhow::Result<()> {
        let (mut vm, e, asm) = setup(false)?;
        let mat = vm.new_object(&vm.find_type(asm, "UnityEngine.Material")?)?;
        let mat_id =
            material::new_asset(&e, &mut vm, mat, 21, "Sprites-Default", Fields::default())?;
        e.gfx()?.materials.insert(mat_id, Default::default());
        let asset = vm.new_object(&vm.find_type(asm, "UnityEngine.Sprite")?)?;
        let sid = material::new_asset(&e, &mut vm, asset, 213, "Skin", sprite())?;
        let sprite = e.world()?.wrapper(sid)?;
        let ty = vm.find_type(asm, RENDERER)?;
        let go = bind::core::create_game_object(&e, &mut vm, None, "Skin", false)?;
        let rid = bind::core::add_component(&e, &mut vm, go, &ty)?;
        let r = e.world()?.wrapper(rid)?;
        props::set_object(&e, rid, "m_Sprite", &sprite)?;
        let palette = [
            Mat4::from_scale(Vec3::splat(2.)),
            Mat4::from_translation(Vec3::Y * 4.),
        ];
        let bytes: Vec<_> = palette
            .into_iter()
            .flat_map(|m| m.to_cols_array())
            .flat_map(f32::to_le_bytes)
            .collect();
        let p = vm.allocate_domain_storage(128, 16)?;
        vm.write_native(p, &bytes)?;
        let addr = |v: usize| Value::NativeInt(v as isize);
        let single = |vm: &mut Runtime, ptr, n| {
            vm.invoke_static(
                asm,
                RENDER_2019,
                "SetBoneTransforms",
                &[r.clone(), addr(ptr), Value::I32(n)],
            )
        };
        single(&mut vm, p, 2)?;
        vm.release_domain_storage(p)?;
        single(&mut vm, 0, 0)?;
        let draw = |vm: &mut Runtime| geometry(&e, vm, sid, rid);
        let geo = draw(&mut vm)?.unwrap();
        assert_eq!(geo.vertices[0].0, Vec3::new(1.25, 3., 0.));
        assert_eq!(geo.vertices[1].0, Vec3::new(0., 4.25, 0.));
        assert_eq!(geo.triangles, vec![[0, 1, 2]]);
        // Unity 6 also fetches per-renderer blend weights. Both renderers
        // must be live and share the same asset to test isolation.
        let other_go = bind::core::create_game_object(&e, &mut vm, None, "Unskinned", false)?;
        let other = bind::core::add_component(&e, &mut vm, other_go, &ty)?;
        props::set_object(&e, other, "m_Sprite", &sprite)?;
        assert!(geometry(&e, &mut vm, sid, other)?.is_none());
        let p = vm.allocate_domain_storage(240, 16)?;
        vm.write_native(p, &bytes[64..])?;
        vm.write_native(p + 64, &bytes[..64])?;
        vm.write_native(
            p + 128,
            &[0u64, p as u64, 0]
                .into_iter()
                .flat_map(u64::to_le_bytes)
                .collect::<Vec<_>>(),
        )?;
        vm.write_native(
            p + 152,
            &[0i32, 2, 1]
                .into_iter()
                .flat_map(i32::to_le_bytes)
                .collect::<Vec<_>>(),
        )?;
        vm.write_native(
            p + 164 + 24,
            &[1f32, 2., 3., 4., 5., 6.]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        )?;
        let rows = Value::Object(vm.new_array(ty, vec![Value::Null, r.clone(), r.clone()])?);
        let call = |vm: &mut Runtime, n| {
            vm.invoke_static(
                asm,
                RENDER_2019,
                BATCH,
                &[
                    rows.clone(),
                    addr(p + 128),
                    addr(p + 152),
                    addr(p + 164),
                    Value::I32(n),
                ],
            )
        };
        assert!(call(&mut vm, 4).is_err());
        call(&mut vm, 3)?;
        assert_eq!(
            e.gfx()?.sprites.bounds(rid),
            Some((Vec3::new(1., 2., 3.), Vec3::new(4., 5., 6.)))
        );
        vm.invoke_static(asm, RENDER_2019, "DeactivateDeformableBuffer", &[r.clone()])?;
        assert_eq!(e.gfx()?.sprites.bounds(rid), None);
        assert_eq!(
            draw(&mut vm)?.unwrap().vertices[0].0,
            Vec3::new(1.75, 1., 0.)
        );
        single(&mut vm, p, 1)?;
        assert!(draw(&mut vm).is_err());
        vm.release_domain_storage(p)?;
        lifecycle::destroy_now(&e, &mut vm, rid)?;
        assert!(!e.gfx()?.sprites.deform.contains_key(&rid));
        Ok(())
    }

    #[test]
    #[ignore = "requires original 2019.1/2 Experimental SpriteShapeModule"]
    fn original_sprite_experimental_shape_component() -> anyhow::Result<()> {
        let (mut vm, e, asm) = setup(true)?;
        let ty = vm.find_type(asm, "UnityEngine.Experimental.U2D.SpriteShapeRenderer")?;
        let go = bind::core::create_game_object(&e, &mut vm, None, "Shape", false)?;
        let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
        assert_eq!(e.world()?.obj(id)?.class, sprite_shape::CLASS);
        Ok(())
    }

    #[test]
    #[ignore = "requires original 2023.2+ SpriteShapeModule"]
    fn original_sprite_spline_mesh_count() -> anyhow::Result<()> {
        let (mut vm, e, asm) = setup(true)?;
        let ty = vm.find_type(asm, SHAPE)?;
        let go = bind::core::create_game_object(&e, &mut vm, None, "Shape", false)?;
        let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
        let obj = e.world()?.wrapper(id)?;
        let invoke = |vm: &mut Runtime, name: &str, args: &[Value]| {
            let m = vm.find_method(asm, SHAPE, name, args.len())?;
            let mut a = vec![obj.clone()];
            a.extend_from_slice(args);
            vm.invoke(m, &a)
        };
        let count = |vm: &mut Runtime| invoke(vm, "GetSplineMeshCount", &[]);
        assert_eq!(count(&mut vm)?, Some(Value::I32(0)));
        invoke(&mut vm, "SetSegmentCount", &[Value::I32(3)])?;
        invoke(&mut vm, "SetMeshDataCount", &[Value::I32(3), Value::I32(6)])?;
        let mut pointer = |k| -> anyhow::Result<usize> {
            let info = invoke(&mut vm, "GetDataInfo", &[Value::I32(k)])?.unwrap();
            Ok(bind::extras::get_field(&vm, &info, "m_Buffer")?.as_native_int()? as usize)
        };
        let idx = pointer(0)?;
        let seg = pointer(1)?;
        vm.write_native(idx, &[0, 0, 1, 0, 2, 0, 2, 0, 1, 0, 0, 0])?;
        let rows = [0i32, 3, 3, 0, 1, 0, 0, 1, 2, 3, 3, 2];
        vm.write_native(
            seg,
            &rows
                .into_iter()
                .flat_map(i32::to_le_bytes)
                .collect::<Vec<_>>(),
        )?;
        assert_eq!(count(&mut vm)?, Some(Value::I32(0)));
        sprite_shape::refresh(&e, &mut vm)?;
        assert_eq!(count(&mut vm)?, Some(Value::I32(2)));
        vm.write_native(seg + 36, &0i32.to_le_bytes())?;
        sprite_shape::refresh(&e, &mut vm)?;
        assert_eq!(count(&mut vm)?, Some(Value::I32(1)));
        Ok(())
    }
}
