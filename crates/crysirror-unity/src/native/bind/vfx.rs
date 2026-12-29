// SPDX-License-Identifier: MPL-2.0
//! Unity 2019 VFX Graph value ABI. Exposed expression indices live in
//! the asset. The component owns named overrides; event payloads own
//! independent copies of the CPU layout. Callback dispatch lives in spawner.
use super::{
    on, props,
    values::{self, NativeValue},
};
use crate::managed::{Fields, Value as Field};
use crate::native::{
    Engine, R, Shared, host,
    math::{bool_arg, boolean, f32_arg},
};
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::HashMap;

// VFXModule moved its types in 2019.3. The event/value signatures
// survived the move, but event submission and spawner control did not.
fn experimental(version: &str) -> bool {
    version.starts_with("2019.1.") || version.starts_with("2019.2.")
}
fn supported(version: &str) -> bool {
    super::is_2019(version)
        || matches!(
            version.split('.').next(),
            Some("2020" | "2021" | "2022" | "2023" | "6000")
        )
}
macro_rules! owner {
    ($e:expr, $name:literal) => {
        if experimental(&$e.unity_version) {
            concat!("UnityEngine.Experimental.VFX.", $name)
        } else {
            concat!("UnityEngine.VFX.", $name)
        }
    };
}

mod camera;
mod resources;
mod systems;
mod noise_2019;
pub(crate) mod spawner;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
enum Ty {
    Float = 1,
    V2 = 2,
    V3 = 3,
    V4 = 4,
    Int = 5,
    UInt = 6,
    Matrix = 12,
    Bool = 17,
}
const TYPES: [Ty; 8] = [
    Ty::Float,
    Ty::V2,
    Ty::V3,
    Ty::V4,
    Ty::Int,
    Ty::UInt,
    Ty::Matrix,
    Ty::Bool,
];

impl Ty {
    fn api(self) -> &'static str {
        match self {
            Self::Float => "Float",
            Self::V2 => "Vector2",
            Self::V3 => "Vector3",
            Self::V4 => "Vector4",
            Self::Matrix => "Matrix4x4",
            Self::Int => "Int",
            Self::UInt => "UInt",
            Self::Bool => "Bool",
        }
    }
    fn field(self) -> &'static str {
        match self {
            Self::Float => "m_Float",
            Self::V2 => "m_Vector2f",
            Self::V3 => "m_Vector3f",
            Self::V4 => "m_Vector4f",
            Self::Matrix => "m_Matrix4x4f",
            Self::Int => "m_Int",
            Self::UInt => "m_Uint",
            Self::Bool => "m_Bool",
        }
    }
    fn words(self) -> usize {
        match self {
            Self::V2 => 2,
            Self::V3 => 3,
            Self::V4 => 4,
            Self::Matrix => 16,
            _ => 1,
        }
    }
    fn read(self, e: &Engine, vm: &mut Runtime, v: &Value) -> R<Field> {
        Ok(match self {
            Self::Float => Field::Float(f32_arg(v)? as f64),
            Self::Bool => Field::Bool(bool_arg(v)?),
            Self::Int => Field::Int(i64::from(v.as_i32()?)),
            Self::UInt => Field::Int(i64::from(v.as_i32()? as u32)),
            _ => Field::Floats(
                e.layouts
                    .read(vm, &format!("UnityEngine.{}", self.api()), v)?,
            ),
        })
    }
    fn output(self, e: &Engine, vm: &mut Runtime, v: &Field, args: &[Value]) -> R<Option<Value>> {
        let number = || props::num(Some(v)).ok_or_else(|| host("VFX scalar property type"));
        Ok(match self {
            Self::Float => Some(Value::F32(number()? as f32)),
            Self::Bool => boolean(number()? != 0.),
            Self::Int | Self::UInt => Some(Value::I32(number()? as i64 as i32)),
            Self::Matrix if matches!(v, Field::Struct(_)) => {
                // Serialized e00,e01,... are rows. The managed Matrix4x4
                // fields and runtime overrides use column-major order.
                let Field::Struct(matrix) = v else {
                    unreachable!()
                };
                let mut values = [0.; 16];
                for i in 0..4 {
                    for j in 0..4 {
                        values[j * 4 + i] = matrix
                            .float(&format!("e{i}{j}"))
                            .ok_or_else(|| host("malformed VFX matrix"))?
                            as f32;
                    }
                }
                e.layouts
                    .write(vm, "UnityEngine.Matrix4x4", &args[2], &values)?;
                None
            }
            _ => {
                let f = props::floats(Some(v), self.words())
                    .filter(|v| v.len() == self.words())
                    .ok_or_else(|| host("VFX vector property type"))?;
                e.layouts
                    .write(vm, &format!("UnityEngine.{}", self.api()), &args[2], &f)?;
                None
            }
        })
    }
    fn initial(self, data: &[u32]) -> Field {
        match self {
            Self::Float => Field::Float(f32::from_bits(data[0]) as f64),
            Self::Int => Field::Int(i64::from(data[0] as i32)),
            Self::UInt => Field::Int(i64::from(data[0])),
            Self::Bool => Field::Bool(data[0] != 0),
            _ => Field::Floats(data.iter().copied().map(f32::from_bits).collect()),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Attributes {
    asset: Option<i32>,
    values: HashMap<i32, (Ty, Field)>,
}

fn records<'a>(f: &'a Fields, k: &str) -> impl Iterator<Item = &'a Fields> {
    f.array(k).unwrap_or_default().iter().filter_map(|v| {
        if let Field::Struct(f) = v {
            Some(f)
        } else {
            None
        }
    })
}

// VFXMapping was inlined before VFXExposedMapping added a coordinate space.
fn mapping(row: &Fields) -> &Fields {
    row.fields("mapping").unwrap_or(row)
}

