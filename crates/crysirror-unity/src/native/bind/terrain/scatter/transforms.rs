// SPDX-License-Identifier: MPL-2.0
//! 2023.2 DetailDatabase::ComputeInstanceTransforms 0x13624d8 computes
//! the flat patch index, then looks up the byte layer in that patch. A
//! missing patch/layer returns AABB::zero (0x1362842) and an empty array.
//! A populated patch must run the placement job, not silently lose detail.
use super::*;
mod placement;
mod serialized;
use placement::{Output, Patch};

const METHOD: &str = "ComputeDetailInstanceTransforms";
const TRANSFORM: &str = "UnityEngine.DetailInstanceTransform";

fn patch(e: &Engine, id: i32, d: &Data, x: i32, y: i32, layer: i32) -> R<Option<Patch>> {
    let (count, per) = if let Some(res) = d.detail_resolution {
        res
    } else {
        (
            props::get_num(e, id, "m_DetailDatabase.m_PatchCount", 0.)? as i32,
            props::get_num(e, id, "m_DetailDatabase.m_PatchSamples", 0.)? as i32,
        )
    };
    let index = i64::from(y) * i64::from(count) + i64::from(x);
    if count <= 0 || per <= 0 || index < 0 || index >= i64::from(count) * i64::from(count) {
        e.warn("Terrain detail patch outside the detail database");
        return Ok(None);
    }
    if !(0..=255).contains(&layer) {
        return Ok(None);
    }
    let start_x = (index % count as i64) as usize * per as usize;
    let start_y = (index / count as i64) as usize * per as usize;
    let Some((side, cells)) = d.details.get(&(layer as usize)) else {
        if d.detail_resolution.is_some() {
            return Ok(None);
        }
        let per = per as usize;
        let Some((order, plane)) = props::with_fields(e, id, |f, _| {
            serialized::extract(
                f,
                index as usize,
                layer as u8,
                per,
                e.unity_version == "2021.3.45f2",
            )
        })??
        else {
            return Ok(None);
        };
        let cells: Vec<_> = plane
            .into_iter()
            .enumerate()
            .filter(|(_, n)| *n != 0)
            .map(|(i, n)| (i % per, i / per, n))
            .collect();
        return Ok((!cells.is_empty()).then_some(Patch {
            count: count as usize,
            per,
            x: start_x / per,
            z: start_y / per,
            order: Some(order),
            cells,
        }));
    };
    let end_x = (start_x + per as usize).min(*side);
    if start_x >= end_x {
        return Ok(None);
    }
    let mut nonzero = Vec::new();
    for row in start_y..(start_y + per as usize).min(*side) {
        let samples = cells
            .get(row * side + start_x..row * side + end_x)
            .ok_or_else(|| host("truncated terrain detail layer"))?;
        for (local_x, &n) in samples.iter().enumerate() {
            if n > 0 {
                nonzero.push((
                    local_x,
                    row - start_y,
                    u8::try_from(n).map_err(|_| host("terrain detail outside byte range"))?,
                ));
            }
        }
    }
    Ok((!nonzero.is_empty()).then_some(Patch {
        count: count as usize,
        per: per as usize,
        x: start_x / per as usize,
        z: start_y / per as usize,
        order: (layer == 0 && d.details.len() == 1).then_some(0),
        cells: nonzero,
    }))
}

