// SPDX-License-Identifier: MPL-2.0
//! Unity 6000.5+ Sprite blend shapes. The ABI is sparse and index-first,
//! unlike Mesh.AddBlendShapeFrame and the serialized BlendShapeData layout.
use super::{Engine, R, Runtime, Shared, Value, f32_arg, host, props};
use crate::{
    managed::{Fields, Value as Field},
    native::bind::{binding_spans::Allocator, managed_utf16, props::mono6},
    unity6::{BlendDelta, BlendShape, blend_shapes},
};
use crysirror_dotnet::clr::{Error, metadata::TypeSig, runtime::MethodKey};

const OWNER: &str = "UnityEngine.Sprite";
const STRIDE: usize = 40;
const PATH: &str = "m_RD.m_BlendShapes";

fn invalid(message: impl Into<String>) -> Error {
    Error::Managed {
        type_name: "System.ArgumentException".into(),
        message: message.into(),
        stack_trace: Vec::new(),
    }
}

pub(super) fn read(e: &Engine, id: i32) -> R<Vec<BlendShape>> {
    props::with_fields(e, id, |f, _| {
        f.fields("m_RD")
            .and_then(|rd| rd.fields("m_BlendShapes"))
            .map(blend_shapes)
            .transpose()
            .map(|shapes| shapes.unwrap_or_default())
            .map_err(|err| host(format!("sprite blend shape data: {err}")))
    })?
}

fn vector(xyz: [f32; 3]) -> Field {
    Field::Struct(Fields(
        ["x", "y", "z"]
            .into_iter()
            .zip(xyz)
            .map(|(key, x)| (key.to_owned(), Field::Float(x.into())))
            .collect(),
    ))
}

fn serialize(shapes: &[BlendShape]) -> Field {
    let mut channels = Vec::new();
    let mut vertices = Vec::new();
    let mut frames = Vec::new();
    let mut weights = Vec::new();
    for shape in shapes {
        channels.push(Field::Struct(Fields(vec![
            ("name".into(), Field::String(shape.name.clone())),
            (
                "nameHash".into(),
                Field::Int(crate::animator::crc32(&shape.name).into()),
            ),
            ("frameIndex".into(), Field::Int(frames.len() as i64)),
            ("frameCount".into(), Field::Int(shape.frames.len() as i64)),
        ])));
        for (weight, deltas) in &shape.frames {
            weights.push(*weight);
            frames.push(Field::Struct(Fields(vec![
                ("firstVertex".into(), Field::Int(vertices.len() as i64)),
                ("vertexCount".into(), Field::Int(deltas.len() as i64)),
                (
                    "hasNormals".into(),
                    Field::Bool(deltas.iter().any(|d| d.normal != [0.; 3])),
                ),
                (
                    "hasTangents".into(),
                    Field::Bool(deltas.iter().any(|d| d.tangent != [0.; 3])),
                ),
            ])));
            for d in deltas {
                vertices.push(Field::Struct(Fields(vec![
                    ("vertex".into(), vector(d.position)),
                    ("normal".into(), vector(d.normal)),
                    ("tangent".into(), vector(d.tangent)),
                    ("index".into(), Field::Int(d.index.into())),
                ])));
            }
        }
    }
    Field::Struct(Fields(vec![
        ("vertices".into(), Field::Array(vertices)),
        ("shapes".into(), Field::Array(frames)),
        ("channels".into(), Field::Array(channels)),
        ("fullWeights".into(), Field::Floats(weights)),
    ]))
}

fn decode(vm: &mut Runtime, ptr: usize, count: i32) -> R<Vec<BlendDelta>> {
    if count <= 0 || ptr == 0 {
        return Err(invalid("Expected a nonempty vertex buffer"));
    }
    let size = (count as usize)
        .checked_mul(STRIDE)
        .ok_or_else(|| invalid("vertex count overflow"))?;
    vm.check_owned_guest_range(ptr, size)?;
    let data = vm.read_native(ptr, size)?;
    Ok(data
        .chunks_exact(STRIDE)
        .map(|row| {
            let vector = |a: usize| {
                std::array::from_fn(|i| {
                    let start = a + i * 4;
                    f32::from_le_bytes(row[start..start + 4].try_into().unwrap())
                })
            };
            BlendDelta {
                index: u32::from_le_bytes(row[..4].try_into().unwrap()),
                position: vector(4),
                normal: vector(16),
                tangent: vector(28),
            }
        })
        .collect())
}