fn defaults(infos: &Fields, name: &str, field: &str) -> Option<Field> {
    let index = records(infos, "m_ExposedExpressions")
        .map(mapping)
        .find(|v| v.string("nameId") == Some(name))?
        .int("index")?;
    let group = infos.fields("m_PropertySheet")?.fields(field)?;
    records(group, "m_Array")
        .find(|v| v.int("m_ExpressionIndex") == Some(index))?
        .get("m_Value")
        .cloned()
}

fn fetch(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    key: i32,
    field: &str,
) -> R<Option<(Field, Option<usize>)>> {
    let Some(asset) = props::object_id(e, vm, id, "m_Asset")? else {
        return Ok(None);
    };
    let name = e.gfx()?.property_name(key);
    let Some(default) = props::with_fields(e, asset, |f, file| {
        Some((defaults(f.fields("m_Infos")?, &name, field)?, file))
    })?
    else {
        return Ok(None);
    };
    let value = props::with_fields(e, id, |f, file| {
        let group = f.fields("m_PropertySheet")?.fields(field)?;
        let row = records(group, "m_Array")
            .find(|v| v.string("m_Name") == Some(&name) && v.bool("m_Overridden") == Some(true))?;
        Some((row.get("m_Value")?.clone(), file))
    })?;
    Ok(Some(value.unwrap_or(default)))
}

fn component_value(e: &Engine, vm: &mut Runtime, id: i32, key: i32, ty: Ty) -> R<Option<Field>> {
    Ok(fetch(e, vm, id, key, ty.field())?.map(|v| v.0))
}

fn get_mut<'a>(f: &'a mut Fields, name: &str) -> Option<&'a mut Field> {
    f.0.iter_mut().find(|(k, _)| k == name).map(|(_, v)| v)
}

fn override_field(e: &Engine, id: i32, key: i32, field: &str, value: Field) -> R<()> {
    let name = e.gfx()?.property_name(key);
    let mut written = false;
    props::update_fields(e, id, |f| {
        let path = format!("m_PropertySheet.{field}.m_Array");
        if props::field(f, &path).is_none() {
            props::set_field(f, &path, Field::Array(vec![]))
        }
        let Some(Field::Struct(sheet)) = get_mut(f, "m_PropertySheet") else {
            return;
        };
        let Some(Field::Struct(group)) = get_mut(sheet, field) else {
            return;
        };
        let Some(Field::Array(rows)) = get_mut(group, "m_Array") else {
            return;
        };
        if let Some(row) = rows.iter_mut().find_map(|v| match v {
            Field::Struct(f) if f.string("m_Name") == Some(&name) => Some(f),
            _ => None,
        }) {
            props::set_field(row, "m_Overridden", Field::Bool(true));
            props::set_field(row, "m_Value", value)
        } else {
            rows.push(Field::Struct(Fields(vec![
                ("m_Name".into(), Field::String(name)),
                ("m_Value".into(), value),
                ("m_Overridden".into(), Field::Bool(true)),
            ])));
        }
        written = true;
    })?;
    if !written {
        return Err(host(format!("invalid VFX override array {field}")));
    }
    Ok(())
}

fn with_event<T>(e: &Engine, p: isize, callback: impl FnOnce(&mut Attributes) -> R<T>) -> R<T> {
    let mut native = e.natives.lock().map_err(|_| host("native value lock"))?;
    let Some(NativeValue::Event(payload)) = native.0.get_mut(&p) else {
        return Err(host("invalid or released VFX event"));
    };
    callback(payload)
}

pub(crate) fn destroy_attribute(e: &Engine, p: isize) -> R<()> {
    event(e, p)?;
    e.native_drop(p);
    Ok(())
}

fn event(e: &Engine, p: isize) -> R<Attributes> {
    match e.native_get(p)? {
        NativeValue::Event(event) => Ok(event),
        _ => Err(host("not a VFX event payload")),
    }
}

// Only accept an unambiguous single-record event layout. A graph may
// contain unrelated CPU buffers. Never treat GPU particle data as events.
// Multiple output slots can carry the same event payload. Their slot indices
// differ, but an event can be built once when both schema and defaults agree.
fn event_layout(buffers: &[Fields]) -> R<&Fields> {
    let (first, rest) = buffers.split_first().ok_or_else(|| host("missing VFX event CPU layout"))?;
    if rest.iter().any(|b| b.get("layout") != first.get("layout")
        || b.get("initialData") != first.get("initialData")) {
        return Err(host("ambiguous VFX event CPU layouts"));
    }
    Ok(first)
}

#[test]
fn same_event_slots_require_identical_defaults_and_layouts() {
    let first = Fields(vec![
        ("layout".into(), Field::Array(vec![Field::Int(1)])),
        ("initialData".into(), Field::Array(vec![Field::Int(0)])),
    ]);
    let mut other = first.clone();
    assert!(event_layout(&[first.clone(), other.clone()]).is_ok());
    props::set_field(&mut other, "initialData", Field::Array(vec![Field::Int(1)]));
    assert!(event_layout(&[first.clone(), other]).is_err());
    let mut other = first.clone();
    props::set_field(&mut other, "layout", Field::Array(vec![]));
    assert!(event_layout(&[first, other]).is_err());
    assert!(event_layout(&[]).is_err());
}

fn from_asset(e: &Engine, asset: i32) -> R<Attributes> {
    let buffers = props::with_fields(e, asset, |f, _| {
        let infos = f
            .fields("m_Infos")
            .ok_or_else(|| host("missing VisualEffectInfo"))?;
        Ok::<_, crysirror_dotnet::clr::Error>(
            records(infos, "m_CPUBuffers")
                .filter(|b| records(b, "layout").any(|l| l.string("name") == Some("spawnCount")))
                .cloned()
                .collect::<Vec<_>>(),
        )
    })??;
    read_event(e, asset, event_layout(&buffers)?)
}