pub(super) fn install(
    vm: &mut Runtime,
    e: &Shared,
    asm: usize,
    arrays: Option<&mesh::ArrayCapsule>,
) {
    let (Ok(owner), Ok(item), Ok(bounds)) = (
        vm.find_type(asm, TD),
        vm.find_type(asm, TRANSFORM),
        e.managed_type(vm, "UnityEngine.Bounds"),
    ) else {
        return;
    };
    on(
        vm,
        e,
        TD,
        &["get_internalHeightmapResolution"],
        0,
        false,
        |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::I32(load(e, id)?.width as i32)))
        },
    );
    let modern = arrays.is_some();
    let (name, n) = if modern {
        ("ComputeDetailInstanceTransforms_Injected", 7)
    } else {
        (METHOD, 5)
    };
    if vm.find_method(asm, TD, name, n).is_err() {
        return;
    }
    let arrays = arrays.cloned();
    let engine = e.clone();
    vm.bind_named(TD, name, n, modern, move |vm, a| {
        let id = if modern {
            mono6::asset_receiver(&engine, vm, &owner, CLASS_TERRAIN_DATA, &a[0])?;
            a[0].as_native_int()? as i32
        } else {
            engine.world()?.id(&a[0])?
        };
        let x = a[1].as_i32()?;
        let y = a[2].as_i32()?;
        let layer = a[3].as_i32()?;
        let density = a[4].as_f32()?;
        let d = load(&engine, id)?;
        let output = if let Some(patch) = patch(&engine, id, &d, x, y, layer)? {
            patch.place(&engine, vm, id, layer as usize, density, &d)?
        } else {
            Output::default()
        };
        let zero = vm.default_value(&bounds)?;
        crate::native::math::put(vm, &a[5], zero)?;
        if !output.words.is_empty() {
            let center = engine.layouts.new_vec3(vm, output.center)?;
            let extents = engine.layouts.new_vec3(vm, output.extents)?;
            crate::native::bind::extras::put_fields(
                vm,
                &a[5],
                &[("m_Center", center), ("m_Extents", extents)],
            )?;
        }
        if let Some(capsule) = &arrays {
            capsule.write_words(vm, &a[6], 6, &output.words)?;
            Ok(None)
        } else {
            let bytes = output.words.iter().flat_map(|w| w.to_le_bytes()).collect();
            Ok(Some(Value::Object(vm.array_from_native_image(
                &item,
                &[output.words.len() / 6],
                bytes,
            )?)))
        }
    });
}