fn encode(rows: &[BlendDelta]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(rows.len() * STRIDE);
    for row in rows {
        bytes.extend(row.index.to_le_bytes());
        for xyz in [row.position, row.normal, row.tangent] {
            for value in xyz {
                bytes.extend(value.to_le_bytes());
            }
        }
    }
    bytes
}

// Linux x64 6000.7.0f1 0x2c9fb86, 0x2c9fce0 and 0x2c9fd16.
// Append only to the last channel. Frame numbers are local to that channel.
fn append(
    shapes: &mut [BlendShape],
    index: usize,
    weight: f32,
    vertices: usize,
    rows: Vec<BlendDelta>,
) -> R<i32> {
    if index.checked_add(1) != Some(shapes.len()) {
        return Err(invalid("Can only add frames to the last channel."));
    }
    if rows.iter().any(|v| v.index as usize >= vertices) {
        return Err(invalid("Vertex index out of range"));
    }
    let frames = &mut shapes[index].frames;
    if frames.last().is_some_and(|(prev, _)| *prev >= weight) {
        return Err(invalid(
            "Frame weight must be greater than previous frame weight",
        ));
    }
    let result = frames.len() as i32;
    frames.push((weight, rows));
    Ok(result)
}

fn vertices(e: &Engine, vm: &mut Runtime, id: i32) -> R<usize> {
    if let Some(c) = e.gfx()?.sprites.data.get(&id) {
        return Ok(c.vertices());
    }
    if let Some(n) = props::with_fields(e, id, |f, _| {
        if let Some(p) = f.floats("crysirror:geometry") {
            return Some(p.len() / 2);
        }
        f.fields("m_RD")?
            .fields("m_VertexData")?
            .int("m_VertexCount")
            .and_then(|n| usize::try_from(n).ok())
    })? {
        return Ok(n);
    }
    super::initial(e, vm, id)?;
    Ok(e.gfx()?.sprites.data[&id].vertices())
}

