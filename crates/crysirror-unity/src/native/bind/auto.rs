// SPDX-License-Identifier: MPL-2.0
//! State properties of built-in classes that hold serialized settings
//! (renderers, lights, colliders, rigidbodies, render/quality/physics
//! settings, …). Every body-less `get_X`/`set_X` accessor of the listed
//! classes that no subsystem binds reads and writes the object's serialized
//! field (`m_X`, or a documented alias); static settings classes use their
//! serialized settings object. Properties whose value is computed by an
//! engine system belong to that subsystem's bindings, which take precedence.
//! First use of each property is logged so the coverage stays visible.
use super::{on, props};
use crate::managed::{self, Fields};
use crate::native::{Engine, R, Shared, host, loader, math::{bool_arg, f32_arg, put}};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig};
use std::collections::{HashMap, HashSet};

/// Classes whose unbound accessors are serialized state.
const CLASSES: &[&str] = &[
    "UnityEngine.Renderer", "UnityEngine.MeshRenderer", "UnityEngine.SkinnedMeshRenderer", "UnityEngine.LineRenderer",
    "UnityEngine.TrailRenderer", "UnityEngine.SpriteRenderer", "UnityEngine.ParticleSystemRenderer", "UnityEngine.BillboardRenderer",
    "UnityEngine.Light", "UnityEngine.LightProbeGroup", "UnityEngine.ReflectionProbe", "UnityEngine.Projector", "UnityEngine.Skybox",
    "UnityEngine.LODGroup", "UnityEngine.Collider", "UnityEngine.BoxCollider", "UnityEngine.SphereCollider", "UnityEngine.CapsuleCollider",
    "UnityEngine.MeshCollider", "UnityEngine.WheelCollider", "UnityEngine.TerrainCollider", "UnityEngine.CharacterController",
    "UnityEngine.Rigidbody", "UnityEngine.Joint", "UnityEngine.HingeJoint", "UnityEngine.SpringJoint", "UnityEngine.FixedJoint",
    "UnityEngine.CharacterJoint", "UnityEngine.ConfigurableJoint", "UnityEngine.ArticulationBody", "UnityEngine.PhysicMaterial", "UnityEngine.PhysicsMaterial",
    "UnityEngine.Collider2D",
    "UnityEngine.BoxCollider2D", "UnityEngine.CircleCollider2D", "UnityEngine.PolygonCollider2D", "UnityEngine.EdgeCollider2D",
    "UnityEngine.CapsuleCollider2D", "UnityEngine.CompositeCollider2D", "UnityEngine.Rigidbody2D", "UnityEngine.WindZone",
    "UnityEngine.AudioReverbZone", "UnityEngine.AudioEchoFilter", "UnityEngine.AudioLowPassFilter", "UnityEngine.AudioHighPassFilter",
    "UnityEngine.AudioDistortionFilter", "UnityEngine.AudioChorusFilter", "UnityEngine.AudioReverbFilter", "UnityEngine.TextMesh",
    "UnityEngine.AI.NavMeshAgent", "UnityEngine.AI.NavMeshObstacle", "UnityEngine.AI.OffMeshLink", "UnityEngine.Cloth",
    "UnityEngine.Playables.PlayableDirector", "UnityEngine.Video.VideoPlayer", "UnityEngine.Terrain", "UnityEngine.TerrainData",
    "UnityEngine.Tree", "UnityEngine.OcclusionArea", "UnityEngine.OcclusionPortal", "UnityEngine.LensFlare", "UnityEngine.Flare",
    "UnityEngine.Halo", "UnityEngine.RenderSettings", "UnityEngine.QualitySettings", "UnityEngine.Physics", "UnityEngine.Physics2D",
    "UnityEngine.LightmapSettings", "UnityEngine.Rendering.GraphicsSettings", "UnityEngine.RenderTexture", "UnityEngine.Texture",
    "UnityEngine.Tilemaps.TilemapCollider2D", "UnityEngine.U2D.SpriteShapeRenderer",
    "UnityEngine.Experimental.U2D.SpriteShapeRenderer",
];

/// Key of the BuildSettings object (globalgamemanagers) for `static_fields`.
pub(crate) const BUILD_SETTINGS: &str = "crysirror:BuildSettings";

/// Serialized settings object behind a static class.
fn settings_class(ty: &str) -> Option<i32> {
    Some(match ty {
        "UnityEngine.Rendering.SplashScreen" | "UnityEngine.PlayerSettings" => 129,
        super::framework18::CONNECT => 310,
        "UnityEngine.Advertisements.UnityAdsManager" => 292,
        "UnityEngine.Analytics.UnityAnalyticsManager" => 303,
        "UnityEngine.RenderSettings" => 104,
        "UnityEngine.QualitySettings" => 47,
        "UnityEngine.Physics" => 55,
        "UnityEngine.Physics2D" => 19,
        "UnityEngine.LightmapSettings" => 157,
        "UnityEngine.Rendering.GraphicsSettings" => 30,
        // Not a managed class: the player's build settings.
        BUILD_SETTINGS => 141,
        _ => return None,
    })
}