fn read_event(e: &Engine, asset: i32, buffer: &Fields) -> R<Attributes> {
    let words = buffer
        .fields("initialData")
        .and_then(|f| f.array("data"))
        .ok_or_else(|| host("no VFX initial data"))?;
    let mut payload = Attributes {
        asset: Some(asset),
        ..Default::default()
    };
    for entry in records(buffer, "layout") {
        let name = entry
            .string("name")
            .ok_or_else(|| host("VFX layout missing name"))?;
        let ty = TYPES
            .into_iter()
            .find(|t| entry.int("type") == Some(*t as i64))
            .ok_or_else(|| host(format!("unsupported VFX event type for {name}")))?;
        let offset = entry
            .fields("offset")
            .ok_or_else(|| host("VFX layout missing offset"))?;
        // Event attributes read record zero. "structure" is its stride in
        // words, not an absolute offset; flat legacy records use zero.
        if offset.int("bucket") != Some(0) {
            return Err(host("non-flat VFX CPU buffer layout"));
        }
        let stride = offset.int("structure")
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| host("invalid VFX event stride"))?;
        let start = offset
            .int("element")
            .and_then(|v| usize::try_from(v).ok())
            .ok_or_else(|| host("invalid event offset"))?;
        if stride != 0 && (stride > words.len() || start.saturating_add(ty.words()) > stride) {
            return Err(host("VFX event attribute exceeds record stride"));
        }
        let mut data = [0u32; 16];
        for (i, word) in data[..ty.words()].iter_mut().enumerate() {
            let Some(Field::Int(bits)) = start.checked_add(i).and_then(|i| words.get(i)) else {
                return Err(host("missing VFX event initial word"));
            };
            *word = *bits as u32;
        }
        let key = e.gfx()?.property_id(name);
        if payload
            .values
            .insert(key, (ty, ty.initial(&data[..ty.words()])))
            .is_some()
        {
            return Err(host("duplicate VFX event attribute"));
        }
    }
    Ok(payload)
}

fn value(
    e: &Engine,
    vm: &mut Runtime,
    obj: &Value,
    key: i32,
    ty: Ty,
    is_event: bool,
) -> R<Option<Field>> {
    if is_event {
        let p = values::ptr(vm, obj)?;
        with_event(e, p, |event| {
            Ok(event
                .values
                .get(&key)
                .filter(|v| v.0 == ty)
                .map(|v| v.1.clone()))
        })
    } else {
        let id = e.world()?.id(obj)?;
        component_value(e, vm, id, key, ty)
    }
}

/// VFXExpressionMesh (2019.4, 3A5F30..3A6440): float lanes of the mesh's
/// vertex image. Offsets and strides count 4-byte lanes; offset -1 reads
/// the player's all-ones invalid vector (GetFloat: 0).
fn install_expression_mesh(vm: &mut Runtime, e: &Shared) {
    let mesh_api = owner!(e, "VFXExpressionMesh");
    fn image(e: &Engine, mesh: &Value) -> R<super::mesh::VertexImage> {
        let id = e.world()?.id(mesh)?;
        super::mesh::vertex_image(e, id)
    }
    fn lanes(e: &Engine, a: &[Value], n: usize) -> R<Option<Vec<f32>>> {
        let offset = a[2].as_i32()?;
        if offset == -1 {
            return Ok(None);
        }
        let img = image(e, &a[0])?;
        let at = (i64::from(a[3].as_i32()?) * i64::from(a[1].as_i32()?) + i64::from(offset)) * 4;
        let bytes = usize::try_from(at)
            .ok()
            .and_then(|at| img.bytes.get(at..at + 4 * n))
            .ok_or_else(|| host("VFX mesh read outside the vertex data"))?;
        Ok(Some(bytes.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()))
    }
    let invalid = f32::from_bits(u32::MAX);
    on(vm, e, mesh_api, &["GetVertexStride"], 1, true, |e, _, a| Ok(Some(Value::I32((image(e, &a[0])?.stride / 4) as i32))));
    on(vm, e, mesh_api, &["GetChannelOffset"], 2, true, |e, _, a| {
        let channel = a[1].as_i32()?;
        let img = image(e, &a[0])?;
        let offset = img.channels.iter().find(|c| c.0 == channel).map_or(-1, |c| (c.2 / 4) as i32);
        Ok(Some(Value::I32(if channel == -1 { -1 } else { offset })))
    });
    on(vm, e, mesh_api, &["GetFloat"], 4, true, |e, _, a| Ok(Some(Value::F32(lanes(e, a, 1)?.map_or(0., |v| v[0])))));
    for (name, n, ty) in [("GetFloat2_Injected", 2, "UnityEngine.Vector2"), ("GetFloat3_Injected", 3, "UnityEngine.Vector3"), ("GetFloat4_Injected", 4, "UnityEngine.Vector4")] {
        on(vm, e, mesh_api, &[name], 5, true, move |e, vm, a| {
            let v = lanes(e, a, n)?.unwrap_or_else(|| vec![invalid; n]);
            let value = e.layouts.make(vm, ty, &v)?;
            crate::native::math::put(vm, &a[4], value)?;
            Ok(None)
        });
    }
    // 2A4FF0 reads four UNorm8 lanes and converts gamma to linear in a
    // linear-space project. A float color channel is read as floats.
    on(vm, e, mesh_api, &["GetColor_Injected"], 5, true, move |e, vm, a| {
        let color = if a[2].as_i32()? == -1 {
            [invalid; 4]
        } else {
            let img = image(e, &a[0])?;
            let format = img.channels.iter().find(|c| c.0 == 3).map_or(2, |c| c.1);
            let at = usize::try_from((i64::from(a[3].as_i32()?) * i64::from(a[1].as_i32()?) + i64::from(a[2].as_i32()?)) * 4)
                .map_err(|_| host("VFX mesh read outside the vertex data"))?;
            let width = if format == 2 { 4 } else { 16 };
            let b = img.bytes.get(at..at + width).ok_or_else(|| host("VFX mesh read outside the vertex data"))?;
            let mut c = [0f32; 4];
            for (k, lane) in c.iter_mut().enumerate() {
                *lane = if format == 2 { f32::from(b[k]) / 255. } else { f32::from_le_bytes(b[k * 4..k * 4 + 4].try_into().unwrap()) };
            }
            if e.settings()?.quality.color_space == 1 {
                for lane in &mut c[..3] {
                    *lane = if *lane <= 0.04045 { *lane / 12.92 } else { ((*lane + 0.055) / 1.055).powf(2.4) };
                }
            }
            c
        };
        let value = e.layouts.make(vm, "UnityEngine.Vector4", &color)?;
        crate::native::math::put(vm, &a[4], value)?;
        Ok(None)
    });
}

