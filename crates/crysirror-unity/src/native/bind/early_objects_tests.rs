// SPDX-License-Identifier: MPL-2.0
//! Public object calls of an original Unity 1.x-5.x framework, run through
//! its own IL. Expected values come from the operation itself (vector and
//! rotation identities), never from the handlers.
use super::core::{add_component, create_game_object};
use crate::native::{Shared, session};
use anyhow::{Context, ensure};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig};
use glam::{EulerRot, Quat, Vec3};
use std::{env, fs, path::PathBuf};

const T: &str = "UnityEngine.Transform";
const GO: &str = "UnityEngine.GameObject";
const O: &str = "UnityEngine.Object";
const Q: &str = "UnityEngine.Quaternion";
const CAM: &str = "UnityEngine.Camera";
const RB: &str = "UnityEngine.Rigidbody";

struct Rig {
    vm: Runtime,
    e: Shared,
    id: usize,
    version: String,
}

impl Rig {
    fn open() -> anyhow::Result<Self> {
        Self::with_storage(None)
    }

    fn with_storage(storage:Option<std::sync::Arc<dyn crysirror_core::service::ClientStorage>>) -> anyhow::Result<Self> {
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        // The 2.0-2.5 mscorlib carries a public key without the PublicKey
        // flag, which the loader refuses; UnityEngine runs without it.
        let refused = ["2.0.", "2.1.", "2.5."].iter().any(|v| version.starts_with(v));
        if !refused && let Ok(corlib) = fs::read(dir.join("mscorlib.dll")) {
            let id = vm.load_assembly(&corlib)?;
            if matches!(version.as_str(), "3.0.0f5" | "3.1.0f4") {
                vm.select_core_library_types(id, &[])?;
            }
        }
        let id = vm.load_assembly(&fs::read(dir.join("UnityEngine.dll"))?)?;
        let mut e = session::empty_engine_for_target(&version, [800, 600], version.starts_with("5.").then_some(19));
        if let Some(storage)=storage {
            std::sync::Arc::get_mut(&mut e).context("isolated engine")?.storage=storage;
        }
        let scene = e.world()?.new_scene("Early", "Early.unity", 0);
        e.world()?.active_scene = scene;
        // Unity's default fixed step; a session reads it from the TimeManager.
        e.clock.lock().unwrap().fixed_delta = 0.02;
        ensure!(e.clock()?.fixed_delta == 0.02, "test clock was not installed");
        super::install(&mut vm, &e);
        Ok(Self { vm, e, id, version })
    }

    /// Call the overload whose parameters are exactly `params` (short names).
    fn call(&mut self, owner: &str, name: &str, params: &[&str], args: &[Value]) -> anyhow::Result<Option<Value>> {
        let ty = self.vm.find_type(self.id, owner)?;
        let asm = self.vm.assembly(self.id)?;
        let is_static = args.len() == params.len();
        let mut found = Vec::new();
        for m in asm.type_def(ty.token)?.methods.iter().filter_map(|t| asm.method(*t).ok()) {
            if m.name != name || m.signature.has_this == is_static || m.signature.params.len() != params.len() {
                continue;
            }
            let same = m.signature.params.iter().zip(params).all(|(p, want)| match p {
                TypeSig::R4 => *want == "float",
                TypeSig::R8 => *want == "double",
                TypeSig::I4 => *want == "int",
                TypeSig::I8 => *want == "long",
                TypeSig::U4 => *want == "uint",
                TypeSig::SzArray(t) if **t == TypeSig::U1 => *want == "byte[]",
                TypeSig::SzArray(t) if **t == TypeSig::I4 => *want == "int[]",
                TypeSig::Bool => *want == "bool",
                TypeSig::String => *want == "string",
                TypeSig::Class(t) | TypeSig::ValueType(t) => asm.type_name(*t).is_ok_and(|n| n.rsplit('.').next() == Some(*want)),
                _ => false,
            });
            if same {
                found.push(m.token);
            }
        }
        ensure!(found.len() == 1, "{owner}.{name}({params:?}): {} matches", found.len());
        self.vm
            .invoke(crysirror_dotnet::clr::MethodHandle::new(self.id, found[0]), args)
            .with_context(|| format!("{} {owner}.{name}", self.version))
    }

    fn get(&mut self, owner: &str, name: &str, this: &Value) -> anyhow::Result<Value> {
        self.call(owner, &format!("get_{name}"), &[], std::slice::from_ref(this))?.context("getter returned void")
    }

    fn v3(&mut self, v: Vec3) -> anyhow::Result<Value> {
        Ok(self.e.layouts.new_vec3(&mut self.vm, v)?)
    }

    fn near(&mut self, value: &Value, want: Vec3, what: &str) -> anyhow::Result<()> {
        let got = self.e.layouts.vec3(&mut self.vm, value)?;
        ensure!((got - want).length() < 2e-3, "{}: {what}: {got} is not {want}", self.version);
        Ok(())
    }

    fn component(&mut self, go: i32, ty: &str) -> anyhow::Result<Value> {
        let ty: TypeHandle = self.vm.find_type(self.id, ty)?;
        let c = add_component(&self.e, &mut self.vm, go, &ty)?;
        Ok(self.e.world()?.wrapper(c)?)
    }

    fn object(&mut self, name: &str) -> anyhow::Result<(i32, Value, Value)> {
        let id = create_game_object(&self.e, &mut self.vm, None, name, false)?;
        let go = self.e.world()?.wrapper(id)?;
        let tr = self.get(GO, "transform", &go)?;
        Ok((id, go, tr))
    }

    fn declares(&self, owner: &str, name: &str, arity: usize) -> bool {
        self.vm.find_method(self.id, owner, name, arity).is_ok()
    }
}

#[test]
#[ignore = "set UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION to an original Unity 1.x-5.x desktop framework"]
fn original_public_objects() -> anyhow::Result<()> {
    let mut r = Rig::open()?;
    rotations(&mut r)?;
    transforms(&mut r)?;
    objects(&mut r)?;
    bodies(&mut r)?;
    cameras(&mut r)
}

fn rotations(r: &mut Rig) -> anyhow::Result<()> {
    if r.declares(Q, "Euler", 3) {
        euler(r)?;
    }
    let axis = r.v3(Vec3::Y)?;
    let q = if r.version == "1.2.2" {
        r.call(Q, "AxisAngle", &["Vector3", "float"], &[axis, Value::F32(std::f32::consts::FRAC_PI_2)])?
    } else {
        r.call(Q, "AngleAxis", &["float", "Vector3"], &[Value::F32(90.0), axis])?
    }.context("axis rotation")?;
    let x = r.v3(Vec3::X)?;
    let turned = r.call(Q, "op_Multiply", &["Quaternion", "Vector3"], &[q, x])?.context("rotate")?;
    r.near(&turned, -Vec3::Z, "90 degrees about y")
}

fn euler(r: &mut Rig) -> anyhow::Result<()> {
    let q = r.call(Q, "Euler", &["float", "float", "float"], &[Value::F32(20.0), Value::F32(50.0), Value::F32(-30.0)])?.context("Euler")?;
    let want = Quat::from_euler(EulerRot::YXZ, 50f32.to_radians(), 20f32.to_radians(), (-30f32).to_radians());
    let got = r.e.layouts.quat(&mut r.vm, &q)?;
    ensure!(got.dot(want).abs() > 0.99999, "{} Euler {got} {want}", r.version);
    let forward = r.v3(Vec3::Z)?;
    let turned = r.call(Q, "op_Multiply", &["Quaternion", "Vector3"], &[q, forward])?.context("rotate")?;
    r.near(&turned, want * Vec3::Z, "rotated forward")
}

fn transforms(r: &mut Rig) -> anyhow::Result<()> {
    let (_, _, parent) = r.object("parent")?;
    let (_, _, child) = r.object("child")?;
    for (tr, p) in [(&parent, Vec3::new(1.0, 2.0, 3.0)), (&child, Vec3::new(0.0, 0.0, 4.0))] {
        let v = r.v3(p)?;
        r.call(T, "set_position", &["Vector3"], &[tr.clone(), v])?;
    }
    r.call(T, "set_parent", &["Transform"], &[child.clone(), parent.clone()])?;
    ensure!(r.get(T, "childCount", &parent)?.as_i32()? == 1, "childCount");
    // Reparenting keeps the world position.
    let world = r.get(T, "position", &child)?;
    r.near(&world, Vec3::new(0.0, 0.0, 4.0), "kept world position")?;
    let local = r.get(T, "localPosition", &child)?;
    r.near(&local, Vec3::new(-1.0, -2.0, 1.0), "local position")?;

    let e = r.v3(Vec3::new(0.0, 90.0, 0.0))?;
    r.call(T, "set_localEulerAngles", &["Vector3"], &[parent.clone(), e])?;
    let world = r.get(T, "position", &child)?;
    r.near(&world, Vec3::new(2.0, 0.0, 4.0), "parent turned")?;
    let angles = r.get(T, "localEulerAngles", &parent)?;
    r.near(&angles, Vec3::new(0.0, 90.0, 0.0), "localEulerAngles")?;

    let p = r.v3(Vec3::Z)?;
    let out = r.call(T, "TransformPoint", &["Vector3"], &[parent.clone(), p])?.context("point")?;
    r.near(&out, Vec3::new(2.0, 2.0, 3.0), "TransformPoint")?;
    let back = r.call(T, "InverseTransformPoint", &["Vector3"], &[parent.clone(), out])?.context("point")?;
    r.near(&back, Vec3::Z, "InverseTransformPoint")?;
    let d = r.v3(Vec3::Z)?;
    let out = r.call(T, "TransformDirection", &["Vector3"], &[parent.clone(), d])?.context("direction")?;
    r.near(&out, Vec3::X, "TransformDirection")?;

    // Looking down +x from the parent's position turns forward to +x.
    let (at, up) = (r.v3(Vec3::new(5.0, 2.0, 3.0))?, r.v3(Vec3::Y)?);
    r.call(T, "LookAt", &["Vector3", "Vector3"], &[parent.clone(), at, up])?;
    let d = r.v3(Vec3::Z)?;
    let out = r.call(T, "TransformDirection", &["Vector3"], &[parent.clone(), d])?.context("direction")?;
    r.near(&out, Vec3::X, "LookAt")?;

    r.call(T, "DetachChildren", &[], &[parent.clone()])?;
    ensure!(r.get(T, "childCount", &parent)?.as_i32()? == 0, "DetachChildren");
    Ok(())
}

fn objects(r: &mut Rig) -> anyhow::Result<()> {
    let (_, a, _) = r.object("first")?;
    let (_, b, _) = r.object("second")?;
    let name = r.get(O, "name", &a)?;
    ensure!(crate::native::text(&r.vm, &name)? == "first", "name");
    let renamed = Value::Object(r.vm.string("renamed")?);
    r.call(O, "set_name", &["string"], &[a.clone(), renamed])?;
    let name = r.get(O, "name", &a)?;
    ensure!(crate::native::text(&r.vm, &name)? == "renamed", "set_name");
    let equal = |r: &mut Rig, x: &Value, y: &Value| -> anyhow::Result<bool> {
        Ok(r.call(O, "op_Equality", &["Object", "Object"], &[x.clone(), y.clone()])?.context("op_Equality")?.as_i32()? != 0)
    };
    ensure!(equal(r, &a, &a)? && !equal(r, &a, &b)?, "{} equality", r.version);
    ensure!(!equal(r, &a, &Value::Null)?, "live object equals null");
    r.call(GO, "set_layer", &["int"], &[a.clone(), Value::I32(9)])?;
    ensure!(r.get(GO, "layer", &a)?.as_i32()? == 9 && r.get(GO, "layer", &b)?.as_i32()? == 0, "layer");
    r.call(O, "DestroyImmediate", &["Object"], &[a.clone()])?;
    ensure!(equal(r, &a, &Value::Null)?, "destroyed object differs from null");
    ensure!(!equal(r, &b, &Value::Null)?, "the other object is unaffected");
    Ok(())
}

fn bodies(r: &mut Rig) -> anyhow::Result<()> {
    let (go, _, _) = r.object("body")?;
    let body = r.component(go, RB)?;
    for (name, value) in [("mass", 2.5), ("drag", 0.25), ("angularDrag", 0.75)] {
        r.call(RB, &format!("set_{name}"), &["float"], &[body.clone(), Value::F32(value)])?;
        ensure!(r.get(RB, name, &body)? == Value::F32(value), "{name}");
    }
    for name in ["useGravity", "isKinematic"] {
        for value in [1, 0] {
            r.call(RB, &format!("set_{name}"), &["bool"], &[body.clone(), Value::I32(value)])?;
            ensure!(r.get(RB, name, &body)?.as_i32()? == value, "{name}");
        }
    }
    let v = r.v3(Vec3::new(1.0, -2.0, 3.0))?;
    r.call(RB, "set_velocity", &["Vector3"], &[body.clone(), v])?;
    let v = r.get(RB, "velocity", &body)?;
    r.near(&v, Vec3::new(1.0, -2.0, 3.0), "velocity")
}

fn cameras(r: &mut Rig) -> anyhow::Result<()> {
    let (go, _, tr) = r.object("camera")?;
    let cam = r.component(go, CAM)?;
    for (name, value) in [("fieldOfView", 90.0), ("nearClipPlane", 0.5), ("farClipPlane", 100.0), ("orthographicSize", 3.0)] {
        r.call(CAM, &format!("set_{name}"), &["float"], &[cam.clone(), Value::F32(value)])?;
        ensure!(r.get(CAM, name, &cam)? == Value::F32(value), "{name}");
    }
    let at = r.v3(Vec3::new(0.0, 0.0, -10.0))?;
    r.call(T, "set_position", &["Vector3"], &[tr, at])?;
    // 800x600 and a 90 degree vertical view: at depth 10 the half height is
    // 10 units, so (3, 5, 0) lies 90 pixels right of and 150 above the centre.
    let p = r.v3(Vec3::new(3.0, 5.0, 0.0))?;
    let screen = r.call(CAM, "WorldToScreenPoint", &["Vector3"], &[cam.clone(), p])?.context("screen")?;
    r.near(&screen, Vec3::new(490.0, 450.0, 10.0), "WorldToScreenPoint")?;
    let world = r.call(CAM, "ScreenToWorldPoint", &["Vector3"], &[cam.clone(), screen])?.context("world")?;
    r.near(&world, Vec3::new(3.0, 5.0, 0.0), "ScreenToWorldPoint")?;
    let flag = ["isOrthoGraphic", "orthographic"].into_iter().find(|n| r.declares(CAM, &format!("set_{n}"), 1)).context("projection flag")?;
    r.call(CAM, &format!("set_{flag}"), &["bool"], &[cam.clone(), Value::I32(1)])?;
    let p = r.v3(Vec3::new(3.0, 0.0, 0.0))?;
    let screen = r.call(CAM, "WorldToScreenPoint", &["Vector3"], &[cam, p])?.context("screen")?;
    r.near(&screen, Vec3::new(700.0, 300.0, 10.0), "orthographic")?;
    Ok(())
}