/// Properties whose serialized field is not `m_` + PascalCase.
fn alias(ty: &str, prop: &str) -> Option<&'static str> {
    Some(match (ty, prop) {
        ("UnityEngine.Rendering.GraphicsSettings", "INTERNAL_renderPipelineAsset" | "INTERNAL_defaultRenderPipeline") => "m_CustomRenderPipeline",
        ("UnityEngine.Rendering.GraphicsSettings", "INTERNAL_currentRenderPipelineGlobalSettings") => "m_CurrentRenderPipelineGlobalSettings",
        ("UnityEngine.QualitySettings", "INTERNAL_renderPipeline") => "customRenderPipeline",
        ("UnityEngine.RenderSettings", "ambientLight") => "m_AmbientSkyColor",
        ("UnityEngine.Skybox", "material") => "m_CustomSkybox",
        ("UnityEngine.RenderSettings", "skybox") => "m_SkyboxMaterial",
        ("UnityEngine.RenderSettings", "fogStartDistance") => "m_LinearFogStart",
        ("UnityEngine.RenderSettings", "fogEndDistance") => "m_LinearFogEnd",
        ("UnityEngine.RenderSettings", "ambientProbe") => "m_AmbientProbe",
        ("UnityEngine.RenderSettings", "defaultReflectionMode") => "m_DefaultReflectionMode",
        ("UnityEngine.Physics", "defaultContactOffset") => "m_DefaultContactOffset",
        ("UnityEngine.QualitySettings", "masterTextureLimit") => "textureQuality",
        ("UnityEngine.QualitySettings", "anisotropicFiltering") => "anisotropicTextures",
        ("UnityEngine.ReflectionProbe", "size") => "m_BoxSize",
        ("UnityEngine.ReflectionProbe", "center") => "m_BoxOffset",
        ("UnityEngine.ReflectionProbe", "intensity") => "m_IntensityMultiplier",
        ("UnityEngine.Light", "shadows") => "m_Shadows.m_Type",
        ("UnityEngine.Light", "shadowStrength") => "m_Shadows.m_Strength",
        ("UnityEngine.Light", "shadowBias") => "m_Shadows.m_Bias",
        ("UnityEngine.Light", "shadowNormalBias") => "m_Shadows.m_NormalBias",
        ("UnityEngine.Light", "shadowNearPlane") => "m_Shadows.m_NearPlane",
        ("UnityEngine.Light", "shadowResolution") => "m_Shadows.m_Resolution",
        ("UnityEngine.Light", "bakingOutput") => "m_BakingOutput",
        ("UnityEngine.Light", "shadowCustomResolution") => "m_Shadows.m_CustomResolution",
        ("UnityEngine.ReflectionProbe", "nearClipPlane") => "m_NearClip",
        ("UnityEngine.ReflectionProbe", "farClipPlane") => "m_FarClip",
        ("UnityEngine.ReflectionProbe", "backgroundColor") => "m_BackGroundColor",
        ("UnityEngine.ReflectionProbe", "hdr") => "m_HDR",
        ("UnityEngine.Renderer", "allowOcclusionWhenDynamic") => "m_DynamicOccludee",
        ("UnityEngine.Renderer", "motionVectorGenerationMode") => "m_MotionVectors",
        ("UnityEngine.SpriteRenderer", "tileMode") => "m_SpriteTileMode",
        ("UnityEngine.LineRenderer" | "UnityEngine.TrailRenderer", prop) => match prop {
            "widthMultiplier" => "m_Parameters.widthMultiplier",
            "numCornerVertices" => "m_Parameters.numCornerVertices",
            "numCapVertices" => "m_Parameters.numCapVertices",
            "alignment" => "m_Parameters.alignment",
            "textureMode" => "m_Parameters.textureMode",
            "textureScale" => "m_Parameters.textureScale",
            "shadowBias" => "m_Parameters.shadowBias",
            "generateLightingData" => "m_Parameters.generateLightingData",
            _ => return None,
        },
        ("UnityEngine.Rigidbody", "automaticCenterOfMass") => "m_ImplicitCom",
        ("UnityEngine.Rigidbody", "automaticInertiaTensor") => "m_ImplicitTensor",
        ("UnityEngine.Rigidbody2D", "sleepMode") => "m_SleepingMode",
        (_, "shadowCastingMode") => "m_CastShadows",
        (_, "interpolation") => "m_Interpolate",
        (_, "collisionDetectionMode") => "m_CollisionDetection",
        (_, "sharedMesh") => "m_Mesh",
        (_, "material") | (_, "sharedMaterial") if ty.contains("Collider") => "m_Material",
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Bool,
    Int,
    Long,
    Float,
    Double,
    Str,
    Object,
    /// A Unity value type with numeric fields.
    Struct(&'static str),
    /// A Unity value type matched field by field to a serialized struct
    /// (`m_Limit` ↔ `limit`).
    Composite(&'static str),
}

#[derive(Default)]
pub(crate) struct Statics {
    // Scene instances can share the same level file, but not their overrides.
    settings: HashMap<Option<i32>, HashMap<String, (Fields, Option<usize>)>>,
    used: HashSet<String>,
}

impl Engine {
    fn statics(&self) -> R<std::sync::MutexGuard<'_, Statics>> {
        self.auto.try_lock().map_err(|_| host("reentrant settings lock"))
    }
}

// In Mono 3.0/3.1 inventory runs the matching core library can be
// absent. Resolve direct base TypeRefs from the actual Unity TypeDef
// without constructing a System.Enum or System.ValueType type handle.
fn direct_base(vm: &Runtime, ty: &TypeHandle, expected: &str) -> bool {
    let Ok(a) = vm.assembly(ty.assembly) else { return false };
    a.type_def(ty.token).ok().and_then(|d| d.extends)
        .and_then(|parent| a.type_name(parent).ok()).is_some_and(|n| n == expected)
}

fn kind_of(e: &Engine, vm: &mut Runtime, ty: &TypeHandle) -> Option<Kind> {
    let name = vm.type_name(ty).ok()?;
    Some(match name.as_str() {
        "System.Boolean" => Kind::Bool,
        "System.Int32" | "System.UInt32" | "System.Int16" | "System.UInt16" | "System.Byte" | "System.SByte" | "System.Char" => Kind::Int,
        "System.Int64" | "System.UInt64" => Kind::Long,
        "System.Single" => Kind::Float,
        "System.Double" => Kind::Double,
        "System.String" => Kind::Str,
        "UnityEngine.Vector2" => Kind::Struct("UnityEngine.Vector2"),
        "UnityEngine.Vector3" => Kind::Struct("UnityEngine.Vector3"),
        "UnityEngine.Vector4" => Kind::Struct("UnityEngine.Vector4"),
        "UnityEngine.Quaternion" => Kind::Struct("UnityEngine.Quaternion"),
        "UnityEngine.Color" => Kind::Struct("UnityEngine.Color"),
        "UnityEngine.Color32" => Kind::Struct("UnityEngine.Color32"),
        "UnityEngine.Rect" => Kind::Struct("UnityEngine.Rect"),
        "UnityEngine.Matrix4x4" => Kind::Struct("UnityEngine.Matrix4x4"),
        "UnityEngine.LayerMask" => Kind::Struct("UnityEngine.LayerMask"),
        "UnityEngine.Vector2Int" => Kind::Struct("UnityEngine.Vector2Int"),
        "UnityEngine.Vector3Int" => Kind::Struct("UnityEngine.Vector3Int"),
        _ => {
            if vm.enum_underlying(ty).ok().flatten().is_some() || direct_base(vm, ty, "System.Enum") {
                Kind::Int
            } else if e.derives(vm, ty, "UnityEngine.Object").unwrap_or(false) {
                Kind::Object
            } else if name.starts_with("UnityEngine.") && (vm.value_type_handle(ty).unwrap_or(false) || direct_base(vm, ty, "System.ValueType")) && composite_fields(e, vm, &name).is_some() {
                Kind::Composite(Box::leak(name.into_boxed_str()))
            } else {
                return None;
            }
        }
    })
}

/// Fields of the storage behind `this` (instance) or the static class.
fn fields_of(e: &Engine, vm: &mut Runtime, ty: &str, this: Option<&Value>) -> R<(Fields, Option<usize>, Option<i32>)> {
    if let Some(v) = this {
        let id = e.world()?.id(v)?;
        let (f, file) = props::component_fields(e, id)?;
        return Ok((f, file, Some(id)));
    }
    let (f, file) = static_fields(e, ty)?;
    let _ = vm;
    Ok((f, file, None))
}

fn scope(e: &Engine, ty: &str) -> R<Option<i32>> {
    Ok(match settings_class(ty) {
        Some(104 | 157) => Some(e.world()?.active_scene),
        _ => None,
    })
}

pub(crate) fn static_fields(e: &Engine, ty: &str) -> R<(Fields, Option<usize>)> {
    if ty == super::quality::OWNER {
        let settings = e.settings()?;
        return Ok((settings.quality.active.clone(), settings.quality.file));
    }
    let key = scope(e, ty)?;
    if let Some(entry) = e.statics()?.settings.get(&key).and_then(|m| m.get(ty)).cloned() {
        return Ok(entry);
    }
    let entry = load_settings(e, ty)?;
    e.statics()?.settings.entry(key).or_default().insert(ty.to_owned(), entry.clone());
    Ok(entry)
}

/// The serialized settings object of a static class (the most recently
/// loaded file holding one); QualitySettings selects the current level.
fn load_settings(e: &Engine, ty: &str) -> R<(Fields, Option<usize>)> {
    let Some(class) = settings_class(ty) else { return Ok((Fields::default(), None)) };
    let scene = if matches!(class, 104 | 157) {
        let w = e.world()?;
        w.scene(w.active_scene).and_then(|s| s.source_file)
    } else { None };
    let files = e.files()?;
    for (index, lf) in files.files.iter().enumerate().rev() {
        if scene.is_some_and(|active| active != index) { continue; }
        let Some(info) = lf.file.objects.iter().find(|o| o.class_id == class) else { continue };
        let src = crate::native::assets::Source { file: index, path_id: info.path_id };
        let Ok(mut f) = files.decode(src) else { continue };
        if class == 47 {
            let current = f.int("m_CurrentQuality").unwrap_or(0) as usize;
            if let Some(managed::Value::Struct(level)) = f.array("m_QualitySettings").and_then(|a| a.get(current)) {
                f = level.clone();
            }
        }
        return Ok((f, Some(index)));
    }
    Ok((Fields::default(), None))
}

pub(crate) fn store(e: &Engine, ty: &str, id: Option<i32>, path: &str, v: managed::Value) -> R<()> {
    match id {
        Some(id) => props::update_fields(e, id, |f| props::set_field(f, path, v)),
        None if ty == super::quality::OWNER => {
            super::quality::set(&mut e.settings()?.quality, path, v);
            Ok(())
        }
        None => {
            let key = scope(e, ty)?;
            // A setter can be the first access in a scene. Preserve the
            // other serialized settings when creating the writable entry.
            if !e.statics()?.settings.get(&key).is_some_and(|m| m.contains_key(ty)) {
                let entry = load_settings(e, ty)?;
                e.statics()?.settings.entry(key).or_default().entry(ty.to_owned()).or_insert(entry);
            }
            let mut state = e.statics()?;
            let (fields, _) = state.settings.get_mut(&key).and_then(|m| m.get_mut(ty))
                .ok_or_else(|| crate::native::host(format!("settings disappeared for {ty}")))?;
            props::set_field(fields, path, v);
            Ok(())
        }
    }
}

/// Normalized serialized name of a managed field: `m_MinBounce` → `minbounce`.
fn plain(name: &str) -> String {
    name.strip_prefix("m_").unwrap_or(name).to_ascii_lowercase()
}

/// Instance fields of a composite value type, all primitive or enum.
fn composite_fields(e: &Engine, vm: &mut Runtime, name: &str) -> Option<Vec<(crysirror_dotnet::clr::value::FieldHandle, String, Kind)>> {
    let layout = e.layouts.get(vm, name).ok()?;
    let mut out = Vec::new();
    for f in &layout.fields {
        let def = vm.assembly(f.assembly).ok()?.field(f.token).ok()?.clone();
        let ty = vm.signature_type(f.assembly, &def.ty, &[], &[]).ok()?;
        let kind = match vm.type_name(&ty).ok()?.as_str() {
            "System.Boolean" => Kind::Bool,
            "System.Single" => Kind::Float,
            "System.Double" => Kind::Double,
            "System.Int32" | "System.UInt32" | "System.Int16" | "System.UInt16" | "System.Byte" => Kind::Int,
            _ if vm.enum_underlying(&ty).ok().flatten().is_some() || direct_base(vm, &ty, "System.Enum") => Kind::Int,
            _ => return None,
        };
        out.push((f.clone(), plain(&def.name), kind));
    }
    (!out.is_empty()).then_some(out)
}

fn composite_get(e: &Engine, vm: &mut Runtime, name: &str, raw: Option<&managed::Value>) -> R<Value> {
    let layout = e.layouts.get(vm, name)?;
    let mut s = match vm.default_value(&layout.ty) {
        Ok(Value::Struct(s)) => s,
        _ if direct_base(vm, &layout.ty, "System.ValueType") => Box::new(crysirror_dotnet::clr::value::StructValue::new(layout.ty)),
        _ => return Err(host(format!("{name} layout"))),
    };
    let fields = composite_fields(e, vm, name).ok_or_else(|| host(format!("{name} fields")))?;
    let empty = Fields::default();
    let src = match raw { Some(managed::Value::Struct(src)) => src, _ => &empty };
    for (handle, key, kind) in fields {
        let v = src.0.iter().find(|(n, _)| plain(n) == key).map(|(_, v)| v);
        let n = props::num(v).unwrap_or(0.0);
        s.fields.insert(handle, match kind {
            Kind::Bool => Value::I32(i32::from(n != 0.0)),
            Kind::Float => Value::F32(n as f32),
            Kind::Double => Value::F64(n),
            _ => Value::I32(n as i64 as i32),
        });
    }
    Ok(Value::Struct(s))
}

fn composite_set(e: &Engine, vm: &mut Runtime, name: &str, old: Option<&managed::Value>, value: &Value) -> R<managed::Value> {
    let fields = composite_fields(e, vm, name).ok_or_else(|| host(format!("{name} fields")))?;
    let Value::Struct(s) = value else { return Err(host(format!("{name} value"))) };
    let mut out = match old { Some(managed::Value::Struct(f)) => f.clone(), _ => Fields::default() };
    for (handle, key, kind) in fields {
        let v = s.fields.get(&handle).cloned().unwrap_or(Value::I32(0));
        let mv = match kind {
            Kind::Bool => managed::Value::Bool(bool_arg(&v)?),
            Kind::Float => managed::Value::Float(f64::from(f32_arg(&v)?)),
            Kind::Double => managed::Value::Float(match v { Value::F64(d) => d, other => f64::from(f32_arg(&other)?) }),
            _ => managed::Value::Int(i64::from(v.as_i32()?)),
        };
        match out.0.iter_mut().find(|(n, _)| plain(n) == key) {
            Some((_, slot)) => *slot = mv,
            None => out.0.push((key, mv)),
        }
    }
    Ok(managed::Value::Struct(out))
}

pub(super) fn path_for(ty: &str, prop: &str, f: &Fields) -> String {
    if let Some(a) = alias(ty, prop) {
        return a.to_owned();
    }
    let mut pascal = prop.to_owned();
    if let Some(c) = pascal.get_mut(0..1) {
        c.make_ascii_uppercase();
    }
    for candidate in [format!("m_{pascal}"), format!("m_{prop}"), prop.to_owned()] {
        if props::field(f, &candidate).is_some() {
            return candidate;
        }
    }
    format!("m_{pascal}")
}

/// Properties that are views of another field: the bits of the constraints
/// that `freezeRotation` covers.
fn frozen(ty: &str, prop: &str) -> Option<i64> {
    match (ty, prop) {
        ("UnityEngine.Rigidbody", "freezeRotation") => Some(0x70),
        ("UnityEngine.Rigidbody2D", "freezeRotation") => Some(4),
        _ => None,
    }
}

fn get(e: &Engine, vm: &mut Runtime, ty: &'static str, prop: &str, kind: Kind, this: Option<&Value>) -> R<Value> {
    let (f, file, id) = fields_of(e, vm, ty, this)?;
    if let Some(bits) = frozen(ty, prop) {
        return Ok(Value::I32(i32::from(f.int("m_Constraints").unwrap_or(0) & bits == bits)));
    }
    if (ty, prop) == ("UnityEngine.Rigidbody2D", "isKinematic") && let Some(body) = f.int("m_BodyType") {
        return Ok(Value::I32(i32::from(body == 1)));
    }
    let path = path_for(ty, prop, &f);
    let mut raw = props::field(&f, &path).cloned();
    if raw.is_none() && let Some(id) = id {
        let class = e.world()?.obj(id)?.class;
        raw = super::defaults::value(class, &path).map(props::P::initial);
    }
    let num = |d: f64| match &raw {
        Some(managed::Value::Struct(s)) => s.int("m_Bits").map(|b| b as f64).unwrap_or(d),
        other => props::num(other.as_ref()).unwrap_or(d),
    };
    Ok(match kind {
        // On in every new project; settings files from 2022.2 on carry it.
        Kind::Bool if ty == "UnityEngine.Physics" && prop == "invokeCollisionCallbacks" => Value::I32(i32::from(num(1.0) != 0.0)),
        Kind::Bool => Value::I32(i32::from(num(0.0) != 0.0)),
        Kind::Int => Value::I32(num(0.0) as i64 as i32),
        Kind::Long => Value::I64(num(0.0) as i64),
        Kind::Float => Value::F32(num(0.0) as f32),
        Kind::Double => Value::F64(num(0.0)),
        Kind::Str => match &raw {
            Some(managed::Value::String(s)) => e.string(vm, s)?.unwrap_or(Value::Null),
            _ => Value::Null,
        },
        Kind::Object => match &raw {
            Some(managed::Value::PPtr(p)) if p.file_id == props::INSTANCE_FILE => e.world()?.wrapper_opt(Some(p.path_id as i32)),
            Some(managed::Value::PPtr(p)) => match file {
                Some(file) => loader::load_pptr(e, vm, file, *p)?,
                None => Value::Null,
            },
            _ => Value::Null,
        },
        Kind::Composite(name) => composite_get(e, vm, name, raw.as_ref())?,
        Kind::Struct(name) => {
            let layout = e.layouts.get(vm, name)?;
            let n = layout.fields.len();
            match props::floats(raw.as_ref(), n) {
                Some(v) => e.layouts.make(vm, name, &v)?,
                None => match &raw {
                    Some(managed::Value::Int(i)) => e.layouts.make(vm, name, &[*i as f32])?,
                    _ => vm.default_value(&layout.ty)?,
                },
            }
        }
    })
}

fn set(e: &Engine, vm: &mut Runtime, ty: &'static str, prop: &str, kind: Kind, this: Option<&Value>, value: &Value) -> R<()> {
    let (f, _, id) = fields_of(e, vm, ty, this)?;
    let path = path_for(ty, prop, &f);
    let value = crate::native::math::deref(vm, value)?;
    if let Some(bits) = frozen(ty, prop) {
        let old = f.int("m_Constraints").unwrap_or(0);
        let new = if bool_arg(&value)? { old | bits } else { old & !bits };
        return store(e, ty, id, "m_Constraints", managed::Value::Int(new));
    }
    if (ty, prop) == ("UnityEngine.Rigidbody2D", "isKinematic") && f.int("m_BodyType").is_some() {
        return store(e, ty, id, "m_BodyType", managed::Value::Int(i64::from(bool_arg(&value)?)));
    }
    let v = match kind {
        Kind::Bool => managed::Value::Bool(bool_arg(&value)?),
        Kind::Int => managed::Value::Int(i64::from(value.as_i32()?)),
        Kind::Long => managed::Value::Int(value.as_i64()?),
        Kind::Float => managed::Value::Float(f64::from(f32_arg(&value)?)),
        Kind::Double => managed::Value::Float(match value {
            Value::F64(d) => d,
            other => f64::from(f32_arg(&other)?),
        }),
        Kind::Str => managed::Value::String(if value.is_null() { String::new() } else { crate::native::text(vm, &value)? }),
        Kind::Object => {
            let target = e.world()?.try_id(&value);
            managed::Value::PPtr(target.map_or(crate::PPtr::default(), |t| crate::PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(t) }))
        }
        Kind::Struct(name) => managed::Value::Floats(e.layouts.read(vm, name, &value)?),
        Kind::Composite(name) => composite_set(e, vm, name, props::field(&f, &path), &value)?,
    };
    store(e, ty, id, &path, v)
}

fn note(e: &Engine, ty: &str, prop: &str) {
    let key = format!("{ty}.{prop}");
    let first = e.statics().map(|mut s| s.used.insert(key.clone())).unwrap_or(false);
    if first {
        e.warn(format!("serialized-state property {key}"));
    }
}

/// Loading another scene additively or switching the active scene must
/// not discard a live material, lighting or fog set by the scene scripts.
pub(crate) fn release_scene(e: &Engine, handle: i32) -> R<()> {
    e.statics()?.settings.remove(&Some(handle));
    e.gfx()?.indirect.clear_environment(handle);
    Ok(())
}

// Unity 2019.4.9f1 retail returns these values after Reset, while
// preserving Behaviour.enabled and the owning GameObject/Transform.
fn install_render_component_reset_2019(vm: &mut Runtime, e: &Shared) {
    use managed::Value as F;
    use crate::native::world::Kind as ObjectKind;
    if !e.since(2018, 1) {
        return;
    }
    for (ty, class) in [("UnityEngine.Light", 108), ("UnityEngine.ReflectionProbe", 215)] {
        on(vm, e, ty, &["Reset"], 0, false, move |e, _, a| {
            let props: Vec<(&str, F)> = if class == 108 {
                vec![
                    ("type", F::Int(2)), ("color", F::Floats(vec![1.; 4])),
                    ("intensity", F::Float(1.)), ("bounceIntensity", F::Float(1.)),
                    ("range", F::Float(10.)), ("spotAngle", F::Float(30.)),
                    ("shadows", F::Int(0)), ("shadowStrength", F::Float(1.)),
                    ("shadowBias", F::Float(0.05)), ("shadowNormalBias", F::Float(0.4)),
                    ("shadowNearPlane", F::Float(0.2)), ("renderMode", F::Int(0)),
                    ("useColorTemperature", F::Bool(false)), ("colorTemperature", F::Float(6570.)),
                ]
            } else {
                vec![
                    ("size", F::Floats(vec![10.; 3])), ("center", F::Floats(vec![0.; 3])),
                    ("nearClipPlane", F::Float(0.3)), ("farClipPlane", F::Float(1000.)),
                    ("intensity", F::Float(1.)), ("boxProjection", F::Bool(false)),
                    ("hdr", F::Bool(true)), ("resolution", F::Int(128)), ("mode", F::Int(0)),
                    ("refreshMode", F::Int(0)), ("timeSlicingMode", F::Int(0)),
                    ("importance", F::Int(1)), ("blendDistance", F::Float(1.)),
                    ("clearFlags", F::Int(1)),
                ]
            };
            let mut w = e.world()?;
            let id = w.id(&a[0])?;
            let obj = w.obj_mut(id)?;
            if obj.class != class {
                return Err(host("wrong component type for Reset"));
            }
            let ObjectKind::Component(component) = &mut obj.kind else {
                return Err(host("Reset requires a live component"));
            };
            for (property, value) in props {
                let path = path_for(ty, property, &component.fields);
                props::set_field(&mut component.fields, &path, value);
            }
            let mut path = path_for(ty, "cullingMask", &component.fields);
            if class == 108 || matches!(props::field(&component.fields, &path), Some(F::Struct(_))) {
                path.push_str(".m_Bits");
            }
            props::set_field(&mut component.fields, &path, F::Int(-1));
            Ok(None)
        });
    }
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    install_render_component_reset_2019(vm, e);
    // These four fields are consumed by the existing forward point-light
    // packet. Fallbacks mirror that renderer, not a claim about fresh
    // original Unity object defaults.
    props::mono6_table(
        vm,
        e,
        "UnityEngine.Light",
        &[
            ("intensity", "m_Intensity", props::P::Float(1.)),
            ("range", "m_Range", props::P::Float(10.)),
            ("color", "m_Color", props::P::Color([1.; 4])),
            ("cullingMask", "m_CullingMask", props::P::Mask(-1)),
        ],
    );
    // These inputs affect the actual reflection selection and forward
    // packet, not just a managed property store. BlendDistance and texture
    // references need distinct behavior and are deliberately not registered.
    props::mono6_table(
        vm,
        e,
        "UnityEngine.ReflectionProbe",
        &[
            ("size", "m_BoxSize", props::P::Vec3([10.; 3])),
            ("center", "m_BoxOffset", props::P::Vec3([0.; 3])),
            ("intensity", "m_IntensityMultiplier", props::P::Float(1.)),
            ("boxProjection", "m_BoxProjection", props::P::Bool(false)),
            ("importance", "m_Importance", props::P::Int(1)),
        ],
    );
    if e.since(2019, 3) {
        on(vm, e, "UnityEngine.Rendering.GraphicsSettings", &["GetAllConfiguredRenderPipelines"], 0, true, |e, vm, _| {
            let (defaults, settings_file) = static_fields(e, "UnityEngine.Rendering.GraphicsSettings")?;
            let (quality_file, quality) = e.settings()?.quality.pipelines();
            let mut values = Vec::new();
            let default = defaults.pptr("m_CustomRenderPipeline");
            for (ptr, file) in std::iter::once((default, settings_file))
                .chain(quality.into_iter().map(|ptr| (Some(ptr), quality_file)))
            {
                let value = props::resolve_pointer(e, vm, file, ptr)?;
                if !value.is_null() {
                    values.push(value);
                }
            }
            let ty = e.managed_type(vm, "UnityEngine.ScriptableObject")?;
            Ok(Some(Value::Object(vm.new_array(ty, values)?)))
        });
    }
    for owner in ["UnityEngine.RenderSettings", "UnityEngine.LightmapSettings"] {
        super::on(vm,e,owner,&["Reset"],0,true,move |e,_,_|{
            let scene = scope(e,owner)?;
            if owner=="UnityEngine.RenderSettings" && let Some(id)=scene {e.gfx()?.indirect.clear_environment(id);}
            e.statics()?.settings.entry(scene).or_default().insert(owner.to_owned(),(Fields::default(),None));
            Ok(None)
        });
    }
    const RS: &str = "UnityEngine.RenderSettings";
    const EDITOR_RS: &str = "UnityEditor.Experimental.RenderSettings";
    // 2019.4 moved the same RenderSettings +340 flag (9614F0/961900).
    for owner in [EDITOR_RS, "UnityEngine.Experimental.GlobalIllumination.RenderSettings"] {
        super::on(vm,e,owner,&["get_useRadianceAmbientProbe"],0,true,|e,_,_|{
            Ok(crate::native::math::boolean(static_fields(e,RS)?.0.bool("m_UseRadianceAmbientProbe").unwrap_or(false)))
        });
        super::on(vm,e,owner,&["set_useRadianceAmbientProbe"],1,true,|e,_,a|{
            // Load the scene's settings first so the write is not dropped.
            static_fields(e,RS)?;
            store(e,RS,None,"m_UseRadianceAmbientProbe",managed::Value::Bool(a[0].as_i32()?!=0))?;
            Ok(None)
        });
    }
    let mut plans = Vec::new();
    let early = e.unity_version.starts_with("1.");
    let generated = super::generated_wrappers::applies(&e.unity_version);
    for &ty in CLASSES {
        let Ok(handle) = e.managed_type(vm, ty) else { continue };
        let Ok(asm) = vm.assembly(handle.assembly) else { continue };
        let Ok(def) = asm.type_def(handle.token) else { continue };
        for &t in &def.methods {
            let Ok(m) = asm.method(t) else { continue };
            let is_static = !m.signature.has_this;
            let arity = m.signature.params.len();
            if early {
                // The accessor is managed; `on` binds the call behind it.
                let Some(target) = super::early_wrappers::callee(asm, m) else { continue };
                if vm.has_named_binding(ty, &target.name, target.signature.params.len(), true) {
                    continue;
                }
            } else if generated && m.body.is_some() {
                let Some(target) = super::generated_wrappers::injected(asm, &def.methods, m) else { continue };
                if vm.has_any_binding(ty, &target.name, target.signature.params.len(), true)
                    || vm.has_named_binding(ty, &m.name, arity, is_static)
                    || super::generated_wrappers::is_planned(e, ty, &m.name, arity, is_static)
                {
                    continue;
                }
            } else if m.body.is_some() || m.flags & 0x0400 != 0 || vm.has_named_binding(ty, &m.name, arity, is_static) {
                continue;
            }
            let bare = m.name.strip_prefix("INTERNAL_").unwrap_or(&m.name);
            let (getter, prop) = match (bare.strip_prefix("get_"), bare.strip_prefix("set_")) {
                (Some(p), _) => (true, p.trim_end_matches("_Injected")),
                (_, Some(p)) => (false, p.trim_end_matches("_Injected")),
                _ => continue,
            };
            let sig = if getter && arity == 0 {
                m.signature.return_type.clone()
            } else if arity == 1 {
                match &m.signature.params[0] {
                    TypeSig::ByRef(inner) => (**inner).clone(),
                    other => other.clone(),
                }
            } else {
                continue;
            };
            plans.push((ty, m.name.clone(), prop.to_owned(), getter, arity, is_static, handle.assembly, sig));
        }
    }
    for (ty, name, prop, getter, arity, is_static, asm, sig) in plans {
        let Ok(value_ty) = vm.signature_type(asm, &sig, &[], &[]) else { continue };
        let Some(kind) = kind_of(e, vm, &value_ty) else { continue };
        #[cfg(test)]
        super::inventory::accessor(vm, asm, ty, &name, arity, is_static, "serialized-state");
        let label: &'static str = Box::leak(name.into_boxed_str());
        let prop: &'static str = Box::leak(prop.into_boxed_str());
        if getter {
            on(vm, e, ty, &[label], arity, is_static, move |e, vm, a| {
                note(e, ty, prop);
                let this = (!is_static).then(|| &a[0]);
                let v = get(e, vm, ty, prop, kind, this)?;
                if arity == 1 {
                    put(vm, &a[usize::from(!is_static)], v)?;
                    return Ok(None);
                }
                Ok(Some(v))
            });
        } else {
            on(vm, e, ty, &[label], arity, is_static, move |e, vm, a| {
                note(e, ty, prop);
                let this = (!is_static).then(|| &a[0]);
                set(e, vm, ty, prop, kind, this, &a[usize::from(!is_static)])?;
                Ok(None)
            });
        }
    }
}

pub(super) fn physics_vec3(e: &Engine, vm: &mut Runtime, name: &str, default: glam::Vec3) -> R<glam::Vec3> {
    let (fields, _, _) = fields_of(e, vm, "UnityEngine.Physics", None)?;
    Ok(fields.components(name).filter(|c| c.len() == 3).map_or(default, |c| glam::Vec3::new(c[0], c[1], c[2])))
}

pub(super) fn physics_flag(e: &Engine, vm: &mut Runtime, name:&str, default:bool) -> R<bool> {
    let (fields, _, _) = fields_of(e, vm, "UnityEngine.Physics", None)?;
    // The setting was called raycastsHitTriggers before 5.2.
    let old = if name == "m_QueriesHitTriggers" { fields.bool("m_RaycastsHitTriggers") } else { None };
    // 2022.2 replaced the automatic simulation switch with a mode: fixed
    // update, update, script.
    if name == "m_AutoSimulation" && let Some(mode) = fields.int("m_SimulationMode") {
        return Ok(mode != 2);
    }
    Ok(fields.bool(name).or(old).unwrap_or(default))
}

#[test]
#[ignore = "requires installed KKS Unity 2019 managed modules"]
fn installed_kks_2019_light_and_probe_reset_matches_original() -> anyhow::Result<()> {
    use crate::native::{bind::core, session, world::Kind as ObjectKind};
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine("2019.4.9f1", [640, 480]);
    super::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Reset", "Reset.unity", 0);
    e.world()?.active_scene = scene;
    let go = core::create_game_object(&e, &mut vm, None, "Reset owner", false)?;
    let transform = e.world()?.transform_of(go)?;
    for (name, numbers, vectors) in [
        ("UnityEngine.Light", vec![("type", 2.), ("intensity", 1.), ("bounceIntensity", 1.),
            ("range", 10.), ("spotAngle", 30.), ("shadows", 0.), ("shadowStrength", 1.),
            ("shadowBias", 0.05), ("shadowNormalBias", 0.4), ("shadowNearPlane", 0.2),
            ("renderMode", 0.), ("useColorTemperature", 0.), ("colorTemperature", 6570.)],
            vec![("color", vec![1.; 4])]),
        ("UnityEngine.ReflectionProbe", vec![("nearClipPlane", 0.3), ("farClipPlane", 1000.),
            ("intensity", 1.), ("boxProjection", 0.), ("hdr", 1.), ("resolution", 128.),
            ("mode", 0.), ("refreshMode", 0.), ("timeSlicingMode", 0.),
            ("importance", 1.), ("blendDistance", 1.), ("clearFlags", 1.)],
            vec![("size", vec![10.; 3]), ("center", vec![0.; 3])]),
    ] {
        let ty = vm.find_type(asm, name)?;
        let id = core::add_component(&e, &mut vm, go, &ty)?;
        let wrapper = {
            let mut w = e.world()?;
            let ObjectKind::Component(c) = &mut w.obj_mut(id)?.kind else { panic!("not component") };
            c.enabled = false;
            w.wrapper(id)?
        };
        props::update_fields(&e, id, |f| {
            for (property, expected) in &numbers {
                let path = path_for(name, property, f);
                props::set_field(f, &path, managed::Value::Float(expected + 11.));
            }
            for (property, expected) in &vectors {
                let path = path_for(name, property, f);
                props::set_field(f, &path, managed::Value::Floats(vec![42.; expected.len()]));
            }
        })?;
        let reset = vm.find_method(asm, name, "Reset", 0)?;
        for _ in 0..2 {
            vm.invoke(reset.clone(), &[wrapper.clone()])?;
            let w = e.world()?;
            let ObjectKind::Component(c) = &w.obj(id)?.kind else { panic!("not component") };
            assert!(!c.enabled);
            assert_eq!(c.go, go);
            assert_eq!(w.transform_of(go)?, transform);
            for &(property, expected) in &numbers {
                let path = path_for(name, property, &c.fields);
                assert_eq!(props::num(props::field(&c.fields, &path)), Some(expected), "{name}.{property}");
            }
            for (property, expected) in &vectors {
                let path = path_for(name, property, &c.fields);
                assert_eq!(props::floats(props::field(&c.fields, &path), expected.len()).as_ref(), Some(expected));
            }
            let mask = props::field(&c.fields, "m_CullingMask");
            let v = match mask {
                Some(managed::Value::Struct(s)) => s.int("m_Bits").map(|b| b as f64),
                _ => props::num(mask),
            };
            assert_eq!(v, Some(-1.));
        }
    }
    Ok(())
}