pub(in crate::native::bind) fn install(vm: &mut Runtime, e: &Shared, allocator: &Allocator) {
    let Some(asm) = vm.assemblies().find_map(|(i, a)| {
        (a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id))
            .then_some(i)
    }) else {
        return;
    };
    super::renderer_blend::install(vm, e, asm);
    let Ok(sprite) = vm.find_type(asm, OWNER) else {
        return;
    };
    let Some(sig) = vm
        .find_method(asm, OWNER, "AddBlendShapeInternal_Injected", 2)
        .and_then(|m| vm.assembly(asm)?.method(m.token))
        .ok()
        .and_then(|d| d.signature.params.get(1))
        .cloned()
    else {
        return;
    };
    let Some((span_sig, span)) = managed_utf16::parameter(vm, asm, &sig) else {
        return;
    };
    use TypeSig::{I, I4, R4, Void};
    for (name, params, result) in [
        ("get_blendShapeCount_Injected", vec![I], I4),
        ("ClearBlendShapes_Injected", vec![I], Void),
        (
            "GetBlendShapeName_Injected",
            vec![I, I4, span_sig.clone()],
            Void,
        ),
        (
            "GetBlendShapeIndexInternal_Injected",
            vec![I, span_sig.clone()],
            I4,
        ),
        ("AddBlendShapeInternal_Injected", vec![I, span_sig], I4),
        ("GetBlendShapeFrameCount_Injected", vec![I, I4], I4),
        (
            "GetBlendShapeFrameVertexCount_Injected",
            vec![I, I4, I4],
            I4,
        ),
        ("GetBlendShapeFrameWeight_Injected", vec![I, I4, I4], R4),
        (
            "AddBlendShapeFrame_Internal_Injected",
            vec![I, I4, R4, I, I4],
            I4,
        ),
        (
            "GetBlendShapeFrame_Internal_Injected",
            vec![I, I4, I4, I, I4],
            Void,
        ),
        (
            "UpdateBlendShapeFrame_Internal_Injected",
            vec![I, I4, I4, I, I4],
            Void,
        ),
    ] {
        if vm.has_any_binding(OWNER, name, params.len(), true)
            || !vm
                .find_method(asm, OWNER, name, params.len())
                .and_then(|m| vm.assembly(asm)?.method(m.token))
                .is_ok_and(|d| d.owner == sprite.token && mono6::matches_call(d, &params, &result))
        {
            continue;
        }
        let keys: Vec<_> = params
            .iter()
            .map(|p| match p {
                I => "System.IntPtr",
                I4 => "System.Int32",
                R4 => "System.Single",
                TypeSig::ByRef(_) => "UnityEngine.Bindings.ManagedSpanWrapper&",
                _ => unreachable!(),
            })
            .collect();
        let (e, sprite, span, allocator) =
            (e.clone(), sprite.clone(), span.clone(), allocator.clone());
        vm.bind(MethodKey::new(OWNER, name, &keys, true), move |vm, a| {
            let receiver = mono6::asset_receiver(&e, vm, &sprite, 213, &a[0])?;
            let id = e.world()?.id(&receiver)?;
            let mut shapes = read(&e, id)?;
            let answer = match name {
                "get_blendShapeCount_Injected" => return Ok(Some(Value::I32(shapes.len() as i32))),
                "ClearBlendShapes_Injected" => {
                    shapes.clear();
                    None
                }
                "GetBlendShapeIndexInternal_Injected" | "AddBlendShapeInternal_Injected" => {
                    let text = managed_utf16::read(vm, &a[1], &span, 1 << 20)?
                        .ok_or_else(|| invalid("shapeName"))?;
                    let found = shapes.iter().position(|s| s.name == text);
                    if name.starts_with("Get") {
                        return Ok(Some(Value::I32(found.map_or(-1, |i| i as i32))));
                    }
                    if found.is_some() {
                        return Err(invalid(format!("Blend shape '{text}' already exists")));
                    }
                    let index = shapes.len();
                    shapes.push(BlendShape {
                        name: text,
                        frames: Vec::new(),
                    });
                    Some(Value::I32(index as i32))
                }
                "AddBlendShapeFrame_Internal_Injected" => {
                    let rows = decode(vm, a[3].as_native_int()? as usize, a[4].as_i32()?)?;
                    Some(Value::I32(append(
                        &mut shapes,
                        a[1].as_i32()? as usize,
                        f32_arg(&a[2])?,
                        vertices(&e, vm, id)?,
                        rows,
                    )?))
                }
                _ => {
                    let shape = shapes
                        .get_mut(a[1].as_i32()? as usize)
                        .ok_or_else(|| invalid("Shape index out of range"))?;
                    if name == "GetBlendShapeName_Injected" {
                        managed_utf16::typed_referenced_value(vm, &a[2], &span)?;
                        allocator.write_string(vm, &a[2], &shape.name)?;
                        return Ok(None);
                    }
                    if name == "GetBlendShapeFrameCount_Injected" {
                        return Ok(Some(Value::I32(shape.frames.len() as i32)));
                    }
                    let (weight, rows) = shape
                        .frames
                        .get_mut(a[2].as_i32()? as usize)
                        .ok_or_else(|| invalid("Frame index out of range"))?;
                    match name {
                        "GetBlendShapeFrameWeight_Injected" => {
                            return Ok(Some(Value::F32(*weight)));
                        }
                        "GetBlendShapeFrameVertexCount_Injected" => {
                            return Ok(Some(Value::I32(rows.len() as i32)));
                        }
                        "GetBlendShapeFrame_Internal_Injected"
                        | "UpdateBlendShapeFrame_Internal_Injected" => {
                            let ptr = a[3].as_native_int()? as usize;
                            let n = a[4].as_i32()?;
                            if n as usize != rows.len() {
                                return Err(invalid(
                                    "Array size does not match frame vertex count",
                                ));
                            }
                            if name.starts_with("Get") {
                                vm.check_owned_guest_range(ptr, rows.len() * STRIDE)?;
                                vm.write_native(ptr, &encode(rows))?;
                                return Ok(None);
                            }
                            *rows = decode(vm, ptr, n)?;
                            None
                        }
                        _ => unreachable!(),
                    }
                }
            };
            props::update_fields(&e, id, |fields| {
                props::set_field(fields, PATH, serialize(&shapes))
            })?;
            Ok(answer)
        });
    }
}