#[test]
#[ignore = "UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION point to an original 1.x–5.x module"]
fn original_legacy_animation() -> anyhow::Result<()> {
    use crate::managed::{Fields, Value as Field};
    const A: &str = "UnityEngine.Animation";
    let mut r = Rig::open()?;
    let (owner, go, _) = r.object("Actor")?;
    let a = r.component(owner, A)?;
    let id = r.e.world()?.id(&a)?;
    let mut clips = vec![];
    let mut names = vec![];
    for name in ["walk", "idle"] {
        let ty = r.vm.find_type(r.id, "UnityEngine.AnimationClip")?;
        let obj = r.vm.new_object(&ty)?;
        let mut fields = Fields::default();
        if !matches!(r.version.split('.').next(), Some("1" | "2" | "3")) {
            super::props::set_field(&mut fields, "m_Legacy", Field::Bool(true));
        }
        let clip = super::material::new_asset(&r.e, &mut r.vm, obj, 74, name, fields)?;
        clips.push(Field::PPtr(crate::PPtr {
            file_id: super::props::INSTANCE_FILE,
            path_id: clip.into(),
        }));
        names.push(Value::Object(r.vm.string(name)?));
    }
    super::props::update_fields(&r.e, id, |fields| {
        super::props::set_field(fields, "m_Animation", clips[0].clone());
        super::props::set_field(fields, "m_Animations", Field::Array(clips));
    })?;
    let playing = |r: &mut Rig, name: usize| -> anyhow::Result<bool> {
        Ok(r.call(
            A,
            "IsPlaying",
            &["string"],
            &[a.clone(), names[name].clone()],
        )?
        .unwrap()
        .as_i32()?
            != 0)
    };
    let missing = Value::Object(r.vm.string("missing")?);
    assert_eq!(
        r.call(A, "Play", &["string"], &[a.clone(), missing])?
            .unwrap()
            .as_i32()?,
        0
    );
    assert_eq!(
        r.call(A, "Play", &[], std::slice::from_ref(&a))?
            .unwrap()
            .as_i32()?,
        1
    );
    assert!(playing(&mut r, 0)? && !playing(&mut r, 1)?);
    if r.version == "1.2.2" {
        let invoke = |r: &mut Rig, mode| -> anyhow::Result<()> {
            let ok = r
                .call(
                    A,
                    "Play",
                    &["string", "AnimationPlayMode"],
                    &[a.clone(), names[1].clone(), Value::I32(mode)],
                )?
                .unwrap();
            assert_eq!(ok.as_i32()?, 1);
            Ok(())
        };
        invoke(&mut r, 1)?;
        assert!(playing(&mut r, 0)? && !playing(&mut r, 1)?);
        r.call(A, "Stop", &["string"], &[a.clone(), names[1].clone()])?;
        invoke(&mut r, 2)?;
        assert!(playing(&mut r, 0)? && playing(&mut r, 1)?);
    }
    r.call(A, "Stop", &[], std::slice::from_ref(&a))?;
    assert!(!playing(&mut r, 0)? && !playing(&mut r, 1)?);
    r.call(A, "Play", &["string"], &[a.clone(), names[1].clone()])?;
    assert!(playing(&mut r, 1)?);
    if r.declares(A, "Rewind", 1) {
        r.call(A, "Rewind", &["string"], &[a.clone(), names[1].clone()])?;
        assert!(playing(&mut r, 1)?);
    }
    let clip = r
        .call(A, "GetClip", &["string"], &[a.clone(), names[0].clone()])?
        .unwrap();
    assert!(!clip.is_null());
    if r.version.starts_with("1.") {
        r.call(GO, "SendAction", &["string"], &[go.clone(), names[0].clone()])?;
        ensure!(playing(&mut r, 0)? && !playing(&mut r, 1)?);
        r.call("UnityEngine.Component", "SendAction", &["string"], &[a.clone(), names[1].clone()])?;
        ensure!(!playing(&mut r, 0)? && playing(&mut r, 1)?);
    }
    if r.declares(GO, "StopAnimation", 0) {
        r.call(GO, "StopAnimation", &[], std::slice::from_ref(&go))?;
        assert!(!playing(&mut r, 1)?);
        r.call(GO, "PlayAnimation", &["AnimationClip"], &[go, clip])?;
        assert!(playing(&mut r, 0)?);
    }
    r.call(A, "Stop", &[], &[a])?;
    Ok(())
}

#[test]
#[ignore = "original 1.x–5.x UnityEngine.dll"]
fn original_early_draw_calls() -> anyhow::Result<()> {
    const GL: &str = "UnityEngine.GL";
    let mut r = Rig::open()?;
    let identity = glam::Mat4::from_translation(Vec3::new(1., 2., 3.));
    if r.declares(GL, "LoadMatrix", 1) {
        let m = r.e.layouts.new_mat4(&mut r.vm, identity)?;
        r.call(GL, "LoadMatrix", &["Matrix4x4"], &[m])?;
        assert_eq!(r.e.gfx()?.gl.model_view, identity);
    }
    r.call(GL, "Begin", &["int"], &[Value::I32(4)])?;
    r.call(
        GL,
        "TexCoord2",
        &["float", "float"],
        &[Value::F32(0.5), Value::F32(0.25)],
    )?;
    let p = r.v3(Vec3::X)?;
    r.call(GL, "Vertex", &["Vector3"], &[p])?;
    let uv = r.v3(Vec3::Y)?;
    r.call(GL, "TexCoord", &["Vector3"], &[uv])?;
    let p = r.v3(Vec3::Y)?;
    r.call(GL, "Vertex", &["Vector3"], &[p])?;
    let uv = r.v3(Vec3::Z)?;
    r.call(
        GL,
        "MultiTexCoord",
        &["int", "Vector3"],
        &[Value::I32(0), uv],
    )?;
    let p = r.v3(Vec3::Z)?;
    r.call(GL, "Vertex", &["Vector3"], &[p])?;
    r.call(GL, "End", &[], &[])?;
    let g = r.e.gfx()?;
    let (mode, _, vertices, _, _) = g.gl.primitives.last().context("no GL draw")?;
    assert_eq!((*mode, vertices.len()), (4, 3));
    assert_eq!(
        (vertices[0].0, vertices[0].2),
        (Vec3::X, Vec3::new(0.5, 0.25, 0.))
    );
    assert_eq!((vertices[1].0, vertices[1].2), (Vec3::Y, Vec3::Y));
    assert_eq!((vertices[2].0, vertices[2].2), (Vec3::Z, Vec3::Z));
    Ok(())
}

#[test]
#[ignore = "original 1.6–4.7 UnityEngine.dll containing Mesh.GetTriangleStrip"]
fn original_early_mesh_strips() -> anyhow::Result<()> {
    const M: &str = "UnityEngine.Mesh";
    let mut r = Rig::open()?;
    ensure!(r.declares(M, "GetTriangleStrip", 1));
    let ty = r.vm.find_type(r.id, M)?;
    let obj = r.vm.new_object(&ty)?;
    let id = super::material::new_asset(&r.e, &mut r.vm, obj, 43, "Mesh", Default::default())?;
    r.e.gfx()?.meshes.insert(id, Default::default());
    let raw = vec![0, 1, 2, 3, 3, 6, 6, 7, 8];
    let int = r.vm.builtin("System.Int32");
    let array =
        r.vm.new_array(int, raw.iter().copied().map(Value::I32).collect())?;
    let receiver = Value::Object(obj);
    r.call(
        M,
        "SetTriangleStrip",
        &["int[]", "int"],
        &[receiver.clone(), Value::Object(array), Value::I32(0)],
    )?;
    let read = |r: &mut Rig, index| -> anyhow::Result<Vec<i32>> {
        let result = r
            .call(
                M,
                "GetTriangleStrip",
                &["int"],
                &[receiver.clone(), Value::I32(index)],
            )?
            .unwrap();
        Ok(r.vm
            .array_values(&result)?
            .iter()
            .map(Value::as_i32)
            .collect::<Result<Vec<_>, _>>()?)
    };
    assert_eq!(read(&mut r, 0)?, raw);
    assert_eq!(
        r.e.gfx()?.meshes[&id].submeshes[0].indices,
        [0, 1, 2, 2, 1, 3, 6, 7, 8]
    );
    assert!(read(&mut r, 2)?.is_empty());
    let int = r.vm.builtin("System.Int32");
    let array = r.vm.new_array(int, [2, 1, 0].map(Value::I32).to_vec())?;
    r.call(
        M,
        "SetTriangles",
        &["int[]", "int"],
        &[receiver.clone(), Value::Object(array), Value::I32(0)],
    )?;
    assert_eq!(read(&mut r, 0)?, [2, 1, 0]);
    Ok(())
}

#[test]
#[ignore = "original 2.x–3.x framework with the native ScriptableObject constructor"]
fn original_early_scriptable() -> anyhow::Result<()> {
    let mut r = Rig::open()?;
    const SO: &str = "UnityEngine.ScriptableObject";
    let ty = r.vm.find_type(r.id, SO)?;
    let obj = Value::Object(r.vm.new_object(&ty)?);
    r.call(SO, ".ctor", &[], std::slice::from_ref(&obj))?;
    let id = r.e.world()?.id(&obj)?;
    assert_ne!(id, 0);
    assert_eq!(
        r.call(O, "GetInstanceID", &[], std::slice::from_ref(&obj))?
            .unwrap()
            .as_i32()?,
        id
    );
    Ok(())
}

#[test]
#[ignore = "original compact Unity 3.0/3.1 library and engine"]
fn original_compact_properties() -> anyhow::Result<()> {
    let mut r = Rig::open()?;
    ensure!(matches!(r.version.as_str(), "3.0.0f5" | "3.1.0f4"));
    let (owner, _, _) = r.object("Body")?;
    let rb = r.component(owner, RB)?;
    r.call(
        RB,
        "set_interpolation",
        &["RigidbodyInterpolation"],
        &[rb.clone(), Value::I32(1)],
    )?;
    assert_eq!(r.get(RB, "interpolation", &rb)?.as_i32()?, 1);
    let light = r.component(owner, "UnityEngine.Light")?;
    for (prop, ty, value) in [
        ("type", "LightType", 2),
        ("renderMode", "LightRenderMode", 1),
        ("shadows", "LightShadows", 2),
    ] {
        r.call(
            "UnityEngine.Light",
            &format!("set_{prop}"),
            &[ty],
            &[light.clone(), Value::I32(value)],
        )?;
        assert_eq!(r.get("UnityEngine.Light", prop, &light)?.as_i32()?, value);
    }
    const JOINT: &str = "UnityEngine.ConfigurableJoint";
    let joint = r.component(owner, JOINT)?;
    let fields = [1., 12.5, 7., 42.];
    let drive =
        r.e.layouts
            .make(&mut r.vm, "UnityEngine.JointDrive", &fields)?;
    r.call(
        JOINT,
        "set_angularXDrive",
        &["JointDrive"],
        &[joint.clone(), drive],
    )?;
    let got = r.get(JOINT, "angularXDrive", &joint)?;
    assert_eq!(
        r.e.layouts
            .read(&mut r.vm, "UnityEngine.JointDrive", &got)?,
        fields
    );
    let untouched = r.get(JOINT, "angularYZDrive", &joint)?;
    assert_ne!(
        r.e.layouts
            .read(&mut r.vm, "UnityEngine.JointDrive", &untouched)?,
        fields
    );
    Ok(())
}