#[test]
#[ignore = "requires original Linux Mono TerrainModule and CoreModule"]
fn original_terrain_transform_patches() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use Value::I32 as I;
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{env, fs, path::PathBuf};
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "Unity.Scripting",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
        "UnityEngine.TerrainModule",
    ] {
        let path = dir.join(format!("{name}.dll"));
        if path.is_file() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let e = session::empty_engine_for_target(&version, [64, 64], Some(24));
    bind::install(&mut vm, &e);
    let td = e.managed_type(&vm, TD)?;
    let obj = vm.new_object(&td)?;
    let id = bind::material::new_asset(
        &e,
        &mut vm,
        obj,
        CLASS_TERRAIN_DATA,
        "Details",
        Default::default(),
    )?;
    let call = |vm: &mut Runtime, name: &str, params: &[Value]| -> R<Option<Value>> {
        let m = vm.find_method(td.assembly, TD, name, params.len())?;
        let mut a = vec![Value::Object(obj)];
        a.extend_from_slice(params);
        vm.invoke(m, &a)
    };
    let old = version == "2021.3.45f2";
    if !old {
        call(&mut vm, "SetDetailScatterMode", &[I(1)])?;
    }
    call(&mut vm, "Internal_SetDetailResolution", &[I(2), I(8)])?;
    let layer = vm.new_md_array(
        crysirror_dotnet::clr::TypeHandle::builtin(8),
        &[1, 2],
        vec![I(2), I(5)],
    )?;
    let _layer_root = vm.root(layer)?;
    call(
        &mut vm,
        "SetDetailLayer",
        &[I(7), I(8), I(0), Value::Object(layer)],
    )?;
    let d = load(&e, id)?;
    assert!(patch(&e, id, &d, 0, 1, 0)?.is_some());
    assert!(patch(&e, id, &d, 1, 1, 0)?.is_some());
    assert!(patch(&e, id, &d, 0, 0, 0)?.is_none());
    let ty = e.managed_type(&vm, "UnityEngine.Bounds")?;
    let blank = vm.default_value(&ty)?;
    let array = vm.new_array(ty, vec![blank.clone()])?;
    let output = ManagedByRef::ArrayElement { array, index: 0 };
    let arg = Value::ByRef(output.clone());
    for (x, y, kind, density) in [(0, 0, 0, 1.), (1, 1, 1, 1.), (-1, 0, 0, 1.)] {
        let marker = e.layouts.new_vec3(&mut vm, Vec3::ONE)?;
        bind::extras::put_fields(&mut vm, &arg, &[("m_Center", marker)])?;
        let result = call(
            &mut vm,
            METHOD,
            &[I(x), I(y), I(kind), Value::F32(density), arg.clone()],
        )?
        .unwrap();
        assert_eq!(vm.array_values(&result)?.len(), 0);
        assert_eq!(vm.read_byref(&output)?, blank);
    }
    assert!(
        call(
            &mut vm,
            METHOD,
            &[I(1), I(1), I(0), Value::F32(1.), arg.clone()]
        )
        .is_err()
    );
    let scene = e.world()?.new_scene("Detail", "Detail.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "Grass", false)?;
    let filter = e.managed_type(&vm, "UnityEngine.MeshFilter")?;
    let fid = bind::core::add_component(&e, &mut vm, go, &filter)?;
    let renderer = e.managed_type(&vm, "UnityEngine.MeshRenderer")?;
    bind::core::add_component(&e, &mut vm, go, &renderer)?;
    let mesh = e.managed_type(&vm, "UnityEngine.Mesh")?;
    let mesh_obj = vm.new_object(&mesh)?;
    let mid = bind::material::new_asset(&e, &mut vm, mesh_obj, 43, "Grass", Default::default())?;
    e.gfx()?.store_mesh(
        mid,
        crate::native::gfx::MeshData {
            positions: vec![
                Vec3::new(-1., 0., -1.),
                Vec3::new(1., 0., 1.),
                Vec3::new(0., 2., 0.),
            ],
            bounds: (Vec3::Y, Vec3::ONE),
            ..Default::default()
        },
    );
    props::set_object(&e, fid, "m_Mesh", &Value::Object(mesh_obj))?;
    let proto = e.managed_type(&vm, "UnityEngine.DetailPrototype")?;
    let p = vm.new_object(&proto)?;
    let _pin = vm.root(p)?;
    vm.set_field(p, "m_Prototype", e.world()?.wrapper(go)?)?;
    for (name, n) in [
        ("m_UsePrototypeMesh", 1),
        ("m_UseInstancing", 1),
        ("m_NoiseSeed", 10),
    ] {
        vm.set_field(p, name, I(n))?;
    }
    for (name, n) in [
        ("m_MinWidth", 2.),
        ("m_MaxWidth", 2.),
        ("m_MinHeight", 3.),
        ("m_MaxHeight", 3.),
    ] {
        vm.set_field(p, name, Value::F32(n))?;
    }
    let apply = |vm: &mut Runtime, scaled| -> R<()> {
        if !old {
            vm.set_field(p, "m_UseDensityScaling", I(scaled))?;
        }
        let a = vm.new_array(proto.clone(), vec![Value::Object(p)])?;
        call(vm, "set_detailPrototypes", &[Value::Object(a)])?;
        Ok(())
    };
    apply(&mut vm, 1)?;
    update(&e, id, |d| {
        d.width = 2;
        d.height = 2;
        d.scale = Vec3::new(16., 8., 16.);
        d.heights = vec![0.25; 4];
    })?;
    let item = e.managed_type(&vm, TRANSFORM)?;
    let read = |vm: &mut Runtime, x, density| -> R<Vec<f32>> {
        let result = call(
            vm,
            METHOD,
            &[I(x), I(1), I(0), Value::F32(density), arg.clone()],
        )?
        .unwrap();
        let bytes = vm.native_array_image(&result, &item)?.1;
        Ok(bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect())
    };
    assert!(read(&mut vm, 0, 0.)?.is_empty());
    assert_eq!(vm.read_byref(&output)?, blank);
    // x=7, z=0 in patch (0,1): seed=10+7+1013=1030. Test both
    // successive RNG triples and the R2/legacy position difference.
    let full = read(&mut vm, 0, 1.)?;
    assert_eq!(full.len(), 12);
    let positions = if old {
        [(7.686779, 8.687155), (7.181649, 8.946911)]
    } else {
        [(7.5336914, 8.575134), (7.288574, 8.1449585)]
    };
    for (i, ((x, z), yaw)) in positions.into_iter().zip([2.9981525, 3.202437]).enumerate() {
        for (j, n) in [x, 2., z, 2., 3., yaw].into_iter().enumerate() {
            assert!((full[6 * i + j] - n).abs() < 0.0001, "{version}: {full:?}");
        }
    }
    let b = vm.read_byref(&output)?;
    let v = bind::extras::get_field(&vm, &b, "m_Center")?;
    let center = e.layouts.vec3(&mut vm, &v)?;
    let v = bind::extras::get_field(&vm, &b, "m_Extents")?;
    let extents = e.layouts.vec3(&mut vm, &v)?;
    assert_eq!((center.y, extents.y), (5., 3.));
    assert!(extents.x > 2. && extents.z > 2.);
    assert_eq!(read(&mut vm, 0, 0.5)?.len(), 6);
    assert_eq!(read(&mut vm, 1, 0.5)?.len(), 12);
    // Independent evaluation of the four gradient corners at the
    // known positions above. Width and height share one noise sample.
    vm.set_field(p, "m_MaxWidth", Value::F32(4.))?;
    vm.set_field(p, "m_MaxHeight", Value::F32(7.))?;
    vm.set_field(p, "m_NoiseSpread", Value::F32(0.5))?;
    apply(&mut vm, 1)?;
    let varied = read(&mut vm, 0, 1.)?;
    let sizes = if old {
        [(2.5814376, 4.162875), (2.512581, 4.025162)]
    } else {
        [(2.5719895, 4.143979), (2.589, 4.178)]
    };
    for (i, (w, h)) in sizes.into_iter().enumerate() {
        assert_eq!(&varied[6 * i..6 * i + 3], &full[6 * i..6 * i + 3]);
        assert!((varied[6 * i + 3] - w).abs() < 0.0001);
        assert!((varied[6 * i + 4] - h).abs() < 0.0001);
    }
    vm.set_field(p, "m_MaxWidth", Value::F32(2.))?;
    vm.set_field(p, "m_MaxHeight", Value::F32(3.))?;
    vm.set_field(p, "m_NoiseSpread", Value::F32(0.))?;
    if !old {
        apply(&mut vm, 0)?;
        assert_eq!(read(&mut vm, 0, 0.)?, full);
        vm.set_field(p, "m_Density", Value::F32(4.))?;
        apply(&mut vm, 1)?;
        call(&mut vm, "SetDetailScatterMode", &[I(0)])?;
        // 1x1 cell, unit coverage rate. Two spatial draws yield one
        // candidate, then the next draw 0.47717 rejects (128/255)^2.
        for (byte, accept) in [(128, false), (255, true)] {
            let map = vm.new_md_array(
                crysirror_dotnet::clr::TypeHandle::builtin(8),
                &[1, 1],
                vec![I(byte)],
            )?;
            call(
                &mut vm,
                "SetDetailLayer",
                &[I(7), I(8), I(0), Value::Object(map)],
            )?;
            let placed = read(&mut vm, 0, 1.)?;
            if accept {
                assert_eq!(placed.len(), 6);
                assert!((placed[5] - 3.202437).abs() < 0.0001);
            } else {
                assert!(placed.is_empty());
            }
        }
    }
    // Setters retain a deep copy. Apply the restored dimensions on the
    // legacy path too, which does not run the Coverage-mode probe.
    apply(&mut vm, 1)?;
    // Drive the real public wrappers on a 33x33 grid. The same first
    // candidate falls in cell (15,17) in both distributions.
    if !old {
        call(&mut vm, "SetDetailScatterMode", &[I(1)])?;
        call(
            &mut vm,
            "SetDetailLayer",
            &[I(7), I(8), I(0), Value::Object(layer)],
        )?;
    }
    update(&e, id, |d| {
        d.width = 33;
        d.height = 33;
        d.scale = Vec3::new(0.5, 32766. / 2048., 0.5);
        d.heights = vec![0.; 33 * 33];
    })?;
    let heights = vm.new_md_array(
        crysirror_dotnet::clr::TypeHandle::builtin(12),
        &[33, 33],
        (0..33 * 33)
            .map(|i| Value::F32(((i % 33) * 1024).min(32766) as f32 / 32766.))
            .collect(),
    )?;
    call(&mut vm, "SetHeights", &[I(0), I(0), Value::Object(heights)])?;
    let uphill = read(&mut vm, 0, 1.)?;
    assert_eq!(uphill.len(), 12);
    assert!((uphill[1] - uphill[0]).abs() < 1e-5);
    assert!((uphill[7] - uphill[6]).abs() < 1e-5);
    let n = call(
        &mut vm,
        "GetInterpolatedNormal",
        &[Value::F32(0.45), Value::F32(0.55)],
    )?
    .unwrap();
    assert!((e.layouts.vec3(&mut vm, &n)? - Vec3::new(-1., 1., 0.).normalize()).length() < 1e-5);
    let set_hole = |vm: &mut Runtime, x, hole: bool| -> R<()> {
        let a = bool_2d(vm, 1, 1, vec![!hole])?;
        call(vm, "SetHoles", &[I(x), I(17), a])?;
        assert_eq!(
            call(vm, "IsHole", &[I(x), I(17)])?,
            Some(I(i32::from(hole)))
        );
        Ok(())
    };
    set_hole(&mut vm, 15, true)?;
    assert_eq!(read(&mut vm, 0, 1.)?, uphill[6..]);
    assert!(read(&mut vm, 0, 0.5)?.is_empty());
    assert_eq!(vm.read_byref(&output)?, blank);
    set_hole(&mut vm, 15, false)?;
    set_hole(&mut vm, 16, true)?;
    assert_eq!(read(&mut vm, 0, 1.)?, uphill);
    // Padding 0.25 * sqrt(2) * 2 covers the neighbor for only the first.
    vm.set_field(p, "m_HoleEdgePadding", Value::F32(0.25))?;
    apply(&mut vm, 1)?;
    assert_eq!(read(&mut vm, 0, 1.)?, uphill[6..]);
    set_hole(&mut vm, 16, false)?;
    if !old {
        for fraction in [0.5, 1.] {
            vm.set_field(p, "m_AlignToGround", Value::F32(fraction))?;
            apply(&mut vm, 1)?;
            let tilted = read(&mut vm, 0, 0.5)?;
            let angle = std::f32::consts::FRAC_PI_4 * fraction;
            let expected_yaw = (angle.cos() * uphill[5].cos()).acos();
            assert!((tilted[5] - expected_yaw).abs() < 1e-4);
            let b = vm.read_byref(&output)?;
            let c = bind::extras::get_field(&vm, &b, "m_Center")?;
            let center = e.layouts.vec3(&mut vm, &c)?;
            let expected = Vec3::new(
                uphill[0] - angle.sin() * 3.,
                uphill[1] + angle.cos() * 3.,
                uphill[2],
            );
            assert!((center - expected).length() < 1e-4);
        }
    }
    // Second TerrainData with serialized byte planes, no managed
    // overrides. Keep the slot order deliberately different from IDs.
    use managed::{Fields, Value as Field};
    let raw = vm.new_object(&td)?;
    let source = Fields(vec![
        (
            "prototype".into(),
            Field::PPtr(crate::PPtr {
                file_id: props::INSTANCE_FILE,
                path_id: i64::from(go),
            }),
        ),
        ("minWidth".into(), Field::Float(2.)),
        ("maxWidth".into(), Field::Float(2.)),
        ("minHeight".into(), Field::Float(3.)),
        ("maxHeight".into(), Field::Float(3.)),
        ("noiseSeed".into(), Field::Int(0)),
        ("noiseSpread".into(), Field::Float(0.5)),
        ("holeTestRadius".into(), Field::Float(0.)),
        ("useInstancing".into(), Field::Int(1)),
        ("useDensityScaling".into(), Field::Int(1)),
        ("alignToGround".into(), Field::Float(0.)),
        ("positionJitter".into(), Field::Float(0.)),
    ]);
    let mut f = Fields::default();
    props::set_field(&mut f, MODE, Field::Int(1));
    props::set_field(&mut f, "m_DetailDatabase.m_PatchCount", Field::Int(1));
    props::set_field(&mut f, "m_DetailDatabase.m_PatchSamples", Field::Int(8));
    props::set_field(
        &mut f,
        PROTOTYPES,
        Field::Array(vec![Field::Struct(source); 2]),
    );
    let sid = bind::material::new_asset(&e, &mut vm, raw, CLASS_TERRAIN_DATA, "Serialized", f)?;
    let patch_key = "m_DetailDatabase.m_Patches";
    let set_planes = |ids: Vec<u8>, bytes: Vec<u8>| -> R<()> {
        let name = if old { "numberOfObjects" } else { "coverage" };
        let record = Fields(vec![
            ("layerIndices".into(), Field::Bytes(ids)),
            (name.into(), Field::Bytes(bytes)),
        ]);
        props::update_fields(&e, sid, |f| {
            props::set_field(f, patch_key, Field::Array(vec![Field::Struct(record)]))
        })
    };
    let method = vm.find_method(td.assembly, TD, METHOD, 5)?;
    let raw_read = |vm: &mut Runtime, layer| -> R<Vec<u8>> {
        let arr = vm
            .invoke(
                method.clone(),
                &[
                    Value::Object(raw),
                    I(0),
                    I(0),
                    I(layer),
                    Value::F32(1.),
                    arg.clone(),
                ],
            )?
            .unwrap();
        Ok(vm.native_array_image(&arr, &item)?.1.into_owned())
    };
    let mut data = vec![0; 128];
    data[0] = 1;
    data[64] = 2;
    set_planes(vec![1, 0], data.clone())?;
    let first = raw_read(&mut vm, 1)?;
    let second = raw_read(&mut vm, 0)?;
    assert_eq!((first.len(), second.len()), (24, 48));
    assert_ne!(&first[..], &second[..24]);
    let before = props::component_fields(&e, sid)?.0;
    assert!(raw_read(&mut vm, 2)?.is_empty());
    assert_eq!(vm.read_byref(&output)?, blank);
    assert_eq!(props::component_fields(&e, sid)?.0, before);
    set_planes(vec![0, 1], data.clone())?;
    assert_eq!(raw_read(&mut vm, 0)?, first);
    assert_eq!(raw_read(&mut vm, 1)?, second);
    let original = vm.read_byref(&output)?;
    data.pop();
    set_planes(vec![0, 1], data)?;
    let before = props::component_fields(&e, sid)?.0;
    assert!(raw_read(&mut vm, 1).is_err());
    assert_eq!(vm.read_byref(&output)?, original);
    assert_eq!(props::component_fields(&e, sid)?.0, before);
    Ok(())
}