#[test]
fn sparse_frame_storage_and_channel_rules() {
    let mut channels: Vec<_> = ["first", "second"]
        .map(|name| BlendShape {
            name: name.to_owned(),
            frames: vec![],
        })
        .into();
    let rows = vec![BlendDelta {
        index: 2,
        position: [0.5, -1., -0.],
        normal: [1., 2., 3.],
        tangent: [4., 5., 6.],
    }];
    assert!(append(&mut channels, 0, 1., 3, rows.clone()).is_err());
    assert!(append(&mut channels, usize::MAX, 1., 3, rows.clone()).is_err());
    assert!(append(&mut channels, 1, 1., 2, rows.clone()).is_err());
    assert_eq!(append(&mut channels, 1, -10., 3, rows.clone()).unwrap(), 0);
    assert!(append(&mut channels, 1, -10., 3, rows.clone()).is_err());
    assert!(append(&mut channels, 1, -20., 3, rows.clone()).is_err());
    assert_eq!(append(&mut channels, 1, 20., 3, rows.clone()).unwrap(), 1);
    let Field::Struct(stored) = serialize(&channels) else {
        unreachable!()
    };
    assert_eq!(blend_shapes(&stored).unwrap(), channels);
    assert_eq!(&encode(&rows)[..4], &2u32.to_le_bytes());
}