#[test]
#[ignore = "UNITY_FRAMEWORK_DIR + UNITY_FRAMEWORK_VERSION for a 5.2-5.6 Mono player"]
fn original_web5_requests() -> anyhow::Result<()> {
    use crysirror_core::{
        service::{HttpRequestJob, HttpRequestState, HttpResponse},
        state::ClientId,
    };
    struct Reply(Option<HttpResponse>);
    impl HttpRequestJob for Reply {
        fn client(&self) -> ClientId {
            ClientId(1)
        }
        fn poll(&mut self) -> crysirror_core::Result<HttpRequestState> {
            Ok(HttpRequestState::Ready(
                self.0.take().expect("duplicate delivery"),
            ))
        }
    }
    let mut r = Rig::open()?;
    let ns = if r.version.starts_with("5.2.") || r.version.starts_with("5.3.") {
        "UnityEngine.Experimental.Networking"
    } else {
        "UnityEngine.Networking"
    };
    let req = format!("{ns}.UnityWebRequest");
    let dl = format!("{ns}.DownloadHandler");
    let pool = crysirror_tasks::TaskPool::new("web5", 1, 1)?;
    for status in [200, 404, 0] {
        let url = Value::Object(r.vm.string("https://example.invalid/test")?);
        let obj = r.call(&req, "Get", &["string"], &[url])?.context("Get")?;
        let _root = r.vm.root(obj.as_object()?)?;
        let handler = r.get(&req, "downloadHandler", &obj)?;
        ensure!(!handler.is_null() && r.get(&req, "downloadHandler", &obj)? == handler);
        let method = r.get(&req, "method", &obj)?;
        ensure!(crate::native::text(&r.vm, &method)? == "GET");
        r.call(
            &req,
            "set_redirectLimit",
            &["int"],
            &[obj.clone(), Value::I32(3)],
        )?;
        ensure!(r.get(&req, "redirectLimit", &obj)? == Value::I32(3));
        ensure!(r.get(&req, "isDone", &obj)? == Value::I32(0));
        let op = r
            .call(&req, "Send", &[], std::slice::from_ref(&obj))?
            .context("Send")?;
        let _keep = r.vm.root(op.as_object()?)?;
        ensure!(r.get("UnityEngine.AsyncOperation", "isDone", &op)? == Value::I32(0));
        let mut seen = vec![];
        let body = "波と風";
        if status == 0 {
            r.call(&req, "Abort", &[], std::slice::from_ref(&obj))?;
        }
        for _ in 0..3 {
            super::web::poll(
                &r.e,
                &mut r.vm,
                &mut |request| {
                    seen.push(request.url);
                    Ok(Box::new(Reply(Some(HttpResponse {
                        status,
                        headers: vec![("X-Test".into(), "here".into())],
                        body: body.as_bytes().to_vec(),
                    }))))
                },
                &pool,
            )?;
        }
        ensure!(r.get(&req, "isDone", &obj)? == Value::I32(1));
        ensure!(r.get("UnityEngine.AsyncOperation", "isDone", &op)? == Value::I32(1));
        ensure!(r.get(&req, "isError", &obj)? == Value::I32(i32::from(status != 200)));
        ensure!(r.get(&req, "error", &obj)?.is_null() == (status == 200));
        ensure!(r.get(&dl, "isDone", &handler)? == Value::I32(1));
        if status == 0 {
            ensure!(seen.is_empty());
        } else {
            ensure!(seen == ["https://example.invalid/test"]);
            let content = r.get(&dl, "text", &handler)?;
            ensure!(crate::native::text(&r.vm, &content)? == body);
            let data = r.get(&dl, "data", &handler)?;
            ensure!(
                r.vm.array_values(&data)?
                    .iter()
                    .map(|b| b.as_i32().unwrap() as u8)
                    .eq(body.bytes())
            );
            let key = Value::Object(r.vm.string("x-test")?);
            let header = r
                .call(&req, "GetResponseHeader", &["string"], &[obj.clone(), key])?
                .context("header")?;
            ensure!(crate::native::text(&r.vm, &header)? == "here");
        }
        r.call(&req, "Dispose", &[], std::slice::from_ref(&obj))?;
        ensure!(r.vm.get_field(obj.as_object()?, "m_Ptr")? == Value::NativeInt(0));
    }
    // Versioned downloads must not turn malformed input into a cache hit.
    let url = Value::Object(r.vm.string("https://example.invalid/bad")?);
    let _url = r.vm.root(url.as_object()?)?;
    let args = [url.clone(), Value::I32(17)];
    let cache = "UnityEngine.Caching";
    let query = ["string", "int"];
    ensure!(r.call(cache, "IsVersionCached", &query, &args)? == Some(Value::I32(0)));
    let obj = r
        .call(
            &req,
            "GetAssetBundle",
            &["string", "uint", "uint"],
            &[url.clone(), Value::I32(17), Value::I32(151)],
        )?
        .context("bundle request")?;
    let _root = r.vm.root(obj.as_object()?)?;
    r.call(&req, "Send", &[], std::slice::from_ref(&obj))?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while r.get(&req, "isDone", &obj)? == Value::I32(0) {
        super::web::poll(
            &r.e,
            &mut r.vm,
            &mut |_| {
                Ok(Box::new(Reply(Some(HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: vec![1, 2, 3],
                }))))
            },
            &pool,
        )?;
        ensure!(std::time::Instant::now() < until, "bundle deadline");
        std::thread::yield_now();
    }
    ensure!(r.get(&req, "isError", &obj)? == Value::I32(1));
    ensure!(r.call(cache, "IsVersionCached", &query, &args)? == Some(Value::I32(0)));
    r.call(&req, "Dispose", &[], std::slice::from_ref(&obj))?;
    let body = Value::Object(r.vm.new_byte_array(vec![0, 127, 255])?);
    let put = r
        .call(&req, "Put", &["string", "byte[]"], &[url, body])?
        .context("put")?;
    let _keep = r.vm.root(put.as_object()?)?;
    ensure!(!r.get(&req, "uploadHandler", &put)?.is_null());
    r.call(&req, "Send", &[], std::slice::from_ref(&put))?;
    let mut uploaded = Vec::new();
    for _ in 0..3 {
        super::web::poll(
            &r.e,
            &mut r.vm,
            &mut |request| {
                uploaded.push((request.method, request.body));
                Ok(Box::new(Reply(Some(HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: vec![],
                }))))
            },
            &pool,
        )?;
    }
    ensure!(
        matches!(uploaded.as_slice(),[(crysirror_core::service::HttpMethod::Put,data)] if data==&[0,127,255])
    );
    r.call(&req, "Dispose", &[], std::slice::from_ref(&put))?;
    Ok(())
}