fn install_systems(vm: &mut Runtime, e: &Shared) {
    const FX: &str = "UnityEngine.VFX.VisualEffect";
    if !e.since(2018, 3) {
        return;
    }
    spawner::population::install(vm,e);
    on(vm, e, owner!(e, "VisualEffect"), &["get_culled"], 0, false, |e, _, a| {
        // 2019.1.15f1 Win64: +359 starts set (27b5fe). VFXRenderer
        // visibility callbacks 273560/2735a0 change the effect on the
        // same GameObject. Use the last published visibility set, even
        // when the spawner clock is paused. Camera submission alone
        // doesn't imply that this renderer passed culling.
        let renderer = {
            let w = e.world()?;
            let go = w.owner(w.id(&a[0])?)?;
            w.go(go)?.components.iter().copied().find(|&id| {
                w.obj(id).is_ok_and(|o| o.class == 73398921)
            })
        };
        let visible = match renderer {
            Some(id) => e.gfx()?.visible_world.contains(&id),
            None => false,
        };
        Ok(boolean(!visible))
    });
    const MAN: &str = "UnityEngine.VFX.VFXManager";
    fn camera(e: &Engine, v: &Value) -> R<()> {
        if v.is_null() {
            return Err(crysirror_dotnet::clr::Error::Managed {
                type_name: "System.NullReferenceException".into(),
                message: "camera".into(),
                stack_trace: Vec::new(),
            });
        }
        e.world()?.id(v).map(|_| ())
    }
    on(vm, e, MAN, &["IsCameraBufferNeeded"], 1, true, |e, _, a| {
        camera(e, &a[0])?;
        Ok(Some(Value::I32(0)))
    });
    on(vm, e, MAN, &["PrepareCamera"], 1, true, |e, _, a| camera(e, &a[0]).map(|_| None));
    on(vm, e, MAN, &["PrepareCamera", "PrepareCamera_Injected"], 2, true, |e, _, a| {
        camera(e, &a[0]).map(|_| None)
    });
    on(vm, e, MAN, &["ProcessCameraCommand"], 2, true, |e, _, a| camera(e, &a[0]).map(|_| None));
    for arity in [3, 4] {
        on(
            vm,
            e,
            MAN,
            &["ProcessCameraCommand", "ProcessCameraCommand_Injected"],
            arity,
            true,
            |e, _, a| camera(e, &a[0]).map(|_| None),
        );
    }
    on(vm, e, MAN, &["SetCameraBuffer"], 7, true, |e, _, a| camera(e, &a[0]).map(|_| None));
    on(vm, e, MAN, &["get_renderPipeSettingsPath"], 0, true, |e, vm, _| e.string(vm, ""));
    on(vm, e, MAN, &["get_runtimeResources"], 0, true, |_, _, _| Ok(Some(Value::Null)));
    on(vm, e, MAN, &["get_activateCameraCount"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    for (get, set, default) in [
        ("get_fixedTimeStep", "set_fixedTimeStep", 1.0f32 / 60.0),
        ("get_maxDeltaTime", "set_maxDeltaTime", 0.05f32),
        ("get_maxScrubTime", "set_maxScrubTime", 1.0f32),
    ] {
        let cell = std::sync::Arc::new(std::sync::Mutex::new(default));
        let read = cell.clone();
        on(vm, e, MAN, &[get], 0, true, move |_, _, _| {
            Ok(Some(Value::F32(*read.lock().map_err(|_| host("VFXManager step"))?)))
        });
        on(vm, e, MAN, &[set], 1, true, move |_, _, a| {
            *cell.lock().map_err(|_| host("VFXManager step"))? = f32_arg(&a[0])?;
            Ok(None)
        });
    }
    // VisualEffect 2021-6000.7 system queries & simulation controls.
    on(vm, e, FX, &["HasAnySystemAwake"], 0, false, |e, _, a| {
        e.world()?.id(&a[0])?;
        Ok(boolean(false))
    });
    on(vm, e, FX, &["GetParticleSystemInfo"], 1, false, |e, vm, a| {
        e.world()?.id(&a[0])?;
        match e.managed_type_if_loaded(vm, "UnityEngine.VFX.VFXParticleSystemInfo")? {
            Some(ty) => Ok(Some(vm.default_value(&ty)?)),
            None => Ok(Some(Value::Null)),
        }
    });
    on(vm, e, FX, &["GetParticleSystemInfo_Injected"], 2, false, |e, vm, a| {
        e.world()?.id(&a[0])?;
        if let Some(ty) = e.managed_type_if_loaded(vm, "UnityEngine.VFX.VFXParticleSystemInfo")? {
            let v = vm.default_value(&ty)?;
            crate::native::math::put(vm, &a[2], v)?;
        }
        Ok(None)
    });
    on(vm, e, FX, &["GetSpawnSystemInfo"], 2, false, |e, _, a| {
        e.world()?.id(&a[0])?;
        Ok(None)
    });
    on(vm, e, FX, &["AdvanceOneFrame"], 0, false, |e, _, a| {
        e.world()?.id(&a[0])?;
        Ok(None)
    });
    on(vm, e, FX, &["Simulate"], 2, false, |e, _, a| {
        e.world()?.id(&a[0])?;
        Ok(None)
    });
    props::table(
        vm,
        e,
        FX,
        &[
            ("pause", "m_Pause", props::P::Bool(false)),
            ("playRate", "m_PlayRate", props::P::Float(1.0)),
        ],
    );
    // GraphicsBuffer & SkinnedMeshRenderer overrides (2021.2-6000.7).
    let buffers = std::sync::Arc::new(std::sync::Mutex::new(HashMap::<(i32, i32), isize>::new()));
    let buf_has = buffers.clone();
    on(vm, e, FX, &["HasGraphicsBuffer"], 1, false, move |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let key = a[1].as_i32()?;
        Ok(boolean(
            buf_has
                .lock()
                .map_err(|_| host("VFX graphics buffer"))?
                .contains_key(&(id, key)),
        ))
    });
    let buf_set = buffers.clone();
    on(vm, e, FX, &["SetGraphicsBuffer"], 2, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let key = a[1].as_i32()?;
        let ptr = if a[2].is_null() {
            0
        } else {
            values::ptr(vm, &a[2])?
        };
        let mut map = buf_set.lock().map_err(|_| host("VFX graphics buffer"))?;
        if ptr == 0 {
            map.remove(&(id, key));
        } else {
            map.insert((id, key), ptr);
        }
        Ok(None)
    });
    on(vm, e, FX, &["GetGraphicsBuffer"], 1, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let key = a[1].as_i32()?;
        let ptr = buffers
            .lock()
            .map_err(|_| host("VFX graphics buffer"))?
            .get(&(id, key))
            .copied()
            .unwrap_or(0);
        if ptr == 0 {
            return Ok(Some(Value::Null));
        }
        let ty = e.managed_type(vm, "UnityEngine.GraphicsBuffer")?;
        let obj = vm.new_object(&ty)?;
        vm.set_field(obj, "m_Ptr", Value::NativeInt(ptr))?;
        Ok(Some(Value::Object(obj)))
    });
    let skins = std::sync::Arc::new(std::sync::Mutex::new(HashMap::<(i32, i32), i32>::new()));
    let skin_has = skins.clone();
    on(vm, e, FX, &["HasSkinnedMeshRenderer"], 1, false, move |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let key = a[1].as_i32()?;
        Ok(boolean(
            skin_has
                .lock()
                .map_err(|_| host("VFX skinned mesh"))?
                .contains_key(&(id, key)),
        ))
    });
    let skin_set = skins.clone();
    on(vm, e, FX, &["SetSkinnedMeshRenderer"], 2, false, move |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let key = a[1].as_i32()?;
        let target = e.world()?.try_id(&a[2]);
        let mut map = skin_set.lock().map_err(|_| host("VFX skinned mesh"))?;
        match target {
            Some(t) => {
                map.insert((id, key), t);
            }
            None => {
                map.remove(&(id, key));
            }
        }
        Ok(None)
    });
    on(vm, e, FX, &["GetSkinnedMeshRenderer"], 1, false, move |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let key = a[1].as_i32()?;
        let target = skins
            .lock()
            .map_err(|_| host("VFX skinned mesh"))?
            .get(&(id, key))
            .copied();
        Ok(Some(e.world()?.wrapper_opt(target)))
    });
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    install_expression_mesh(vm, e);
    install_systems(vm, e);
    noise_2019::install(vm, e);
    if !supported(&e.unity_version) {
        return;
    }
    let fx = owner!(e, "VisualEffect");
    let attribute = owner!(e, "VFXEventAttribute");
    resources::install(vm, e);
    systems::install(vm, e);
    if experimental(&e.unity_version) {
        camera::install(vm, e);
    }
    props::table(
        vm,
        e,
        fx,
        &[
            ("visualEffectAsset", "m_Asset", props::P::Object),
            ("resetSeedOnPlay", "m_ResetSeedOnPlay", props::P::Bool(true)),
        ],
    );
    spawner::install(vm, e);
    on(vm, e, fx, &["get_startSeed"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(props::with_fields(e, id, |f, _| {
            f.int("m_StartSeed").unwrap_or(0) as i32
        })?)))
    });
    on(vm, e, fx, &["set_startSeed"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let seed = a[1].as_i32()? as u32;
        props::update_fields(e, id, |f| {
            props::set_field(f, "m_StartSeed", Field::Int(seed as i64))
        })?;
        Ok(None)
    });
    for (get, set, by_id) in [
        ("get_initialEventName", "set_initialEventName", false),
        ("get_initialEventID", "set_initialEventID", true),
    ] {
        on(vm, e, fx, &[get], 0, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let overridden = props::with_fields(e, id, |f, _| {
                if f.bool("m_InitialEventNameOverriden")? {
                    f.string("m_InitialEventName").map(str::to_owned)
                } else {
                    None
                }
            })?;
            let name = if let Some(value) = overridden {
                value
            } else if let Some(asset) = props::object_id(e, vm, id, "m_Asset")? {
                props::with_fields(e, asset, |f, _| {
                    f.fields("m_Infos")
                        .and_then(|f| f.string("m_InitialEventName"))
                        .unwrap_or("OnPlay")
                        .to_owned()
                })?
            } else {
                "OnPlay".into()
            };
            if by_id {
                Ok(Some(Value::I32(e.gfx()?.property_id(&name))))
            } else {
                e.string(vm, &name)
            }
        });
        on(vm, e, fx, &[set], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let name = if by_id {
                let key = a[1].as_i32()?;
                let name = e.gfx()?.property_name(key);
                if name.is_empty() {
                    return Err(host(format!("unknown VFX event ID {key}")));
                }
                name
            } else {
                crate::native::text(vm, &a[1])?
            };
            props::update_fields(e, id, |f| {
                props::set_field(f, "m_InitialEventNameOverriden", Field::Bool(true));
                props::set_field(f, "m_InitialEventName", Field::String(name));
            })?;
            Ok(None)
        });
    }
    on(vm, e, fx, &["ResetOverride"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let name = e.gfx()?.property_name(a[1].as_i32()?);
        props::update_fields(e, id, |f| {
            let Some(Field::Struct(sheet)) = get_mut(f, "m_PropertySheet") else {
                return;
            };
            for (_, group) in &mut sheet.0 {
                let Field::Struct(group) = group else {
                    continue;
                };
                let Some(Field::Array(rows)) = get_mut(group, "m_Array") else {
                    continue;
                };
                for row in rows {
                    if let Field::Struct(row) = row
                        && row.string("m_Name") == Some(&name)
                    {
                        props::set_field(row, "m_Overridden", Field::Bool(false))
                    }
                }
            }
        })?;
        Ok(None)
    });
    on(vm, e, attribute, &["Internal_Create"], 0, true, |e, _, _| {
        Ok(Some(Value::NativeInt(
            e.native_new(NativeValue::Event(Attributes::default()))?,
        )))
    });
    on(vm, e, attribute, &["Internal_Destroy"], 1, true, |e, _, a| {
        let p = a[0].as_native_int()?;
        destroy_attribute(e, p)?;
        Ok(None)
    });
    on(
        vm,
        e,
        attribute,
        &["Internal_InitFromAsset"],
        1,
        false,
        |e, vm, a| {
            let p = values::ptr(vm, &a[0])?;
            event(e, p)?;
            let asset = e.world()?.id(&a[1])?;
            e.native_set(p, NativeValue::Event(from_asset(e, asset)?))?;
            Ok(None)
        },
    );
    for (method, init) in [
        ("Internal_InitFromEventAttribute", true),
        ("CopyValuesFrom", false),
    ] {
        on(vm, e, attribute, &[method], 1, false, move |e, vm, a| {
            let p = values::ptr(vm, &a[0])?;
            let mut dst = event(e, p)?;
            let src = event(e, values::ptr(vm, &a[1])?)?;
            if init {
                // This wrapper was allocated by the managed copy constructor.
                // Release only calls Internal_Destroy for owning wrappers.
                vm.set_field(a[0].as_object()?, "m_Owner", Value::I32(1))?;
            }
            if init || dst.asset == src.asset {
                dst = src
            } else {
                for (key, (ty, v)) in src.values {
                    if let Some((dt, dv)) = dst.values.get_mut(&key)
                        && *dt == ty
                    {
                        *dv = v
                    }
                }
            }
            e.native_set(p, NativeValue::Event(dst))?;
            Ok(None)
        });
    }
    for (owner, is_event) in [(fx, false), (attribute, true)] {
        for ty in TYPES {
            let suffix = if is_event && ty == Ty::UInt {
                "Uint"
            } else {
                ty.api()
            };
            let injected = if ty.words() > 1 { "_Injected" } else { "" };
            on(
                vm,
                e,
                owner,
                &[&format!("Has{suffix}")],
                1,
                false,
                move |e, vm, a| {
                    Ok(boolean(
                        value(e, vm, &a[0], a[1].as_i32()?, ty, is_event)?.is_some(),
                    ))
                },
            );
            on(
                vm,
                e,
                owner,
                &[&format!("Get{suffix}{injected}")],
                if ty.words() > 1 { 2 } else { 1 },
                false,
                move |e, vm, a| {
                    let key = a[1].as_i32()?;
                    let v = value(e, vm, &a[0], key, ty, is_event)?
                        .ok_or_else(|| host(format!("missing VFX {ty:?} property {key}")))?;
                    ty.output(e, vm, &v, a)
                },
            );
            on(
                vm,
                e,
                owner,
                &[&format!("Set{suffix}{injected}")],
                2,
                false,
                move |e, vm, a| {
                    let key = a[1].as_i32()?;
                    let v = ty.read(e, vm, &a[2])?;
                    if is_event {
                        let p = values::ptr(vm, &a[0])?;
                        with_event(e, p, |dst| {
                            let Some((_, target)) = dst.values.get_mut(&key).filter(|v| v.0 == ty)
                            else {
                                return Err(host(format!(
                                    "missing VFX event {ty:?} property {key}"
                                )));
                            };
                            *target = v;
                            Ok(())
                        })?;
                    } else {
                        let id = e.world()?.id(&a[0])?;
                        if component_value(e, vm, id, key, ty)?.is_none() {
                            return Err(host(format!("missing VFX {ty:?} property {key}")));
                        }
                        override_field(e, id, key, ty.field(), v)?
                    }
                    Ok(None)
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    fn fields<const N: usize>(rows: [(&str, Field); N]) -> Fields {
        Fields(rows.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }
    fn record<const N: usize>(rows: [(&str, Field); N]) -> Field {
        Field::Struct(fields(rows))
    }
    pub(super) fn asset(tex: i32, mesh: i32) -> Fields {
        let mut exposed = vec![];
        let mut sheet = Fields::default();
        let mut layout = vec![];
        let mut words = vec![];
        for (i, (ty, name)) in TYPES
            .into_iter()
            .zip([
                "spawnCount",
                "uv",
                "position",
                "tint",
                "index",
                "mask",
                "matrix",
                "flag",
            ])
            .enumerate()
        {
            let index = Field::Int(41 - i as i64);
            let key = Field::String(name.into());
            exposed.push(record([("index", index.clone()), ("nameId", key.clone())]));
            let val = if ty == Ty::Matrix {
                Field::Struct(Fields(
                    (0..16)
                        .map(|n| (format!("e{}{}", n / 4, n % 4), Field::Float(n as f64)))
                        .collect(),
                ))
            } else if ty == Ty::Float {
                Field::Float(5.)
            } else {
                ty.initial(&[0; 16][..ty.words()])
            };
            sheet.0.push((
                ty.field().into(),
                record([(
                    "m_Array",
                    Field::Array(vec![record([
                        ("m_ExpressionIndex", index),
                        ("m_Value", val),
                    ])]),
                )]),
            ));
            layout.push(record([
                ("type", Field::Int(ty as i64)),
                ("name", key),
                (
                    "offset",
                    record([
                        ("element", Field::Int(words.len() as i64)),
                        ("structure", Field::Int(0)),
                        ("bucket", Field::Int(0)),
                    ]),
                ),
            ]));
            words.extend(std::iter::repeat_n(Field::Int(0), ty.words()));
        }
        words[0] = Field::Int(2.25f32.to_bits() as i64);
        let mut objects = vec![];
        for (index, key, id) in [(7, "map", tex), (9, "shape", mesh)] {
            exposed.push(record([
                ("index", Field::Int(index)),
                ("nameId", Field::String(key.into())),
            ]));
            objects.push(record([
                ("m_ExpressionIndex", Field::Int(index)),
                (
                    "m_Value",
                    Field::PPtr(crate::PPtr {
                        file_id: props::INSTANCE_FILE,
                        path_id: i64::from(id),
                    }),
                ),
            ]));
        }
        sheet.0.push((
            "m_NamedObject".into(),
            record([("m_Array", Field::Array(objects))]),
        ));
        for (index, key, group) in [
            (11, "ramp", "m_Gradient"),
            (12, "speed", "m_AnimationCurve"),
        ] {
            exposed.push(record([
                ("index", Field::Int(index)),
                ("nameId", Field::String(key.into())),
            ]));
            sheet.0.push((
                group.into(),
                record([(
                    "m_Array",
                    Field::Array(vec![record([
                        ("m_ExpressionIndex", Field::Int(index)),
                        ("m_Value", Field::Struct(Fields::default())),
                    ])]),
                )]),
            ));
        }
        let cpu = record([
            ("layout", Field::Array(layout)),
            ("initialData", record([("data", Field::Array(words))])),
        ]);
        fields([(
            "m_Infos",
            record([
                ("m_PropertySheet", Field::Struct(sheet)),
                ("m_ExposedExpressions", Field::Array(exposed)),
                ("m_CPUBuffers", Field::Array(vec![cpu])),
                ("m_InitialEventName", Field::String("Boot".into())),
                (
                    "m_Events",
                    Field::Array(vec![
                        record([("name", Field::String("Boot".into()))]),
                        record([("name", Field::String("Stop".into()))]),
                    ]),
                ),
            ]),
        )])
    }

    #[test]
    fn typed_expressions_use_mapping_not_declaration_order() {
        let f = asset(1, 2);
        let info = f.fields("m_Infos").unwrap();
        assert_eq!(
            defaults(info, "spawnCount", Ty::Float.field()),
            Some(Field::Float(5.))
        );
        assert_eq!(defaults(info, "spawnCount", Ty::UInt.field()), None);
        assert!(matches!(
            defaults(info, "matrix", Ty::Matrix.field()),
            Some(Field::Struct(_))
        ));
    }

    #[test]
    #[ignore = "VFX_MODULES and LEGACY_GUI_PROBES with compiled VfxValues.dll"]
    fn managed_values() -> anyhow::Result<()> {
        use std::{fs, path::PathBuf};
        let mut vm = Runtime::with_game_config(Default::default());
        let dir = PathBuf::from(std::env::var_os("VFX_MODULES").unwrap());
        for module in ["CoreModule", "VFXModule"] {
            vm.load_assembly(&fs::read(dir.join(format!("UnityEngine.{module}.dll")))?)?;
        }
        let root = PathBuf::from(std::env::var_os("LEGACY_GUI_PROBES").unwrap());
        let probe = vm.load_assembly(&fs::read(root.join("VfxValues.dll"))?)?;
        let version = std::env::var("VFX_TEST_VERSION").unwrap_or_else(|_| "2019.4.9f1".into());
        let e = session::empty_engine(&version, [640, 480]);
        bind::install(&mut vm, &e);
        let scene = e.world()?.new_scene("FX", "FX.unity", 0);
        e.world()?.active_scene = scene;
        let mut args = vec![];
        let ty = e.managed_type(&vm, owner!(e, "VisualEffect"))?;
        for name in ["a", "b"] {
            let go = bind::core::create_game_object(&e, &mut vm, None, name, false)?;
            let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
            args.push(e.world()?.wrapper(id)?);
        }
        let graph = vm.new_object(&e.managed_type(&vm, owner!(e, "VisualEffectAsset"))?)?;
        let mut objects = vec![];
        for (class, name) in [
            (28, "Texture2D"),
            (43, "Mesh"),
            (28, "Texture2D"),
            (43, "Mesh"),
        ] {
            let obj = vm.new_object(&e.managed_type(&vm, &format!("UnityEngine.{name}"))?)?;
            let id = bind::material::new_asset(&e, &mut vm, obj, class, name, Fields::default())?;
            objects.push((id, Value::Object(obj)));
        }
        let mut data = asset(objects[0].0, objects[1].0);
        let (play, stop) = if experimental(&e.unity_version) { ("OnPlay", "OnStop") } else { ("Fire", "Stop") };
        let handler = vm.new_object(&vm.find_type(probe, "CallbackProbe")?)?;
        let processor =
            bind::material::new_asset(&e, &mut vm, handler, 114, "Callback", Fields::default())?;
        let mut inputs = vec![];
        for (i, n) in [
            "rate", "uv", "position", "tint", "index", "mask", "matrix", "flag", "map", "shape",
            "ramp", "speed",
        ]
        .into_iter()
        .enumerate()
        {
            let ix = if i < 8 {
                41 - i as i64
            } else {
                [7, 9, 11, 12][i - 8]
            };
            inputs.push(record([
                ("nameId", Field::String(n.into())),
                ("index", Field::Int(ix)),
            ]));
        }
        let task = record([
            ("type", Field::Int(0x10000004)),
            ("values", Field::Array(inputs)),
            (
                "processor",
                Field::PPtr(crate::PPtr {
                    file_id: props::INSTANCE_FILE,
                    path_id: i64::from(processor),
                }),
            ),
        ]);
        props::set_field(
            &mut data,
            "m_Systems",
            Field::Array(vec![record([
                ("type", Field::Int(0)),
                ("tasks", Field::Array(vec![task])),
            ])]),
        );
        props::set_field(
            &mut data,
            "m_Infos.m_Events",
            Field::Array(vec![
                record([
                    ("name", Field::String(play.into())),
                    ("playSystems", Field::Array(vec![Field::Int(0)])),
                ]),
                record([
                    ("name", Field::String(stop.into())),
                    ("stopSystems", Field::Array(vec![Field::Int(0)])),
                ]),
            ]),
        );
        bind::material::new_asset(&e, &mut vm, graph, 2058629509, "Graph", data)?;
        args.push(Value::Object(graph));
        args.extend(objects.into_iter().map(|(_, v)| v));
        let result = vm.invoke_static(probe, "VfxValues", "Run", &args)?;
        assert_eq!(result, Some(Value::I32(0)));
        let invoke = |vm: &mut Runtime, method: &str, params: &[Value]| -> anyhow::Result<()> {
            let status = vm.invoke_static(probe, "CallbackProbe", method, params)?;
            assert_eq!(status, Some(Value::I32(0)), "{method}");
            Ok(())
        };
        invoke(&mut vm, "Begin", &args[..1])?;
        e.clock.lock().unwrap().delta = 0.75;
        spawner::frame(&e, &mut vm)?;
        invoke(&mut vm, "Resume", &args[..1])?;
        spawner::frame(&e, &mut vm)?;
        invoke(&mut vm, "Check", &[])?;
        if version.starts_with("2023.2.") {
            let id = e.world()?.id(&args[2])?;
            props::update_fields(&e, id, |f| {
                props::set_field(f, "m_Infos.m_PreWarmStepCount", Field::Int(2));
                props::set_field(f, "m_Infos.m_PreWarmDeltaTime", Field::Float(0.0625));
            })?;
            invoke(&mut vm, "Warmup", &args[..1])?;
        }
        for (method, error) in [
            ("StaleState", "expired VFX spawner"),
            ("StaleValues", "expired VFX expression"),
        ] {
            let err = vm
                .invoke_static(probe, "CallbackProbe", method, &[])
                .unwrap_err();
            assert!(err.to_string().contains(error), "{err}");
        }
        assert!(!e.natives.lock().unwrap().0.values().any(|v| matches!(
            v,
            NativeValue::Event(_) | NativeValue::Spawner(_) | NativeValue::Expressions(_)
        )));
        Ok(())
    }
}

#[test]
#[ignore = "requires installed KKS 2019.4.9f1 CoreModule and VFXModule"]
fn installed_kks_2019_vfx_expression_mesh_reads_vertex_lanes() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let vfx = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.VFXModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    crate::native::bind::install(&mut vm, &e);
    // Built through the original managed Mesh constructor and vertices setter.
    let mesh_ty = e.managed_type(&vm, "UnityEngine.Mesh")?;
    let mesh = vm.new_object(&mesh_ty)?;
    let _root = vm.root(mesh)?;
    let ctor = vm.find_method(core, "UnityEngine.Mesh", ".ctor", 0)?;
    vm.invoke(ctor, &[Value::Object(mesh)])?;
    let v3 = e.layouts.get(&mut vm, "UnityEngine.Vector3")?.ty;
    let points = [[1., 2., 3.], [4., 5., 6.]]
        .iter()
        .map(|p| e.layouts.make(&mut vm, "UnityEngine.Vector3", p))
        .collect::<R<Vec<_>>>()?;
    let array = vm.new_array(v3, points)?;
    let set = vm.find_method(core, "UnityEngine.Mesh", "set_vertices", 1)?;
    vm.invoke(set, &[Value::Object(mesh), Value::Object(array)])?;
    const MESH: &str = "UnityEngine.VFX.VFXExpressionMesh";
    let m = Value::Object(mesh);
    assert_eq!(vm.invoke_static(vfx, MESH, "GetVertexStride", std::slice::from_ref(&m))?, Some(Value::I32(3)));
    assert_eq!(vm.invoke_static(vfx, MESH, "GetChannelOffset", &[m.clone(), Value::I32(0)])?, Some(Value::I32(0)));
    assert_eq!(vm.invoke_static(vfx, MESH, "GetChannelOffset", &[m.clone(), Value::I32(1)])?, Some(Value::I32(-1)));
    let lane = vm.invoke_static(vfx, MESH, "GetFloat", &[m.clone(), Value::I32(1), Value::I32(0), Value::I32(3)])?;
    assert_eq!(lane, Some(Value::F32(4.)));
    let get3 = vm.find_method(vfx, MESH, "GetFloat3", 4)?;
    let p = vm.invoke(get3.clone(), &[m.clone(), Value::I32(1), Value::I32(0), Value::I32(3)])?.unwrap();
    assert_eq!(e.layouts.vec3(&mut vm, &p)?, glam::Vec3::new(4., 5., 6.));
    let missing = vm.invoke(get3, &[m, Value::I32(0), Value::I32(-1), Value::I32(3)])?.unwrap();
    assert!(e.layouts.vec3(&mut vm, &missing)?.is_nan());
    Ok(())
}