#[test]
#[ignore = "requires original 6000.5+ CoreModule and ScriptingModule"]
fn original_sprite_blend_frames() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{env, fs, path::PathBuf};
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib.dll",
        "netstandard.dll",
        "UnityEngine.ScriptingModule.dll",
    ] {
        let file = dir.join(name);
        if file.is_file() {
            vm.load_assembly(&fs::read(file)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let ty = vm.find_type(asm, OWNER)?;
    let o = vm.new_object(&ty)?;
    let id = bind::material::new_asset(&e, &mut vm, o, 213, OWNER, Default::default())?;
    props::update_fields(&e, id, |f| {
        props::set_field(f, "m_RD.m_VertexData.m_VertexCount", Field::Int(4))
    })?;
    let sprite = e.world()?.wrapper(id)?;
    let call = |vm: &mut Runtime, name: &str, args: &[Value]| {
        let m = vm.find_method(asm, OWNER, name, args.len())?;
        let mut params = vec![sprite.clone()];
        params.extend_from_slice(args);
        vm.invoke(m, &params)
    };
    let label = Value::Object(vm.string("テスト")?);
    let key = std::slice::from_ref(&label);
    let zero = Value::I32(0);
    assert_eq!(
        call(&mut vm, "get_blendShapeCount", &[])?,
        Some(zero.clone())
    );
    assert_eq!(
        call(&mut vm, "GetBlendShapeIndex", key)?,
        Some(Value::I32(-1))
    );
    assert_eq!(call(&mut vm, "AddBlendShape", key)?, Some(zero.clone()));
    assert!(call(&mut vm, "AddBlendShape", key).is_err());
    assert_eq!(
        call(&mut vm, "GetBlendShapeIndex", key)?,
        Some(zero.clone())
    );
    let name = call(&mut vm, "GetBlendShapeName", &[zero.clone()])?.unwrap();
    assert_eq!(crate::native::text(&vm, &name)?, "テスト");
    let ptr = vm.allocate_domain_storage(80, 16)?;
    let row: Vec<_> = std::iter::once(3u32)
        .chain((1..=9).map(|i| (i as f32).to_bits()))
        .flat_map(u32::to_le_bytes)
        .collect();
    vm.write_native(ptr, &row)?;
    let mut args = [
        zero.clone(),
        Value::F32(25.),
        Value::NativeInt(ptr as isize),
        Value::I32(1),
    ];
    assert_eq!(
        call(&mut vm, "AddBlendShapeFrame_Internal", &args)?,
        Some(zero.clone())
    );
    assert!(call(&mut vm, "AddBlendShapeFrame_Internal", &args).is_err());
    assert_eq!(
        call(&mut vm, "GetBlendShapeFrameCount", &args[..1])?,
        Some(Value::I32(1))
    );
    args[1] = zero.clone();
    assert_eq!(
        call(&mut vm, "GetBlendShapeFrameVertexCount", &args[..2])?,
        Some(Value::I32(1))
    );
    assert_eq!(
        call(&mut vm, "GetBlendShapeFrameWeight", &args[..2])?,
        Some(Value::F32(25.))
    );
    args[2] = Value::NativeInt((ptr + 40) as isize);
    call(&mut vm, "GetBlendShapeFrame_Internal", &args)?;
    assert_eq!(vm.read_native(ptr + 40, 40)?, row);
    vm.write_native(ptr + 44, &(-5.5f32).to_le_bytes())?;
    call(&mut vm, "UpdateBlendShapeFrame_Internal", &args)?;
    args[2] = Value::NativeInt(ptr as isize);
    call(&mut vm, "GetBlendShapeFrame_Internal", &args)?;
    assert_eq!(vm.read_native(ptr + 4, 4)?, (-5.5f32).to_le_bytes());
    args[3] = Value::I32(2);
    assert!(call(&mut vm, "GetBlendShapeFrame_Internal", &args).is_err());
    assert!(call(&mut vm, "UpdateBlendShapeFrame_Internal", &args).is_err());
    let scene = e.world()?.new_scene("Morph", "Morph.unity", 0);
    e.world()?.active_scene = scene;
    // Supply the built-in material normally provided by unity_builtin_extra.
    let mat_ty = vm.find_type(asm, "UnityEngine.Material")?;
    let mat_object = vm.new_object(&mat_ty)?;
    let mat_id = bind::material::new_asset(
        &e,
        &mut vm,
        mat_object,
        21,
        "Sprites-Default",
        Fields::default(),
    )?;
    e.gfx()?.materials.insert(mat_id, Default::default());
    let renderer = "UnityEngine.SpriteRenderer";
    let ty = vm.find_type(asm, renderer)?;
    let go = bind::core::create_game_object(&e, &mut vm, None, "Morph", false)?;
    let rid = bind::core::add_component(&e, &mut vm, go, &ty)?;
    let obj = e.world()?.wrapper(rid)?;
    let invoke = |vm: &mut Runtime, name: &str, tail: &[Value]| {
        let m = vm.find_method(asm, renderer, name, tail.len())?;
        let mut a = vec![obj.clone()];
        a.extend_from_slice(tail);
        vm.invoke(m, &a)
    };
    let count = "GetBlendShapeChannelCount";
    let get = "GetBlendShapeWeight";
    let set = "SetBlendShapeWeight";
    assert_eq!(invoke(&mut vm, count, &[])?, Some(zero.clone()));
    props::set_object(&e, rid, "m_Sprite", &sprite)?;
    assert_eq!(invoke(&mut vm, count, &[])?, Some(Value::I32(1)));
    let mut channels = super::Channels::default();
    channels.set(&mut vm, 0, &[0; 48])?;
    channels.set(&mut vm, super::INDEX, &[0, 0, 1, 0, 3, 0])?;
    e.gfx()?.sprites.data.insert(id, channels);
    for index in [-1, 1] {
        invoke(&mut vm, set, &[Value::I32(index), Value::F32(87.)])?;
        assert_eq!(
            invoke(&mut vm, get, &[Value::I32(index)])?,
            Some(Value::F32(0.))
        );
    }
    assert_eq!(invoke(&mut vm, get, &[zero.clone()])?, Some(Value::F32(0.)));
    for w in [12.5, -25., 50., 0.] {
        invoke(&mut vm, set, &[zero.clone(), Value::F32(w)])?;
        assert_eq!(invoke(&mut vm, get, &[zero.clone()])?, Some(Value::F32(w)));
        let geometry = super::geometry(&e, &mut vm, id, rid)?.unwrap();
        assert_eq!(geometry.triangles, vec![[0, 1, 3]]);
        assert_eq!(geometry.vertices[0].0, glam::Vec3::ZERO);
        assert_eq!(
            geometry.vertices[3].0,
            glam::Vec3::new(-5.5, 2., 3.) * (w / 25.)
        );
    }
    invoke(&mut vm, set, &[zero.clone(), Value::F32(10.)])?;
    call(&mut vm, "ClearBlendShapes", &[])?;
    assert_eq!(invoke(&mut vm, count, &[])?, Some(zero.clone()));
    assert_eq!(invoke(&mut vm, get, &[zero.clone()])?, Some(Value::F32(0.)));
    assert_eq!(call(&mut vm, "get_blendShapeCount", &[])?, Some(zero));
    vm.release_domain_storage(ptr)?;
    Ok(())
}