#[test]
#[ignore = "UNITY_FRAMEWORK_DIR + UNITY_FRAMEWORK_VERSION for Unity 1.x"]
fn original_lattice_settings() -> anyhow::Result<()> {
    use crate::native::classes::{LATTICE, early_component};
    ensure!(early_component("5.6.7f1", 150).is_none());
    let mut r = Rig::open()?;
    let (go, _, _) = r.object("Lattice")?;
    let c = r.component(go, LATTICE)?;
    let id = r.e.world()?.id(&c)?;
    ensure!(r.e.world()?.obj(id)?.class == 150);
    for (method, input) in [("SetUpVector", Vec3::X * 2.), ("AddForce", Vec3::X), ("AddForce", Vec3::X * 2.)] {
        let value = r.v3(input)?;
        r.call(LATTICE, method, &["Vector3"], &[c.clone(), value])?;
    }
    let force = super::props::get_floats(&r.e, id, "m_AccumulatedForce", &[0.; 3])?;
    ensure!((Vec3::from_slice(&force) - Vec3::Y * 3.).length() < 1e-5);
    let names = [
        "elasticity",
        "snapBack",
        "floorSnapBack",
        "snapFallOff",
        "baseSize",
        "midSize",
        "topSize",
    ];
    for (i, name) in names.iter().enumerate() {
        r.call(
            LATTICE,
            &format!("set_{name}"),
            &["float"],
            &[c.clone(), Value::F32(i as f32 * 0.125)],
        )?;
    }
    for (i, name) in names.iter().enumerate() {
        ensure!(r.get(LATTICE, name, &c)? == Value::F32(i as f32 * 0.125));
    }
    for flag in [0, 1] {
        r.call(
            LATTICE,
            "set_enabled",
            &["bool"],
            &[c.clone(), Value::I32(flag)],
        )?;
        ensure!(r.get(LATTICE, "enabled", &c)? == Value::I32(flag));
        ensure!(super::props::get_num(&r.e, id, "m_Enabled", -1.)? == f64::from(flag));
    }
    if r.version.starts_with("1.6.") {
        let label = r.component(go, "UnityEngine.GUIText")?;
        let offset = glam::Vec2::new(-4.5, 19.0);
        let value = r.e.layouts.new_vec2(&mut r.vm, offset)?;
        r.call(
            "UnityEngine.GUIText",
            "set_pixelOffset",
            &["Vector2"],
            &[label.clone(), value],
        )?;
        let got = r.get("UnityEngine.GUIText", "pixelOffset", &label)?;
        ensure!(r.e.layouts.vec2(&mut r.vm, &got)? == offset);
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION for a format 5 release"]
fn original_format5_components() -> anyhow::Result<()> {
    use crate::managed::{Fields, Value as F};
    let mut r = Rig::open()?;
    let (id, go, tr) = r.object("mount")?;
    ensure!(r.get(GO, "shaderLayer", &go)?.is_null());
    let shader = r.component(id, "UnityEngine.ShaderLayer")?;
    ensure!(r.get(GO, "shaderLayer", &go)? == shader);
    ensure!(r.get("UnityEngine.Component", "shaderLayer", &tr)? == shader);
    let ty = r.vm.find_type(r.id, "UnityEngine.Material")?;
    let obj = r.vm.new_object(&ty)?;
    super::material::new_asset(&r.e, &mut r.vm, obj, 21, "layer", Fields::default())?;
    for mat in [Value::Object(obj), Value::Null] {
        r.call(
            "UnityEngine.ShaderLayer",
            "set_material",
            &["Material"],
            &[shader.clone(), mat.clone()],
        )?;
        ensure!(r.get("UnityEngine.ShaderLayer", "material", &shader)? == mat);
    }
    let col = "UnityEngine.GooballCollider";
    let c = r.component(id, col)?;
    for f in [0, 1] {
        r.call(col, "set_enabled", &["bool"], &[c.clone(), Value::I32(f)])?;
        ensure!(r.get(col, "enabled", &c)? == Value::I32(f));
    }
    let motor = "UnityEngine.EulerRotationMotor";
    let m = r.component(id, motor)?;
    for (prop, ty, v) in [
        ("axisDrive", "JointDrive", [2., 4., 6.]),
        ("otherDrive", "JointDrive", [3., 5., 7.]),
        ("targetAngularVelocity", "Vector3", [-1., 3., 1.]),
    ] {
        let x =
            r.e.layouts
                .make(&mut r.vm, &format!("UnityEngine.{ty}"), &v)?;
        r.call(motor, &format!("set_{prop}"), &[ty], &[m.clone(), x])?;
    }
    for (prop, ty, v) in [
        ("axisDrive", "JointDrive", [2., 4., 6.]),
        ("otherDrive", "JointDrive", [3., 5., 7.]),
        ("targetAngularVelocity", "Vector3", [-1., 3., 1.]),
    ] {
        let out = r.get(motor, prop, &m)?;
        ensure!(
            r.e.layouts
                .read(&mut r.vm, &format!("UnityEngine.{ty}"), &out)?
                == v
        );
    }
    for (v, expected) in [
        ([0.; 4], [0., 0., 0., 1.]),
        ([0., 3., 0., 4.], [0., 0.6, 0., 0.8]),
    ] {
        let q = r.e.layouts.make(&mut r.vm, Q, &v)?;
        r.call(
            motor,
            "set_targetRotation",
            &["Quaternion"],
            &[m.clone(), q],
        )?;
        let out = r.get(motor, "targetRotation", &m)?;
        ensure!(r.e.layouts.read(&mut r.vm, Q, &out)? == expected);
    }
    for name in ["UnityEngine.FileTexture", "UnityEngine.Texture2D"] {
        if !r.declares(name, "get_frame", 0) {
            continue;
        }
        let ty = r.vm.find_type(r.id, name)?;
        let obj = r.vm.new_object(&ty)?;
        let fields = Fields(vec![
            ("m_Width".into(), F::Int(1)),
            ("m_Height".into(), F::Int(1)),
            ("m_TextureFormat".into(), F::Int(7)),
            ("m_ImageCount".into(), F::Int(2)),
            ("image data".into(), F::Bytes(vec![0xf8, 0, 0, 0x1f])),
        ]);
        let id = super::material::new_asset(&r.e, &mut r.vm, obj, 28, "frames", fields)?;
        let texture = Value::Object(obj);
        ensure!(r.get(name, "frameCount", &texture)? == Value::I32(2));
        for (input, index, want) in [
            (0, 0, [255, 0, 0, 255]),
            (4, 1, [0, 0, 255, 255]),
            (-1, 0, [255, 0, 0, 255]),
        ] {
            r.call(
                name,
                "set_frame",
                &["int"],
                &[texture.clone(), Value::I32(input)],
            )?;
            ensure!(r.get(name, "frame", &texture)? == Value::I32(index));
            ensure!(super::material::pixels(&r.e, id)?.context("frame")?.rgba[..] == want);
        }
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION for a format 5 release"]
fn original_format5_graphics() -> anyhow::Result<()> {
    use crate::managed::{Fields, Value as F};
    use crysirror_scene::layer::Blend;
    const GL: &str = "UnityEngine.GL";
    const SH: &str = "UnityEngine.Shader";
    const G: &str = "UnityEngine.Graphics";
    const RT: &str = "UnityEngine.RenderTexture";
    let mut r = Rig::open()?;
    let (go, _, pivot) = r.object("pivot")?;
    let (_, _, child) = r.object("tip")?;
    let pos = r.v3(Vec3::X * 2.)?;
    r.call(T, "set_position", &["Vector3"], &[child.clone(), pos])?;
    r.call(
        T,
        "set_parent",
        &["Transform"],
        &[child.clone(), pivot.clone()],
    )?;
    let origin = r.v3(Vec3::X)?;
    let q = r.e.layouts.new_quat(
        &mut r.vm,
        Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
    )?;
    let old = r
        .call(
            "UnityEngine.Tilter",
            "Tilt",
            &["Transform", "Vector3", "Quaternion"],
            &[pivot, origin.clone(), q],
        )?
        .context("Tilt")?;
    r.near(&old, Vec3::X * 2., "original point")?;
    let new = r.get(T, "position", &child)?;
    r.near(&new, Vec3::X + Vec3::Y, "point around moved pivot")?;
    let light = r.component(go, "UnityEngine.Light")?;
    let light_id = r.e.world()?.id(&light)?;
    super::props::update_fields(&r.e, light_id, |f| {
        super::props::set_field(f, "m_Type", F::Int(2));
        super::props::set_field(f, "m_Range", F::Float(2.));
    })?;
    for (x, count) in [(1., 1), (4., 0), (3.4, 1)] {
        let v = r.v3(Vec3::X * x)?;
        let got = r
            .call(
                "UnityEngine.LightExtension",
                "GetPixelLights",
                &["Vector3", "float"],
                &[v, Value::F32(0.5)],
            )?
            .context("lights")?;
        ensure!(r.vm.array_values(&got)? == vec![light.clone(); count]);
    }
    let c = r.e.layouts.new_color(&mut r.vm, [0., 1., 0., 1.])?;
    let units = r
        .call(SH, "get_textureUnitCount", &[], &[])?
        .context("units")?
        .as_i32()?;
    ensure!(units > 0);
    r.call(
        GL,
        "MultiTexColor",
        &["int", "Color"],
        &[Value::I32(units - 1), c.clone()],
    )?;
    ensure!(r.e.gfx()?.gl.texture_env[0].to_array() == [0., 1., 0., 1.]);
    r.call(
        GL,
        "SetAppBlendModes",
        &["int", "int"],
        &[Value::I32(1), Value::I32(0)],
    )?;
    let mat = r.vm.find_type(r.id, "UnityEngine.Material")?;
    let obj = r.vm.new_object(&mat)?;
    let mid = super::material::new_asset(&r.e, &mut r.vm, obj, 21, "pass", Fields::default())?;
    r.call(
        G,
        "DrawQuad",
        &["Material", "Vector3", "float"],
        &[Value::Object(obj), origin.clone(), Value::F32(2.)],
    )?;
    r.call(
        G,
        "DrawQuad2",
        &["Vector3", "float"],
        &[origin, Value::F32(1.)],
    )?;
    {
        let g = r.e.gfx()?;
        ensure!(g.gl.pass_material == Some(mid) && g.gl.primitives.len() == 2);
        let (mode, _, v, _, blend) = &g.gl.primitives[0];
        ensure!(*mode == 7 && *blend == Some(Blend::Opaque));
        ensure!(
            v[0].0 == Vec3::new(-1., 2., 0.)
                && v[2].0 == Vec3::new(3., -2., 0.)
                && v[2].2 == Vec3::X
        );
        ensure!(g.gl.primitives[1].2[0].0 == Vec3::Y);
    }
    r.call(SH, "ClearAll", &[], &[])?;
    ensure!(r.e.gfx()?.gl.pass_material.is_none());
    let cam = r.component(go, CAM)?;
    let cid = r.e.world()?.id(&cam)?;
    r.call(
        CAM,
        "set_backgroundColor",
        &["Color"],
        &[cam.clone(), c.clone()],
    )?;
    let ty = r.vm.find_type(r.id, RT)?;
    let obj = r.vm.new_object(&ty)?;
    let fields = Fields(vec![
        ("m_Width".into(), F::Int(2)),
        ("m_Height".into(), F::Int(2)),
    ]);
    let tid = super::material::new_asset(&r.e, &mut r.vm, obj, 84, "target", fields.clone())?;
    r.e.gfx()?.active_render_texture = Some(tid);
    for flags in [2, 3, 4] {
        super::props::update_fields(&r.e, cid, |f| {
            super::props::set_field(f, "m_ClearFlags", F::Int(flags))
        })?;
        r.e.gfx()?.offscreen_depth.insert(tid, vec![0.; 4]);
        r.call(CAM, "DoClear", &[], std::slice::from_ref(&cam))?;
        let g = r.e.gfx()?;
        ensure!(g.offscreen_depth.contains_key(&tid) == (flags == 4));
        ensure!(g.textures[&tid].rgba[..] == [0, 255, 0, 255].repeat(4));
    }
    let red = r.e.layouts.new_color(&mut r.vm, [1., 0., 0., 1.])?;
    r.call(RT, "SetBorderColor", &["Color"], &[Value::Object(obj), red])?;
    let out = r.vm.new_object(&ty)?;
    let dst = super::material::new_asset(&r.e, &mut r.vm, out, 84, "copy", fields)?;
    super::graphics::blit(&r.e, Some(tid), Some(dst), glam::Vec2::ONE, glam::Vec2::X)?;
    ensure!(r.e.gfx()?.textures[&dst].rgba[..] == [255, 0, 0, 255].repeat(4));
    if r.version.starts_with("1.2.") {
        let key = Value::Object(r.vm.string("_Early")?);
        let p = "UnityEngine.ShaderProperties";
        for owner in [SH, p] {
            r.call(
                owner,
                "SetColor",
                &["string", "Color"],
                &[key.clone(), c.clone()],
            )?;
            ensure!(
                r.e.gfx()?
                    .global_vectors
                    .remove("_Early")
                    .context("shader color")?
                    .to_array()
                    == [0., 1., 0., 1.]
            );
        }
        r.call(
            p,
            "SetFloat",
            &["string", "float"],
            &[key.clone(), Value::F32(3.)],
        )?;
        ensure!(r.e.gfx()?.global_floats["_Early"] == 3.);
        r.call(
            p,
            "SetTexture",
            &["string", "Texture"],
            &[key.clone(), Value::Object(obj)],
        )?;
        ensure!(r.e.gfx()?.global_textures["_Early"] == tid);
        r.call(p, "SetTexture", &["string", "Texture"], &[key, Value::Null])?;
        ensure!(!r.e.gfx()?.global_textures.contains_key("_Early"));
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION for a format 5 release"]
fn original_format5_mesh_and_web() -> anyhow::Result<()> {
    const FILTER: &str = "UnityEngine.LodMeshFilter";
    const WWW: &str = "UnityEngine.WWW";
    let mut r = Rig::open()?;
    let (go, _, _) = r.object("lod")?;
    let filter = r.component(go, FILTER)?;
    let ty = r.vm.find_type(r.id, "UnityEngine.LodMesh")?;
    let object = r.vm.new_object(&ty)?;
    let id =
        super::material::new_asset(&r.e, &mut r.vm, object, 43, "geometry", Default::default())?;
    r.e.gfx()?.meshes.insert(id, Default::default());
    let f = r.e.world()?.id(&filter)?;
    for v in [Value::Object(object), Value::Null] {
        r.call(
            FILTER,
            "set_lodMesh",
            &["LodMesh"],
            &[filter.clone(), v.clone()],
        )?;
        ensure!(r.get(FILTER, "lodMesh", &filter)? == v);
        ensure!(super::props::get_object(&r.e, &mut r.vm, f, "m_Mesh")? == v);
    }
    r.call(
        "UnityEngine.Graphics",
        "DrawMeshRaw",
        &["LodMesh"],
        &[Value::Object(object)],
    )?;
    ensure!(r.e.gfx()?.draw_queue.last().context("raw draw")?.mesh == id);
    let url = Value::Object(r.vm.string("file://other-host/C:/game/invalid")?);
    let err = r
        .call(WWW, "GetURL", &["string", "bool"], &[url, Value::I32(0)])
        .unwrap_err();
    ensure!(format!("{err:#}").contains("denied file URL"), "{err:#}");
    if r.declares(WWW, "LoadUnityWeb", 0) {
        let ty = r.vm.find_type(r.id, WWW)?;
        let www = Value::Object(r.vm.new_object(&ty)?);
        let url = Value::Object(r.vm.string("file:///C:/game/project.unityweb")?);
        r.call(WWW, ".ctor", &["string"], &[www.clone(), url])?;
        r.call(WWW, "LoadUnityWeb", &[], &[www])?;
        ensure!(
            r.e.log
                .lock()
                .unwrap()
                .iter()
                .any(|m| m.contains("only loaded in the web player"))
        );
    }
    if r.declares("UnityEngine.Application", "CommitSuicide", 0) {
        let error = r
            .call("UnityEngine.Application", "CommitSuicide", &[], &[])
            .unwrap_err();
        ensure!(
            format!("{error:#}").contains("fatal guest termination"),
            "{error:#}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "Unity 1.6.1 framework containing the standalone publisher extension"]
fn original_format5_publisher() -> anyhow::Result<()> {
    use std::sync::{Arc, Mutex};
    #[derive(Debug, Default)]
    struct Bridge(Mutex<Vec<&'static str>>);
    impl crate::player::LegacyServices for Bridge {
        fn panther_status(&self) -> anyhow::Result<bool> {
            self.0.lock().unwrap().push("query");
            Ok(false)
        }
        fn license_name(&self) -> anyhow::Result<String> {
            anyhow::bail!("no publisher identity")
        }
        fn request_registration(&self) -> anyhow::Result<()> {
            self.0.lock().unwrap().push("show");
            Ok(())
        }
        fn gooball_version(&self) -> anyhow::Result<Option<String>> {
            self.0.lock().unwrap().push("version");
            Ok(Some("1.0.3".into()))
        }
        fn request_update_page(&self, url: &str) -> anyhow::Result<()> {
            ensure!(url == "http://www.ambrosiasw.com/games/gooball/");
            self.0.lock().unwrap().push("update");
            Ok(())
        }
    }
    const APP: &str = "UnityEngine.Application";
    let mut r = Rig::open()?;
    ensure!(r.declares(APP, "RegisterAmbrosiaNow", 0));
    let call = |r: &mut Rig, name: &str| r.call(APP, name, &[], &[]);
    ensure!(call(&mut r, "RegisterAmbrosiaNow").is_err());
    ensure!(!r.e.settings()?.quit_requested);
    let bridge = Arc::new(Bridge::default());
    r.e.settings()?.publisher = Some(bridge.clone());
    let err = call(&mut r, "get_LicenseName").unwrap_err();
    ensure!(
        format!("{err:#}").contains("no publisher identity"),
        "{err:#}"
    );
    for _ in 0..2 {
        ensure!(call(&mut r, "get_isPanther")? == Some(Value::I32(0)));
    }
    ensure!(call(&mut r, "LatestVersionOfGooball")? == Some(Value::Null));
    let out = call(&mut r, "LatestVersionOfGooball")?.context("update")?;
    ensure!(crate::native::text(&mut r.vm, &out)? == "1.0.3");
    r.e.settings()?.fullscreen = true;
    call(&mut r, "DownloadLatestVersionNow")?;
    ensure!(!r.e.settings()?.fullscreen);
    call(&mut r, "RegisterAmbrosiaNow")?;
    ensure!(r.e.settings()?.quit_requested);
    ensure!(*bridge.0.lock().unwrap() == ["query", "version", "update", "show"]);
    Ok(())
}

#[test]
#[ignore = "requires the original 2.x through 4.x Mono framework"]
fn original_middle_standalone() -> anyhow::Result<()> {
    let mut r = Rig::open()?;
    let (go, _, _) = r.object("stage")?;
    let camera = r.component(go, CAM)?;
    let id = r.e.world()?.id(&camera)?;
    r.call(CAM, "DoClear", &[], &[camera])?;
    ensure!(r.e.gfx()?.gl.explicit_clears.last() == Some(&id));
    const APP: &str = "UnityEngine.Application";
    if r.declares(APP, "GetNumericUnityVersion", 1) {
        let ver = Value::Object(r.vm.string("3.4.2f3")?);
        let code = r.call(APP, "GetNumericUnityVersion", &["string"], &[ver])?.unwrap();
        ensure!(code.as_i32()? == 0x0342_8003);
    }
    const A: &str = "UnityEngine.Animator";
    if r.declares(A, "SetVector", 2) {
        let animator = r.component(go, A)?;
        let name = Value::Object(r.vm.string("speed")?);
        let key = r.call(A, "StringToHash", &["string"], &[name.clone()])?.unwrap();
        let v = Vec3::new(1., -2., 3.);
        let position = r.v3(v)?;
        r.call(A, "SetVector", &["string", "Vector3"], &[animator.clone(), name, position])?;
        let value = r.call(A, "GetVector", &["int"], &[animator.clone(), key])?.unwrap();
        r.near(&value, v, "Animator parameter")?;
        if r.declares(A, "set_animatePhysics", 1) {
            for i in [1, 0] {
                r.call(A, "set_animatePhysics", &["bool"], &[animator.clone(), Value::I32(i)])?;
                ensure!(r.get(A, "animatePhysics", &animator)?.as_i32()? == i);
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires an original 2.x through 4.x Mono framework"]
fn original_middle_services() -> anyhow::Result<()> {
    let mut r = Rig::open()?;
    const AU: &str = "UnityEngine.AssetUtility";
    const APP: &str = "UnityEngine.Application";
    const RT: &str = "UnityEngine.RenderTexture";
    const CACHE: &str = "UnityEngine.Caching";
    const UNDO: &str = "UnityEngine.RuntimeUndo";
    const CLIP: &str = "UnityEngine.AnimationClip";
    const WEAK: &str = "UnityEngine.WeakListenerBindings";
    let prop = Value::Object(r.vm.string("diffuse")?);
    for matrix in ["project", ""] {
        let value = Value::Object(r.vm.string(matrix)?);
        r.call("UnityEngine.Shader", "SetGlobalTextureMatrixName", &["string", "string"], &[prop.clone(), value])?;
        let g = r.e.gfx()?;
        ensure!(g.global_texture_matrices.get("diffuse").map(String::as_str) == (!matrix.is_empty()).then_some(matrix));
    }
    if r.declares(RT, "SetTemporarilyAllowIndieRenderTexture", 1) {
        for (allow, depth) in [(1, 1), (1, 2), (0, 1), (0, 0)] {
            r.call(RT, "SetTemporarilyAllowIndieRenderTexture", &["bool"], &[Value::I32(allow)])?;
            ensure!(r.e.gfx()?.temporary_render_texture_depth == depth);
        }
    }
    if r.declares(AU, "CreateEngineObject", 1) {
        let ty = Value::Object(r.vm.string("Material")?);
        let asset = r.call(AU, "CreateEngineObject", &["string"], &[ty])?.unwrap();
        ensure!(!asset.is_null());
        let id = r.e.world()?.id(&asset)?;
        r.call(AU, "SaveAsset", &["Object"], &[asset.clone()])?;
        ensure!(r.e.world()?.id(&asset)? == id);
        let path = Value::Object(r.vm.string("absent")?);
        ensure!(r.call(AU, "GetObjectCountAtPath", &["string"], &[path.clone()])? == Some(Value::I32(0)));
        ensure!(r.call(AU, "LoadWithPathAndFileID", &["string", "int"], &[path, Value::I32(-1)])? == Some(Value::Null));
    }
    if r.declares(UNDO, "SetTransformParent", 3) {
        let (_, go, child) = r.object("child")?;
        let (_, _, parent) = r.object("parent")?;
        r.call(UNDO, "RecordObject", &["Object", "string"], &[go, prop.clone()])?;
        r.call(UNDO, "SetTransformParent", &["Transform", "Transform", "string"], &[child.clone(), parent, prop.clone()])?;
        ensure!(r.get(T, "parent", &child)?.is_null());
    }
    if r.declares(APP, "ReplyToUserAuthorizationRequest", 2) {
        let mask = Value::I32(1);
        for grant in [0, 1] {
            let op = r.call(APP, "RequestUserAuthorization", &["UserAuthorization"], &[mask.clone()])?.unwrap();
            ensure!(!op.is_null());
            let pending = "GetUserAuthorizationRequestMode_Internal";
            ensure!(r.call(APP, pending, &[], &[])? == Some(mask.clone()));
            r.call(APP, "ReplyToUserAuthorizationRequest", &["bool", "bool"], &[Value::I32(grant), Value::I32(0)])?;
            ensure!(r.call(APP, pending, &[], &[])? == Some(Value::I32(0)));
            ensure!(r.call(APP, "HasUserAuthorization", &["UserAuthorization"], &[mask.clone()])? == Some(Value::I32(grant)));
        }
    }
    if r.declares(CLIP, "SetKey", 1) {
        let invalid = Value::Object(r.vm.string("invalid")?);
        r.call(CLIP, "SetKey", &["string"], &[invalid])?;
        ensure!(!r.e.settings()?.curve_key_verified);
        let ty = r.vm.find_type(r.id, CLIP)?;
        let clip = Value::Object(r.vm.new_object(&ty)?);
        r.call(CLIP, ".ctor", &[], &[clip.clone()])?;
        let args = [clip, prop.clone(), Value::Null, prop.clone(), Value::Null];
        r.call(CLIP, "SetCurve", &["string", "Type", "string", "AnimationCurve"], &args)?;
    }
    if r.declares(CACHE, "Authorize", 4) {
        let short = r.version.starts_with("2.");
        let wide = !short && !r.version.starts_with("3.0.") && !r.version.starts_with("3.1.");
        let mut args = vec![prop.clone(), Value::Object(r.vm.string("example.invalid")?)];
        args.push(if wide {Value::I64(1 << 36)} else {Value::I32(123)});
        let mut params = vec!["string", "string", if wide {"long"} else {"int"}];
        if !short {
            args.push(Value::I32(3600));
            params.push("int");
        }
        args.push(Value::Object(r.vm.string("invalid")?));
        params.push("string");
        let available = if r.declares(CACHE, "get_spaceFree", 0) {"get_spaceFree"} else {"get_spaceAvailable"};
        let before = r.call(CACHE, available, &[], &[])?;
        ensure!(r.call(CACHE, "Authorize", &params, &args)? == Some(Value::I32(0)));
        ensure!(r.call(CACHE, available, &[], &[])? == before);
        for value in [0, 1] {
            r.call(CACHE, "set_enabled", &["bool"], &[Value::I32(value)])?;
            ensure!(r.call(CACHE, "get_enabled", &[], &[])? == Some(Value::I32(value)));
        }
    }
    if r.declares(WEAK, "InvokeCallbacks", 3) {
        let (_, go, _) = r.object("listener")?;
        let target = r.vm.find_method(r.id, GO, "SetActive", 1)?;
        let ptr = r.vm.builtin("System.IntPtr");
        let methods = r.vm.new_array(ptr, vec![Value::MethodPtr(target.into())])?;
        let h = r.vm.create_rooted_gc_handle(methods)?;
        let handle = r.vm.materialize_gc_handle(h)?;
        let object = r.vm.builtin("System.Object");
        let args = Value::Object(r.vm.new_array(object, vec![Value::I32(0)])?);
        let invoke = r.vm.find_method(r.id, WEAK, "InvokeCallbacks", 3)?;
        ensure!(r.get(GO, "activeSelf", &go)?.as_i32()? == 1);
        r.vm.invoke(invoke, &[go.clone(), handle, args])?;
        ensure!(r.get(GO, "activeSelf", &go)?.as_i32()? == 0);
    }
    Ok(())
}

#[test]
#[ignore = "requires an original 2.x through 4.x Mono framework"]
fn original_middle_heightmap() -> anyhow::Result<()> {
    const TD: &str = "UnityEngine.TerrainData";
    let mut r = Rig::open()?;
    let ty = r.vm.find_type(r.id, TD)?;
    let obj = Value::Object(r.vm.new_object(&ty)?);
    r.call(TD, ".ctor", &[], &[obj.clone()])?;
    r.call(TD, "set_heightmapResolution", &["int"], &[obj.clone(), Value::I32(65)])?;
    for name in ["heightmapResolution", "heightmapWidth", "heightmapHeight"] {
        ensure!(r.get(TD, name, &obj)?.as_i32()? == 65, "{name}");
    }
    let extent = Vec3::new(128., 10., 32.);
    let v = r.v3(extent)?;
    r.call(TD, "set_size", &["Vector3"], &[obj.clone(), v])?;
    let size = r.get(TD, "size", &obj)?;
    r.near(&size, extent, "terrain size")?;
    let scale = r.get(TD, "heightmapScale", &obj)?;
    r.near(&scale, Vec3::new(2., 10., 0.5), "terrain sample spacing")?;
    let samples = Value::Object(r.vm.new_md_array(
        TypeHandle::builtin(12), &[1, 2], vec![Value::F32(0.25), Value::F32(0.5)],
    )?);
    let setter = r.vm.find_method(r.id, TD, "Internal_SetHeights", 5)?;
    r.vm.invoke(setter, &[obj.clone(), Value::I32(63), Value::I32(64), Value::I32(2), Value::I32(1), samples])?;
    for (x, h) in [(62, 0.), (63, 2.5), (64, 5.)] {
        let y = r.call(TD, "GetHeight", &["int", "int"], &[obj.clone(), Value::I32(x), Value::I32(64)])?;
        ensure!(y == Some(Value::F32(h)), "x={x}, y={y:?}");
    }
    let corner = r.call(TD, "GetInterpolatedHeight", &["float", "float"], &[obj.clone(), Value::F32(1.), Value::F32(1.)])?;
    ensure!(corner == Some(Value::F32(5.)));
    Ok(())
}

fn byref(r: &mut Rig, name: &str, value: &Value) -> anyhow::Result<Value> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    let ty = r.vm.find_type(r.id, name)?;
    let array = r.vm.new_array(ty, vec![value.clone()])?;
    Ok(Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 }))
}

#[test]
#[ignore = "requires an original Unity 5.6 framework"]
fn original_five_director() -> anyhow::Result<()> {
    const G: &str = "UnityEngine.Experimental.Director.PlayableGraph";
    const H: &str = "UnityEngine.Experimental.Director.PlayableHandle";
    const X: &str = "UnityEngine.Experimental.Director.AnimationPlayableGraphExtensions";
    let mut r = Rig::open()?;
    let graph = r.call(G, "CreateGraph", &[], &[])?.context("CreateGraph")?;
    let g = byref(&mut r, G, &graph)?;
    let src = r.call(G, "CreatePlayable", &[], &[g.clone()])?.context("CreatePlayable")?;
    let dest = r.call(X, "CreateAnimationMixerPlayable", &["PlayableGraph", "int", "bool"],
        &[graph, Value::I32(2), Value::I32(1)])?.context("mixer")?;
    let s = byref(&mut r, H, &src)?;
    let d = byref(&mut r, H, &dest)?;
    ensure!(r.get(G, "playableCount", &g)?.as_i32()? == 2);
    ensure!(r.get(H, "inputCount", &d)?.as_i32()? == 2);
    let connected = r.call(G, "Connect", &["PlayableHandle", "int", "PlayableHandle", "int"],
        &[g.clone(), src, Value::I32(0), dest.clone(), Value::I32(1)])?.context("Connect")?;
    ensure!(connected.as_i32()? != 0);
    ensure!(r.get(G, "rootPlayableCount", &g)?.as_i32()? == 1);
    r.call(H, "SetInputWeight", &["int", "float"], &[d.clone(), Value::I32(1), Value::F32(0.75)])?;
    ensure!(matches!(r.call(H, "GetInputWeight", &["int"], &[d, Value::I32(1)])?, Some(Value::F32(0.75))));
    r.call(H, "set_speed", &["double"], &[s.clone(), Value::F64(2.)])?;
    r.call(G, "Play", &[], &[g.clone()])?;
    r.call(G, "Evaluate", &["float"], &[g.clone(), Value::F32(0.25)])?;
    ensure!(matches!(r.get(H, "time", &s)?, Value::F64(0.5)));
    let name = Value::Object(r.vm.string("test")?);
    r.call(G, "CreateScriptOutput", &["string"], &[g.clone(), name])?;
    ensure!(r.get(G, "scriptOutputCount", &g)?.as_i32()? == 1);
    r.call(G, "DestroySubgraph", &["PlayableHandle"], &[g.clone(), dest])?;
    ensure!(r.get(G, "playableCount", &g)?.as_i32()? == 0);
    ensure!(r.call(H, "IsValid", &[], &[s])?.context("IsValid")?.as_i32()? == 0);
    r.call(G, "Destroy", &[], &[g.clone()])?;
    ensure!(r.call(G, "IsValid", &[], &[g])?.context("graph validity")?.as_i32()? == 0);
    Ok(())
}

#[test]
#[ignore = "requires an original Unity 5.2 through 5.5 framework"]
fn original_five_legacy_graph() -> anyhow::Result<()> {
    const P: &str = "UnityEngine.Experimental.Director.Playable";
    const M: &str = "UnityEngine.Experimental.Director.AnimationMixerPlayable";
    let mut r = Rig::open()?;
    let object = r.version.starts_with("5.2.") || r.version.starts_with("5.3.");
    fn create(r: &mut Rig, object: bool) -> anyhow::Result<(Value, Value)> {
        if object {
            let ty = r.vm.find_type(r.id, M)?;
            let node = Value::Object(r.vm.new_object(&ty)?);
            r.call(M, ".ctor", &[], &[node.clone()])?;
            Ok((node.clone(), node))
        } else {
            let mixer = r.call(M, "Create", &[], &[])?.context("create mixer")?;
            let wrapper = byref(r, M, &mixer)?;
            let node = r.get(M, "node", &wrapper)?;
            Ok((byref(r, P, &node)?, node))
        }
    }
    let (a, source) = create(&mut r, object)?;
    let (b, sink) = create(&mut r, object)?;
    let ok = r.call(P, "Connect", &["Playable", "Playable"], &[source.clone(), sink.clone()])?.context("connect")?;
    ensure!(ok.as_i32()? == 1);
    ensure!(r.get(P, "inputCount", &b)?.as_i32()? == 1);
    ensure!(r.get(P, "outputCount", &a)?.as_i32()? == 1);
    r.call(P, "set_time", &["double"], &[a.clone(), Value::F64(7.25)])?;
    ensure!(matches!(r.get(P, "time", &a)?, Value::F64(7.25)));
    r.call(P, "SetInputWeight", &["int", "float"], &[b.clone(), Value::I32(0), Value::F32(0.375)])?;
    ensure!(matches!(r.call(P, "GetInputWeight", &["int"], &[b.clone(), Value::I32(0)])?, Some(Value::F32(0.375))));
    if object {
        let inputs = r.call(P, "GetInputs", &[], &[b.clone()])?.context("inputs")?;
        ensure!(r.vm.array_values(&inputs)?[0].as_object()? == source.as_object()?);
    }
    r.call(P, "Disconnect", &["Playable", "int"], &[sink, Value::I32(0)])?;
    let input = r.call(P, "GetInput", &["int"], &[b.clone(), Value::I32(0)])?.context("disconnected input")?;
    if object { ensure!(input.is_null()); }
    else { ensure!(super::playables::handle_value(&r.vm, &input)? == 0); }
    for node in [a, b] {
        r.call(P, if object { "Dispose" } else { "Destroy" }, &[], &[node])?;
    }
    Ok(())
}

#[test]
#[ignore = "requires an original Win64 5.0.4f1 through 5.4.6f3 framework"]
fn original_five_win64() -> anyhow::Result<()> {
    let mut r = Rig::open()?;
    if !r.version.starts_with("5.0.") && !r.version.starts_with("5.1.") {
        let mut queue = || -> anyhow::Result<isize> {
            Ok(r.call("UnityEngine.UnityEventQueueSystem","GetGlobalEventQueue",&[],&[])?
                .context("queue")?.as_native_int()?)
        };
        let first = queue()?;
        ensure!(first != 0 && queue()? == first);
    }
    if matches!(r.version.as_str(), "5.4.6f3" | "5.5.6f1" | "5.6.2f1" | "5.6.7f1") {
        ensure!(r.call("UnityEngine.DrivenRectTransformTracker","CanRecordModifications",&[],&[])?
            .context("tracker")?.as_i32()? == 1);
        let pc = "UnityEngine.Diagnostics.PlayerConnection";
        let path = r.e.string(&mut r.vm, "remote/probe")?.context("path")?;
        let byte = r.vm.builtin("System.Byte");
        let bytes = Value::Object(r.vm.new_array(byte, vec![Value::I32(9)])?);
        r.vm.invoke_static(r.id,pc,"SendFile",&[path,bytes])?;
        ensure!(r.call(pc,"get_connected",&[],&[])?.context("editor")?.as_i32()? == 0);
    }
    if matches!(r.version.as_str(),"5.1.5f1" | "5.2.5f1" | "5.3.8f2") {
        let si = "UnityEngine.SystemInfo";
        let id = r.call(si,"get_deviceUniqueIdentifier",&[],&[])?.context("device id")?;
        let other = if r.version=="5.1.5f1" {
            r.call(si,"get_cleanDeviceUniqueIdentifier",&[],&[])?
        } else {
            let owner = "UnityEngine.Analytics.UnityAnalyticsManager";
            let ads = r.call(owner,"get_unityAdsId",&[],&[])?.context("ads id")?;
            ensure!(crate::native::text(&r.vm,&ads)?.is_empty());
            ensure!(r.call(owner,"get_unityAdsTrackingEnabled",&[],&[])?.context("tracking")?.as_i32()?==0);
            r.call(owner,"get_deviceUniqueIdentifier",&[],&[])?
        };
        ensure!(crate::native::text(&r.vm,&id)?==crate::native::text(&r.vm,&other.context("other id")?)?);
    }
    ensure!(r.call(CAM, "get_PreviewCullingLayer", &[], &[])?.context("preview layer")?.as_i32()? == 31);
    let clip = Value::Object(r.vm.new_object(&r.vm.find_type(r.id, "UnityEngine.AnimationClip")?)?);
    r.call("UnityEngine.AnimationClip", ".ctor", &[], &[clip.clone()])?;
    ensure!(r.get("UnityEngine.Motion", "isAnimatorMotion", &clip)?.as_i32()? == 0);
    for v in [0, 1] {
        ensure!(r.call("UnityEngine.Motion", "ValidateIfRetargetable", &["bool"], &[clip.clone(), Value::I32(v)])?
                .context("retargetability")?.as_i32()? == 0);
    }
    if r.version.starts_with("5.0.") || r.version.starts_with("5.1.") {
        const T: &str = "UnityEngine.Terrain";
        ensure!(r.call("UnityEngine.UnityEventQueueSystem", "GetGlobalEventQueue", &[], &[])?
                .context("event queue")?.as_native_int()? == 0);
        let (go, _, _) = r.object("land")?;
        let land = r.component(go, T)?;
        for (start, shift, want) in [(-1, 3, 2), (8, -2, 6), (65534, 2, -1), (1, -3, -1)] {
            r.call(T, "set_lightmapIndex", &["int"], &[land.clone(), Value::I32(start)])?;
            r.call(T, "ShiftLightmapIndex", &["int"], &[land.clone(), Value::I32(shift)])?;
            ensure!(r.get(T, "lightmapIndex", &land)?.as_i32()? == want);
        }
    }
    if r.version.starts_with("5.0.") || r.version.starts_with("5.1.") {
        const E: &str = "UnityEngine.AreaEffector2D";
        let (go, _, _) = r.object("wind")?;
        let effector = r.component(go, E)?;
        r.call(E, "set_forceDirection", &["float"], &[effector.clone(), Value::F32(72.)])?;
        ensure!(matches!(r.get(E, "forceAngle", &effector)?, Value::F32(72.)));
        r.call(E, "set_forceAngle", &["float"], &[effector.clone(), Value::F32(95.)])?;
        ensure!(matches!(r.get(E, "forceDirection", &effector)?, Value::F32(95.)));
    }
    Ok(())
}

#[test]
#[ignore = "requires a 5.2 through 5.6 desktop UnityEngine.dll"]
fn original_five_service_settings() -> anyhow::Result<()> {
    let mut r = Rig::open()?;
    let mut properties = 0;
    for ty in ["UnityEngine.Advertisements.UnityAdsManager", "UnityEngine.Analytics.UnityAnalyticsManager",
        "UnityEngine.Connect.UnityAdsSettings", "UnityEngine.Connect.UnityAnalyticsSettings",
        "UnityEngine.Connect.UnityPurchasingSettings", "UnityEngine.Connect.CrashReportingSettings"] {
        for field in ["enabled", "testMode", "initializeOnStartup", "testConfigUrl", "testEventUrl", "eventUrl"] {
            let set = format!("set_{field}");
            if !r.declares(ty, &set, 1) { continue; }
            for i in [1, 0] {
                let string = field.ends_with("Url");
                let input = format!("https://example.invalid/{field}/{i}");
                let arg = if string { Value::Object(r.vm.string(&input)?) } else { Value::I32(i) };
                r.call(ty, &set, &[if string {"string"} else {"bool"}], &[arg])?;
                let got = r.call(ty, &format!("get_{field}"), &[], &[])?.context("setting")?;
                if string { ensure!(crate::native::text(&r.vm,&got)? == input); }
                else { ensure!(got.as_i32()? == i); }
            }
            properties += 1;
        }
    }
    ensure!(properties >= 3);
    let modern = r.version.starts_with("5.5.") || r.version.starts_with("5.6.");
    let ads = if modern { "UnityEngine.Connect.UnityAdsSettings" } else { "UnityEngine.Advertisements.UnityAdsManager" };
    ensure!(r.declares(ads, "SetGameId", 2));
    {
        for p in [8, 11, 2] {
            let arg = Value::Object(r.vm.string(&format!("23{p}"))?);
            r.call(ads, "SetGameId", &["RuntimePlatform","string"], &[Value::I32(p),arg])?;
            r.call(ads, "SetPlatformEnabled", &["RuntimePlatform","bool"], &[Value::I32(p),Value::I32(1)])?;
        }
        r.call(ads, "SetPlatformEnabled", &["RuntimePlatform","bool"], &[Value::I32(8),Value::I32(0)])?;
        for (p, id, enabled) in [(8,"238",0),(11,"2311",1),(2,"",i32::from(modern))] {
            let got = r.call(ads, "GetGameId", &["RuntimePlatform"], &[Value::I32(p)])?.context("id")?;
            ensure!(crate::native::text(&r.vm,&got)? == id);
            ensure!(r.call(ads, "IsPlatformEnabled", &["RuntimePlatform"], &[Value::I32(p)])?.context("bit")?.as_i32()? == enabled);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires an original Unity 5.x framework"]
fn original_five_area_force() -> anyhow::Result<()> {
    const RB: &str = "UnityEngine.Rigidbody2D";
    const EF: &str = "UnityEngine.AreaEffector2D";
    const CF: &str = "UnityEngine.ConstantForce2D";
    const COL: &str = "UnityEngine.Collider2D";
    let mut r = Rig::open()?;
    let (wind, _, _) = r.object("wind")?;
    let area = r.component(wind, "UnityEngine.BoxCollider2D")?;
    let ef = r.component(wind, EF)?;
    for key in ["set_isTrigger","set_usedByEffector"] {
        r.call(COL, key, &["bool"], &[area.clone(),Value::I32(1)])?;
    }
    let angle = if r.declares(EF,"set_forceDirection",1) {"set_forceDirection"} else {"set_forceAngle"};
    r.call(EF, angle, &["float"], &[ef.clone(),Value::F32(0.)])?;
    r.call(EF, "set_forceMagnitude", &["float"], &[ef.clone(),Value::F32(20.)])?;
    let (obj, _, _) = r.object("target")?;
    let rb = r.component(obj, RB)?;
    r.component(obj, "UnityEngine.BoxCollider2D")?;
    r.call(RB,"set_gravityScale",&["float"],&[rb.clone(),Value::F32(0.)])?;
    let read = |r: &mut Rig| -> anyhow::Result<glam::Vec2> {
        let v = r.get(RB,"velocity",&rb)?;
        Ok(r.e.layouts.vec2(&mut r.vm,&v)?)
    };
    for _ in 0..3 {ensure!(read(&mut r)? == glam::Vec2::ZERO);}
    super::physics2d::fixed(&r.e, &mut r.vm)?;
    let first=read(&mut r)?;
    ensure!(first.x > 0.01 && first.y.abs()<0.001, "area velocity {first}");
    r.call("UnityEngine.Effector2D","set_colliderMask",&["int"],&[ef,Value::I32(0)])?;
    super::physics2d::fixed(&r.e, &mut r.vm)?;
    let second=read(&mut r)?;
    ensure!((second-first).length()<0.001, "mask did not exclude {first} -> {second}");
    let cf = r.component(obj, CF)?;
    let f = r.e.layouts.new_vec2(&mut r.vm,glam::Vec2::Y*10.)?;
    r.call(CF,"set_force",&["Vector2"],&[cf,f])?;
    super::physics2d::fixed(&r.e, &mut r.vm)?;
    let third=read(&mut r)?;
    ensure!(third.y > 0.01 && (third.x-second.x).abs()<0.001, "steady force {third}");
    Ok(())
}

#[test]
#[ignore = "requires an original Unity 5.0 to 5.5 framework"]
fn original_five_terrain_emission() -> anyhow::Result<()> {
    use crate::native::gfx::MaterialData;
    use glam::Vec4;
    let mut r = Rig::open()?;
    let (obj, _, _) = r.object("lit")?;
    let t = r.component(obj,"UnityEngine.Terrain")?;
    let id = r.e.world()?.id(&t)?;
    let scene = r.e.world()?.go(obj)?.scene;
    const TD: &str = "UnityEngine.TerrainData";
    let ty = r.vm.find_type(r.id, TD)?;
    let d = Value::Object(r.vm.new_object(&ty)?);
    r.call(TD, ".ctor", &[], &[d.clone()])?;
    r.call(TD, "set_heightmapResolution", &["int"], &[d.clone(), Value::I32(65)])?;
    let extent = r.v3(Vec3::new(10.,1.,10.))?;
    r.call(TD,"set_size",&["Vector3"],&[d.clone(),extent])?;
    r.call("UnityEngine.Terrain","set_terrainData",&["TerrainData"],&[t.clone(),d])?;
    let mut block = MaterialData::default();
    block.colors.insert("_EmissionColor".into(),Vec4::X);
    r.e.gfx()?.property_blocks.insert((id,-1),block.into());
    let mut sample = |uv: [f32;4]| -> anyhow::Result<_> {
        let rect=r.e.layouts.new_rect(&mut r.vm,uv)?;
        r.call("UnityEngine.DynamicGI","UpdateMaterialsForTerrain",&["Terrain","Rect"],&[t.clone(),rect])?;
        super::indirect::frame(&r.e)?;
        Ok(r.e.gfx()?.indirect.probe([Vec4::ZERO;3],Vec3::ZERO,scene)[0])
    };
    let half=sample([0.,0.,0.5,1.])?;
    ensure!(half.length()>0.);
    ensure!(sample([1.,0.,1.,1.])?==half);
    ensure!((sample([0.5,0.,0.5,1.])?-2.*half).length()<0.0001);
    Ok(())
}

#[test]
#[ignore = "requires an original 5.x desktop framework"]
fn original_five_billboard_block() -> anyhow::Result<()> {
    use crate::managed::{Fields,Value as Field};
    const BA:&str="UnityEngine.BillboardAsset";
    const PB:&str="UnityEngine.MaterialPropertyBlock";
    let mut r=Rig::open()?;
    let (go, _, _) = r.object("view")?;
    let camera=r.component(go,CAM)?;
    let ty=r.vm.find_type(r.id,BA)?;
    let asset=r.vm.new_object(&ty)?;
    let fields=Fields(vec![
        ("width".into(),Field::Float(3.)), ("height".into(),Field::Float(4.)),
        ("bottom".into(),Field::Float(-1.)),
        ("imageTexCoords".into(),Field::Array(vec![Field::Floats(vec![0.,0.,1.,1.])])),
    ]);
    super::material::new_asset(&r.e,&mut r.vm,asset,226,"tree",fields)?;
    let ty=r.vm.find_type(r.id,PB)?;
    let block=Value::Object(r.vm.new_object(&ty)?);
    r.call(PB,".ctor",&[],&[block.clone()])?;
    let mut types=vec!["MaterialPropertyBlock","Camera"];
    let mut args=vec![Value::Object(asset),block.clone(),camera];
    let scale=r.declares(BA,"MakeMaterialProperties",5);
    if scale {
        types.extend(["float";3]);
        args.extend([Value::F32(0.5),Value::F32(1.),Value::F32(2.)]);
    }
    r.call(BA,"MakeMaterialProperties",&types,&args)?;
    let (_,data)=super::renderer::block(&r.e,&mut r.vm,&block)?;
    let key=if scale || r.version.starts_with("5.2.") {"_TreeSize0"} else {"unity_BillboardSize"};
    ensure!(data.colors[key]==glam::Vec4::new(3.,4.,-1.,0.));
    ensure!(data.colors.contains_key("_InstanceData")==scale);
    Ok(())
}

#[test]
#[ignore = "requires an original 5.5 framework"]
fn original_five_sampler_streams() -> anyhow::Result<()> {
    const P:&str="UnityEngine.Profiling.Profiler";
    const S:&str="UnityEngine.Profiling.Sampler";
    const R:&str="UnityEngine.ParticleSystemRenderer";
    let mut r=Rig::open()?;
    let key=Value::Object(r.vm.string("walk")?);
    ensure!(r.call(P,"GetSampler",&["string"],&[key.clone()])?.context("missing")?.is_null());
    r.call(P,"set_enabled",&["bool"],&[Value::I32(1)])?;
    let measure = |r:&mut Rig| -> anyhow::Result<_> {
        r.call(P,"BeginSample",&["string"],&[key.clone()])?;
        r.call(P,"EndSample",&[],&[])?;
        Ok(super::instrument::sampler55::calls(&r.e,"walk")?)
    };
    ensure!(measure(&mut r)?==Some(1));
    let handle=r.call(P,"GetSampler",&["string"],&[key.clone()])?.context("handle")?;
    let name=r.get(S,"name",&handle)?;
    ensure!(crate::native::text(&r.vm,&name)?=="walk");
    r.call(P,"SetSamplersEnabled",&["bool"],&[Value::I32(0)])?;
    ensure!(r.get(S,"enabled",&handle)?.as_i32()?==0);
    ensure!(measure(&mut r)?==Some(1));
    r.call(S,"set_enabled",&["bool"],&[handle,Value::I32(1)])?;
    ensure!(measure(&mut r)?==Some(2));
    let names=r.call(P,"GetSamplerNames",&[],&[])?.context("names")?;
    ensure!(r.vm.array_values(&names)?.len()==1);
    let (id,_,_)=r.object("particles")?;
    let renderer=r.component(id,R)?;
    for (op,bits,want) in [("DisableVertexStreams",i32::MAX,0),("EnableVertexStreams",0x811,0x811),
        ("EnableVertexStreams",0x220,0xa31),("DisableVertexStreams",0x800,0x231)] {
        r.call(R,op,&["ParticleSystemVertexStreams"],&[renderer.clone(),Value::I32(bits)])?;
        for filter in [0x1ff,i32::MAX] {
            let got=r.call(R,"GetEnabledVertexStreams",&["ParticleSystemVertexStreams"],&[renderer.clone(),Value::I32(filter)])?;
            ensure!(got.context("streams")?.as_i32()?==want & filter);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires an original 5.4 framework"]
fn original_five_shader_tier() -> anyhow::Result<()> {
    let mut r=Rig::open()?;
    for tier in [1,0,2] {
        r.call("UnityEngine.Shader","set_globalShaderHardwareTier",&["ShaderHardwareTier"],&[Value::I32(tier)])?;
        let got=r.call("UnityEngine.Shader","get_globalShaderHardwareTier",&[],&[])?.context("tier")?;
        ensure!(got.as_i32()?==tier && r.e.settings()?.graphics_tier==tier);
    }
    Ok(())
}

#[test]
#[ignore = "requires an original 5.5 or 5.6 UnityEngine.dll"]
fn original_five_instanced_draws() -> anyhow::Result<()> {
    use crate::native::gfx::{MeshData,SubMesh};
    let mut r=Rig::open()?;
    const G:&str="UnityEngine.Graphics";
    let mesh = r.vm.new_object(&r.vm.find_type(r.id,"UnityEngine.Mesh")?)?;
    let mid=super::material::new_asset(&r.e,&mut r.vm,mesh,43,"triangle",Default::default())?;
    let mut data=MeshData::default();
    data.positions=vec![Vec3::ZERO,Vec3::X,Vec3::Y];
    data.submeshes.push(SubMesh{indices:vec![0,1,2],topology:0,base_vertex:0});
    r.e.gfx()?.store_mesh(mid,data);
    let material=r.vm.new_object(&r.vm.find_type(r.id,"UnityEngine.Material")?)?;
    super::material::new_asset(&r.e,&mut r.vm,material,21,"leaves",Default::default())?;
    let (id,_,_)=r.object("view")?;
    let camera=r.component(id,CAM)?;
    let camera_id=r.e.world()?.id(&camera)?;
    let ty=r.vm.find_type(r.id,"UnityEngine.Matrix4x4")?;
    let transforms=[glam::Mat4::IDENTITY,glam::Mat4::from_translation(Vec3::Y)];
    for list in [false,true] {
        if list && !r.version.starts_with("5.5.") {continue}
        let matrices=transforms.iter().map(|m|r.e.layouts.new_mat4(&mut r.vm,*m)).collect::<Result<Vec<_>,_>>()?;
        let mut args=vec![Value::Object(mesh),Value::I32(0),Value::Object(material)];
        let method=if list{
            let mut lt=r.vm.builtin("System.Collections.Generic.List`1");
            lt.generic_args=vec![ty.clone()].into();
            args.push(Value::Object(r.vm.new_list(&lt,matrices)?));
            "Internal_DrawMeshInstancedList"
        }else{
            args.push(Value::Object(r.vm.new_array(ty.clone(),matrices)?));
            args.push(Value::I32(1));
            "Internal_DrawMeshInstanced"
        };
        args.extend([Value::Null,Value::I32(3),Value::I32(0),Value::I32(7),camera.clone()]);
        let entry=r.vm.find_method(r.id,G,method,args.len())?;
        r.vm.invoke(entry,&args)?;
        let draws=std::mem::take(&mut r.e.gfx()?.draw_queue);
        ensure!(draws.len()==if list {2}else{1});
        for (d,m) in draws.iter().zip(transforms) {
            ensure!(d.matrix==m && d.layer==7 && d.camera==Some(camera_id));
            let inst=d.instance.as_ref().context("instance")?;
            ensure!(inst.casting==3 && !inst.receive);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires an original Unity 5.6 framework"]
fn original_five_handle_generations() -> anyhow::Result<()> {
    const H: &str = "UnityEngine.AtomicSafetyHandle";
    let mut r = Rig::open()?;
    let h = r.call(H, "Create", &[], &[])?.context("handle")?;
    let primary = byref(&mut r, H, &h)?;
    let secondary = byref(&mut r, H, &h)?;
    r.vm.invoke_static(r.id, H, "UseSecondaryVersion", &[secondary.clone()])?;
    let old = crate::native::math::deref(&r.vm, &secondary)?;
    r.vm.invoke_static(r.id, H, "CheckReadAndThrow", &[old.clone()])?;
    r.vm.invoke_static(r.id, H, "BumpSecondaryVersion", &[primary.clone()])?;
    r.vm.invoke_static(r.id, H, "CheckWriteAndThrow", &[h.clone()])?;
    let fails = |e: crysirror_dotnet::clr::Error| {
        matches!(e,
        crysirror_dotnet::clr::Error::Managed {type_name,..} if type_name=="System.InvalidOperationException")
    };
    ensure!(fails(
        r.vm.invoke_static(r.id, H, "CheckReadAndThrow", &[old])
            .unwrap_err()
    ));
    r.vm.invoke_static(r.id, H, "PrepareUndisposable", &[primary.clone()])?;
    ensure!(fails(
        r.vm.invoke_static(r.id, H, "CheckDeallocateAndThrow_Injected", &[primary])
            .unwrap_err()
    ));
    r.vm.invoke_static(r.id, H, "Release", &[h.clone()])?;
    let fresh = r
        .call(H, "Create", &[], &[])?
        .context("second generation")?;
    r.vm.invoke_static(r.id, H, "CheckReadAndThrow", &[fresh.clone()])?;
    ensure!(fails(
        r.vm.invoke_static(r.id, H, "CheckWriteAndThrow", &[h])
            .unwrap_err()
    ));
    r.vm.invoke_static(r.id, H, "Release", &[fresh])?;
    Ok(())
}

#[test]
#[ignore = "requires original Unity 5.2 through 5.5 Win64 assemblies"]
fn original_five_hdr_path() -> anyhow::Result<()> {
    let mut r = Rig::open()?;
    let (go, _, _) = r.object("camera")?;
    let camera = r.component(go, CAM)?;
    for (aa, path, count) in [(0, 1, 0), (4, 1, 1), (4, 3, 0), (2, 1, 1), (0, 1, 0)] {
        r.call(
            "UnityEngine.QualitySettings",
            "set_antiAliasing",
            &["int"],
            &[Value::I32(aa)],
        )?;
        r.call(
            CAM,
            "set_renderingPath",
            &["RenderingPath"],
            &[camera.clone(), Value::I32(path)],
        )?;
        let out = r
            .call(CAM, "GetHDRWarnings", &[], &[camera.clone()])?
            .context("warnings")?;
        let warnings = r.vm.array_values(&out)?;
        ensure!(
            warnings.len() == count,
            "aa={aa} path={path} warnings={warnings:?}"
        );
        if count != 0 {
            ensure!(crate::native::text(&r.vm, &warnings[0])?.contains("Forward Rendering Path"));
        }
    }
    const A: &str = "UnityEngine.Advertisements.UnityAdsInternal";
    if !r.version.starts_with("5.5.") {
        let s = Value::Object(r.vm.string("test")?);
        r.vm.invoke_static(r.id, A, "RegisterNative", &[])?;
        r.vm.invoke_static(r.id, A, "SetLogLevel", &[Value::I32(2)])?;
        r.vm.invoke_static(r.id, A, "SetCampaignDataURL", &[s.clone()])?;
        r.vm.invoke_static(
            r.id,
            A,
            "Init",
            &[s.clone(), Value::I32(1), Value::I32(1), s.clone()],
        )?;
        ensure!(
            r.vm.invoke_static(r.id, A, "CanShowAds", &[s.clone()])?
                .context("availability")?
                .as_i32()?
                == 0
        );
        ensure!(
            r.vm.invoke_static(r.id, A, "Show", &[s.clone(), s.clone(), s])?
                .context("show")?
                .as_i32()?
                == 0
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires original 5.6 Win64 assemblies"]
fn original_five_input_queue() -> anyhow::Result<()> {
    use super::runtime::native_events;
    const TY: &str = "UnityEngineInternal.Input.NativeInputSystem";
    const EV: &str = "UnityEngineInternal.Input.NativeInputEvent";
    let mut r = Rig::open()?;
    let settings = "UnityEngine.PlayerSettings";
    super::auto::static_fields(&r.e, settings)?;
    super::auto::store(
        &r.e,
        settings,
        None,
        "enableNewInputSystem",
        crate::managed::Value::Bool(true),
    )?;
    ensure!(
        r.call(TY, "get_enabled", &[], &[])?
            .context("enabled")?
            .as_i32()?
            == 1
    );
    ensure!(
        r.call(TY, "get_zeroEventTime", &[], &[])?
            .context("epoch")?
            .as_f64()?
            == 0.
    );
    native_events::controller(&r.e, &mut r.vm, "test stick")?;
    let desc =
        r.vm.invoke_static(r.id, TY, "GetDeviceConfiguration", &[Value::I32(1)])?
            .context("info")?;
    ensure!(crate::native::text(&r.vm, &desc)?.contains("test stick"));
    ensure!(
        r.vm.invoke_static(
            r.id,
            TY,
            "GetControlConfiguration",
            &[Value::I32(1), Value::I32(-1)]
        )? == Some(Value::Null)
    );
    r.vm.invoke_static(r.id, TY, "SetPollingFrequency", &[Value::F32(60.)])?;
    let packet = super::text::make_struct(
        &r.e,
        &mut r.vm,
        EV,
        &[
            ("type", Value::I32(3)),
            ("sizeInBytes", Value::I32(24)),
            ("time", Value::F64(1.5)),
            ("deviceId", Value::I32(17)),
        ],
    )?;
    let p = byref(&mut r, EV, &packet)?;
    r.vm.invoke_static(r.id, TY, "SendInput", &[p.clone()])?;
    ensure!(crate::native::math::deref(&r.vm, &p)? == packet);
    native_events::phase(&r.e, &mut r.vm, 1)?;
    native_events::legacy_end_phase(&r.e, &mut r.vm, 16)?;
    Ok(())
}

fn compile_harness(r: &mut Rig, name: &str) -> anyhow::Result<usize> {
    let dir = PathBuf::from(env::var_os("UNITY_FRAMEWORK_DIR").context("framework")?);
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(format!("{name}.cs"));
    let path = env::temp_dir().join(format!("crys-{name}-{}.dll", std::process::id()));
    let mut compiler = std::process::Command::new("mcs");
    if r.version.starts_with("5.2.") || r.version.starts_with("5.3.") {
        compiler.arg("-define:REFERENCE");
    }
    let build = compiler
        .arg("-target:library")
        .arg(format!("-r:{}", dir.join("UnityEngine.dll").display()))
        .arg(format!("-out:{}", path.display()))
        .arg(src)
        .output()?;
    ensure!(
        build.status.success(),
        "{} {}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let assembly = fs::read(&path);
    fs::remove_file(path)?;
    Ok(r.vm.load_assembly(&assembly?)?)
}

#[test]
#[ignore = "requires original 5.6 Win64 assemblies and mcs"]
fn original_five_culling_pipeline() -> anyhow::Result<()> {
    let mut r = Rig::open()?;
    let probe = compile_harness(&mut r, "LegacyCull56")?;
    let (go, _, t) = r.object("SRP")?;
    let camera = r.component(go, CAM)?;
    let p = r.v3(Vec3::new(2., 1., -4.))?;
    r.call(T, "set_position", &["Vector3"], &[t, p])?;
    for lights in 0..=1 {
        if lights > 0 {
            let (lamp, _, _) = r.object("sun")?;
            let light = r.component(lamp, "UnityEngine.Light")?;
            r.call(
                "UnityEngine.Light",
                "set_type",
                &["LightType"],
                &[light, Value::I32(1)],
            )?;
        }
        let actual =
            r.vm.invoke_static(probe, "CryCull56", "Run", &[camera.clone()])?
                .context("visible light count")?
                .as_i32()?;
        ensure!(actual == lights, "expected {lights} lights, saw {actual}");
        let err =
            r.vm.invoke_static(probe, "CryCull56", "Expired", &[])
                .unwrap_err();
        ensure!(
            err.to_string().contains("expired ScriptableRenderContext"),
            "{err}"
        );
    }
    let shader_ty = r.vm.find_type(r.id, "UnityEngine.Shader")?;
    let shader = r.vm.new_object(&shader_ty)?;
    super::material::new_asset(
        &r.e,
        &mut r.vm,
        shader,
        48,
        "Unlit/Color",
        Default::default(),
    )?;
    let renderer =
        r.vm.invoke_static(probe, "CryCull56", "MakeTriangle", &[])?
            .unwrap();
    let id = r.e.world()?.id(&renderer)?;
    let cam = r.e.world()?.id(&camera)?;
    for included in [true, false] {
        if !included {
            r.vm.invoke_static(probe, "CryCull56", "Exclude", &[])?;
        }
        super::srp::run(&r.e, &mut r.vm)?;
        let g = r.e.gfx()?;
        let ids = g
            .srp
            .submitted
            .order
            .get(&cam)
            .context("camera submission")?;
        ensure!(
            ids.contains(&id) == included,
            "renderer {id} expected inclusion {included}, submitted {ids:?}"
        );
    }
    r.vm.invoke_static(probe, "CryCull56", "Clear", &[])?;
    super::srp::run(&r.e, &mut r.vm)?;
    ensure!(!r.e.gfx()?.srp.active);
    Ok(())
}

#[test]
#[ignore = "requires an original Unity 5.1-5.3 framework; memory-only storage and HTTP"]
fn original_five_cloud() -> anyhow::Result<()> {
    use crysirror_core::{
        path::{Mount, VfsPath},
        service::{ClientStorage, HttpMethod, HttpRequestJob, HttpRequestState, HttpResponse},
        state::ClientId,
    };
    use std::{
        collections::BTreeMap,
        sync::{Arc, Mutex},
    };
    #[derive(Default)]
    struct Memory(Mutex<BTreeMap<VfsPath, Vec<u8>>>);
    impl ClientStorage for Memory {
        fn read(&self, p: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            self.0
                .lock()
                .unwrap()
                .get(p)
                .cloned()
                .ok_or(crysirror_core::Error::NotFound)
        }
        fn write_atomic(&self, p: &VfsPath, bytes: &[u8]) -> crysirror_core::Result<()> {
            assert_eq!(p.mount(), Mount::Save);
            self.0.lock().unwrap().insert(p.clone(), bytes.to_vec());
            Ok(())
        }
        fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
            Err(crysirror_core::Error::ReadOnly)
        }
        fn list(&self, _: Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
            Ok(vec![])
        }
    }
    struct Reply;
    impl HttpRequestJob for Reply {
        fn client(&self) -> ClientId {
            ClientId(1)
        }
        fn poll(&mut self) -> crysirror_core::Result<HttpRequestState> {
            Ok(HttpRequestState::Ready(HttpResponse {
                status: 200,
                headers: vec![],
                body: b"download".to_vec(),
            }))
        }
    }
    const C: &str = "UnityEngine.Cloud.Service.CloudService";
    let storage = Arc::new(Memory::default());
    let mut r = Rig::with_storage(Some(storage.clone()))?;
    let old = r.version.starts_with("5.1.");
    let svc = if old {
        r.call(C, "GetAnalyticsCloudService", &[], &[])?
            .context("analytics")?
    } else {
        let ty = r.vm.find_type(r.id, C)?;
        let v = Value::Object(r.vm.new_object(&ty)?);
        r.call(
            C,
            ".ctor",
            &["CloudServiceType"],
            &[v.clone(), Value::I32(1)],
        )?;
        v
    };
    let _root = r.vm.root(svc.as_object()?)?;
    let s = |r: &mut Rig, v: &str| -> anyhow::Result<Value> { Ok(Value::Object(r.vm.string(v)?)) };
    let call = |r: &mut Rig, name: &str, params: &[Value]| -> anyhow::Result<Value> {
        let m = r.vm.find_method(r.id, C, name, params.len())?;
        let mut a = vec![svc.clone()];
        a.extend_from_slice(params);
        Ok(r.vm.invoke(m, &a)?.unwrap_or(Value::Null))
    };
    let project = s(&mut r, "qa")?;
    let file = s(&mut r, "local")?;
    let data = s(&mut r, "日本語")?;
    let event = s(&mut r, "42")?;
    let flag = Value::I32(1);
    ensure!(call(&mut r, "QueueEvent", &[event.clone(), flag.clone()])? == Value::I32(0));
    for want in [1, 0] {
        ensure!(call(&mut r, "Initialize", &[project.clone()])? == Value::I32(want));
    }
    let path = call(&mut r, "get_serviceFolderName", &[])?;
    ensure!(crate::native::text(&r.vm, &path)? == "C:/save/Unity/qa/Analytics");
    ensure!(call(&mut r, "RestoreFile", &[file.clone()])?.is_null());
    let escape = s(&mut r, "../other")?;
    ensure!(call(&mut r, "SaveFile", &[escape, data.clone()])? == Value::I32(0));
    ensure!(call(&mut r, "SaveFile", &[file.clone(), data])? == Value::I32(1));
    let stored = call(&mut r, "RestoreFile", &[file.clone()])?;
    ensure!(crate::native::text(&r.vm, &stored)? == "日本語");
    ensure!(
        call(
            &mut r,
            "StartEventHandler",
            &[project, Value::I32(4), Value::I32(60)]
        )? == Value::I32(1)
    );
    ensure!(call(&mut r, "PauseEventHandler", &[flag.clone()])? == Value::I32(1));
    ensure!(call(&mut r, "PauseEventHandler", &[flag.clone()])? == Value::I32(0));
    ensure!(call(&mut r, "QueueEvent", &[event, flag])? == Value::I32(1));
    let cfg =
        r.vm.find_type(r.id, "UnityEngine.Cloud.Service.CloudServiceConfig")?;
    let obj = r.vm.new_object(&cfg)?;
    for (field, value) in [
        ("m_EventsEndPoint", "https://test.invalid/events"),
        ("m_SessionHeaderName", "session"),
        ("m_EventsHeaderName", "events"),
    ] {
        let v = s(&mut r, value)?;
        r.vm.set_field(obj, field, v)?;
    }
    r.vm.set_field(obj, "m_MaxNumberOfEventInGroup", Value::I32(4))?;
    let start = [Value::Object(obj), Value::Null];
    ensure!(call(&mut r, "InternalStartEventDispatcher", &start)? == Value::I32(1));
    ensure!(call(&mut r, "PauseEventDispatcher", &[])? == Value::I32(1));
    let pool = crysirror_tasks::TaskPool::new("cloud-test", 1, 1)?;
    super::web::poll(&r.e, &mut r.vm, &mut |_| panic!("paused dispatch"), &pool)?;
    ensure!(call(&mut r, "InternalStartEventDispatcher", &start)? == Value::I32(1));
    if !old {
        call(&mut r, "ResetNetworkRetryIndex", &[])?;
    }
    let remote = s(&mut r, "https://test.invalid/asset")?;
    ensure!(
        call(
            &mut r,
            "InternalSaveFileFromServer",
            &[file.clone(), remote, Value::Null, Value::Null, Value::Null]
        )? == Value::I32(1)
    );
    let mut requests = Vec::new();
    super::web::poll(
        &r.e,
        &mut r.vm,
        &mut |req| {
            requests.push(req);
            Ok(Box::new(Reply))
        },
        &pool,
    )?;
    ensure!(requests.len() == 2);
    let post = requests
        .iter()
        .find(|r| r.method == HttpMethod::Post)
        .context("POST")?;
    let body: serde_json::Value = serde_json::from_slice(&post.body)?;
    ensure!(body["session"] == "qa" && body["events"][0] == 42);
    let stored = call(&mut r, "RestoreFile", &[file])?;
    ensure!(crate::native::text(&r.vm, &stored)? == "download");
    for method in ["StopEventHandler", "StopEventDispatcher"] {
        for want in [1, 0] {
            ensure!(call(&mut r, method, &[])? == Value::I32(want));
        }
    }
    if old {
        ensure!(call(&mut r, "Close", &[])? == Value::I32(1));
    } else {
        call(&mut r, "Dispose", &[])?;
    }
    Ok(())
}

#[test]
#[ignore = "requires original Unity 5.1-5.5 engine DLL"]
fn original_five_providerless_vr() -> anyhow::Result<()> {
    let mut r = Rig::open()?;
    let vr = "UnityEngine.VR.VRSettings";
    let named = r.declares(vr, "get_loadedDeviceName", 0);
    if r.declares(vr, "set_loadedDevice", 1) {
        for id in [3, 0] {
            r.call(vr, "set_loadedDevice", &["VRDeviceType"], &[Value::I32(id)])?;
            ensure!(
                r.call(vr, "get_loadedDevice", &[], &[])?
                    .unwrap()
                    .as_i32()?
                    == if named { 5 } else { 0 }
            );
        }
    }
    if named {
        ensure!(
            r.call("UnityEngine.VR.VRStats", "get_gpuTimeLastFrame", &[], &[])?
                .unwrap()
                .as_f32()?
                == 0.
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires original 5.4 player framework"]
fn original_five_request_flags() -> anyhow::Result<()> {
    let mut r = Rig::open()?;
    let bytes = Value::Object(r.vm.new_byte_array(vec![0, 1, 2])?);
    let request = r
        .call(
            "UnityEngine.AssetBundle",
            "LoadFromMemoryAsync",
            &["byte[]"],
            &[bytes],
        )?
        .context("request")?;
    let class = "UnityEngine.AssetBundleCreateRequest";
    ensure!(r.get(class, "compatibilityChecks", &request)?.as_i32()? == 3);
    let setter =
        r.vm.find_method(r.id, class, "set_compatibilityChecks", 1)?;
    let ptr =
        r.vm.get_field(request.as_object()?, "m_Ptr")?
            .as_native_int()?;
    for bits in [2, 7, 0, 0x102] {
        r.vm.invoke(setter.clone(), &[request.clone(), Value::I32(bits)])?;
        ensure!(r.get(class, "compatibilityChecks", &request)?.as_i32()? == bits);
        ensure!(r.e.with_op(ptr, |op| op.skip_bundle_checks)? == (bits & 1 == 0));
        ensure!(r.get(class, "assetBundle", &request)?.is_null());
    }
    Ok(())
}

#[test]
#[ignore = "requires original Unity 5.4/5.5 engine DLL"]
fn original_five_custom_node() -> anyhow::Result<()> {
    let mut r = Rig::open()?;
    let api = "UnityEngine.Experimental.Director.Playables";
    let ty = r.vm.find_type(
        r.id,
        "UnityEngine.Experimental.Director.CustomAnimationPlayable",
    )?;
    let t = Value::Object(r.vm.type_object(&ty)?);
    let p = "UnityEngine.Experimental.Director.Playable";
    r.call(api, "BeginIgnoreAllocationTracker", &[], &[])?;
    let script = r
        .call(p, "InternalCreate", &["Type"], &[t])?
        .context("script")?;
    r.call(api, "EndIgnoreAllocationTracker", &[], &[])?;
    let wrapper = r.vm.get_field(script.as_object()?, "handle")?;
    let node = super::extras::get_field(&r.vm, &wrapper, "handle")?;
    let h = super::playables::handle_value(&r.vm, &node)?;
    ensure!(h != 0 && super::playables::playable_exists(h)?);
    let slot = byref(&mut r, p, &node)?;
    r.call(p, "Destroy", &[], &[slot])?;
    ensure!(!super::playables::playable_exists(h)?);
    Ok(())
}

#[test]
#[ignore = "requires Unity 5.4/5.5 engine DLL"]
fn original_five_block_buffers() -> anyhow::Result<()> {
    let mut r = Rig::open()?;
    let pb = "UnityEngine.MaterialPropertyBlock";
    let cb = "UnityEngine.ComputeBuffer";
    let mut new = |class: &str| -> anyhow::Result<Value> {
        let ty = r.vm.find_type(r.id, class)?;
        Ok(Value::Object(r.vm.new_object(&ty)?))
    };
    let block = new(pb)?;
    let buf = new(cb)?;
    r.call(pb, ".ctor", &[], &[block.clone()])?;
    r.call(
        cb,
        ".ctor",
        &["int", "int"],
        &[buf.clone(), Value::I32(2), Value::I32(4)],
    )?;
    let ptr = r.vm.get_field(buf.as_object()?, "m_Ptr")?.as_native_int()?;
    ensure!(ptr != 0);
    for (value, expected) in [(buf.clone(), ptr), (Value::Null, 0)] {
        r.call(
            pb,
            "SetBuffer",
            &["int", "ComputeBuffer"],
            &[block.clone(), Value::I32(42), value],
        )?;
        ensure!(r.get(pb, "isEmpty", &block)?.as_i32()? == 0);
        ensure!(
            super::renderer::block(&r.e, &mut r.vm, &block)?
                .1
                .compute_buffers
                .get(&42)
                == Some(&expected)
        );
    }
    r.call(cb, "Release", &[], &[buf])?;
    r.call(pb, "Clear", &[], &[block.clone()])?;
    ensure!(r.get(pb, "isEmpty", &block)?.as_i32()? == 1);
    Ok(())
}

#[test]
#[ignore = "requires Unity 5.6"]
fn original_five_dual_clip() -> anyhow::Result<()> {
    use glam::{Mat4, Vec2};
    let mut r = Rig::open()?;
    let c = "UnityEngine.GUIClip";
    let clip =
        r.e.layouts
            .new_mat4(&mut r.vm, Mat4::from_translation(Vec3::new(25., 10., 0.)))?;
    let obj =
        r.e.layouts
            .new_mat4(&mut r.vm, Mat4::from_translation(Vec3::new(20., 10., 0.)))?;
    let mask = r.e.layouts.new_rect(&mut r.vm, [0., 0., 10., 10.])?;
    let rect = r.e.layouts.new_rect(&mut r.vm, [0., 0., 100., 100.])?;
    let zero = r.e.layouts.new_vec2(&mut r.vm, Vec2::ZERO)?;
    let set = [clip, obj, mask];
    let probe = |r: &Rig, x: f32| {
        super::imgui::test_hooks::clipped_quad(&r.e, [0., 0., 20., 20.], Vec2::new(x, 85.))
    };
    r.vm.invoke_static(r.id, c, "SetTransform", &set)?;
    ensure!(probe(&r, 5.)?.1);
    r.vm.invoke_static(
        r.id,
        c,
        "Internal_Push",
        &[rect, zero.clone(), zero, Value::I32(0)],
    )?;
    r.vm.invoke_static(r.id, c, "SetTransform", &set)?;
    let (p, hit) = probe(&r, 27.)?;
    ensure!(hit && !probe(&r, 21.)?.1 && !probe(&r, 36.)?.1 && p.len() == 4);
    ensure!(
        p.iter()
            .all(|p| [25., 35.].contains(&p.x) && [80., 90.].contains(&p.y))
    );
    r.vm.invoke_static(r.id, c, "Internal_Pop", &[])?;
    ensure!(probe(&r, 5.)?.1 && !probe(&r, 27.)?.1);
    Ok(())
}

#[test]
#[ignore = "requires Unity 5.6"]
fn original_five_resolver() -> anyhow::Result<()> {
    use crate::managed::{Fields, Value as F};
    use crysirror_dotnet::clr::value::ManagedByRef;
    let mut r = Rig::open()?;
    let (id, target, _) = r.object("Target")?;
    let owner = r.component(id, CAM)?;
    let table = r.e.world()?.id(&owner)?;
    let row = |key: &str, value: crate::PPtr| {
        F::Struct(Fields(vec![
            ("first".into(), F::String(key.to_owned())),
            ("second".into(), F::PPtr(value)),
        ]))
    };
    let entries = vec![
        row(
            "actor",
            crate::PPtr {
                file_id: super::props::INSTANCE_FILE,
                path_id: id as i64,
            },
        ),
        row("empty", Default::default()),
    ];
    super::props::update_fields(&r.e, table, |f| {
        super::props::set_field(
            f,
            "m_ExposedReferences",
            F::Struct(Fields(vec![("m_References".into(), F::Array(entries))])),
        )
    })?;
    let boolean = r.vm.builtin("System.Boolean");
    let valid = r.vm.new_array(boolean, vec![Value::I32(0)])?;
    let out = ManagedByRef::ArrayElement {
        array: valid,
        index: 0,
    };
    for (key, expected, found) in [
        ("actor", target, 1),
        ("absent", Value::Null, 0),
        ("empty", Value::Null, 1),
    ] {
        let s = r.e.string(&mut r.vm, key)?.unwrap();
        let name =
            r.vm.invoke_static(
                r.id,
                "UnityEngine.PropertyNameUtils",
                "PropertyNameFromString",
                &[s],
            )?
            .unwrap();
        let value =
            r.vm.invoke_static(
                r.id,
                "UnityEngine.ExposedPropertyResolver",
                "ResolveReferenceInternal",
                &[
                    Value::NativeInt(table as isize),
                    name,
                    Value::ByRef(out.clone()),
                ],
            )?
            .unwrap();
        ensure!(
            value == expected && r.vm.read_byref(&out)?.as_i32()? == found,
            "{key} {value:?}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires original Unity 5.2-5.6 assemblies and mcs"]
fn original_five_render_events() -> anyhow::Result<()> {
    let mut r = Rig::open()?;
    let probe = compile_harness(&mut r, "LegacyRenderEvent")?;
    let ty = "LegacyRenderEvent";
    r.vm.invoke_static(probe, ty, "Queue", &[])?;
    ensure!(
        r.vm.invoke_static(probe, ty, "Result", &[])?
            .unwrap()
            .as_i32()?
            == 0
    );
    super::graphics::render_events(&r.e, &mut r.vm)?;
    ensure!(
        r.vm.invoke_static(probe, ty, "Result", &[])?
            .unwrap()
            .as_i32()?
            == 72
    );
    for bad in ["Wrong", "Unknown"] {
        ensure!(r.vm.invoke_static(probe, ty, bad, &[]).is_err());
    }
    super::graphics::render_events(&r.e, &mut r.vm)?;
    ensure!(
        r.vm.invoke_static(probe, ty, "Result", &[])?
            .unwrap()
            .as_i32()?
            == 72
    );
    Ok(())
}

#[test]
#[ignore = "requires original Unity 5.5/5.6 assemblies"]
fn original_five_mesh_views() -> anyhow::Result<()> {
    const M: &str = "UnityEngine.Mesh";
    let mut r = Rig::open()?;
    let ty = r.vm.find_type(r.id, M)?;
    let obj = Value::Object(r.vm.new_object(&ty)?);
    r.call(M, ".ctor", &[], &[obj.clone()])?;
    let vertex = r.vm.find_type(r.id, "UnityEngine.Vector3")?;
    let points = vec![r.v3(Vec3::X)?, r.v3(Vec3::Y)?, r.v3(Vec3::Z)?];
    let array = Value::Object(r.vm.new_array(vertex, points)?);
    let set = r.vm.find_method(r.id, M, "set_vertices", 1)?;
    r.vm.invoke(set.clone(), &[obj.clone(), array.clone()])?;
    let int = r.vm.builtin("System.Int32");
    let indices =
        r.vm.new_array(int, vec![Value::I32(0), Value::I32(2), Value::I32(1)])?;
    r.call(
        M,
        "set_triangles",
        &["int[]"],
        &[obj.clone(), Value::Object(indices)],
    )?;
    let ptr = |r: &mut Rig, s: i32| -> anyhow::Result<usize> {
        Ok(r.call(
            M,
            "GetNativeVertexBufferPtr",
            &["int"],
            &[obj.clone(), Value::I32(s)],
        )?
        .unwrap()
        .as_native_int()? as usize)
    };
    let before = r.vm.resource_usage()?.native_buffer_bytes;
    let a = ptr(&mut r, 0)?;
    ensure!(a != 0 && ptr(&mut r, 0)? == a);
    ensure!(r.vm.read_native(a, 4)? == 1f32.to_le_bytes());
    let b = r
        .call(M, "GetNativeIndexBufferPtr", &[], &[obj.clone()])?
        .unwrap()
        .as_native_int()? as usize;
    ensure!(a != b && r.vm.read_native(b, 6)? == [0, 0, 2, 0, 1, 0]);
    for bad in [-1, 1] {
        ensure!(
            ptr(&mut r, bad)
                .unwrap_err()
                .root_cause()
                .to_string()
                .contains("Invalid buffer index")
        );
    }
    r.vm.invoke(set, &[obj.clone(), array])?;
    super::mesh::release_stale_views(&r.e, &mut r.vm)?;
    ensure!(r.vm.read_native(a, 4).is_err() && r.vm.read_native(b, 2).is_err());
    ensure!(r.vm.resource_usage()?.native_buffer_bytes == before);
    Ok(())
}

#[test]
#[ignore = "requires original Unity 5.2-5.5 assemblies and mcs"]
fn original_five_actor_callbacks() -> anyhow::Result<()> {
    let mut r = Rig::open()?;
    let probe = compile_harness(&mut r, "LegacyDirector")?;
    let (go, _, _) = r.object("Director")?;
    let director = "UnityEngine.Experimental.Director.DirectorPlayer";
    let player = r.component(go, director)?;
    let initial =
        r.vm.invoke_static(probe, "LegacyActor", "StartNode", &[player.clone()])?
            .unwrap()
            .as_i32()?;
    ensure!(initial == 251, "seek/state callback {initial}");
    r.e.clock.lock().unwrap().delta = 0.25;
    for (step, result) in [1275, 2300, 2300].into_iter().enumerate() {
        if step == 2 {
            r.call(director, "Stop", &[], &[player.clone()])?;
        }
        super::playables::frame(&r.e, &mut r.vm)?;
        let actual =
            r.vm.invoke_static(probe, "LegacyActor", "Result", &[])?
                .unwrap()
                .as_i32()?;
        ensure!(actual == result, "expected {result} got {actual}");
    }
    Ok(())
}
