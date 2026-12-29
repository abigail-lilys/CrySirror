// SPDX-License-Identifier: MPL-2.0
//! The property an animation binding drives. A generic binding names its
//! property by the CRC-32 of the serialized path (`m_Color.r`); sprites,
//! renderer materials, material properties, blend shapes and constraints
//! have their own codes (`customType`). Each binding is resolved once per
//! animated root and stays resolved while its object lives.
use crate::PPtr;
use crate::animator::{Binding, crc32};
use crate::managed::{self, Fields};
use crate::native::{Engine, R, assets::Files, bind::props, lifecycle, world::Kind};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, value::ManagedByRef};
use std::collections::HashMap;
use std::sync::Arc;

pub(super) mod generic;

const BLEND_SHAPE: u8 = 20;
const MATERIAL_SLOT: u8 = 21;
const MATERIAL_PROPERTY: u8 = 22;
const SPRITE: u8 = 23;
/// Serialized names of the RectTransform properties held by the hierarchy.
const RECT: [&str; 11] = [
    "m_AnchoredPosition.x", "m_AnchoredPosition.y", "m_SizeDelta.x", "m_SizeDelta.y", "m_AnchorMin.x", "m_AnchorMin.y",
    "m_AnchorMax.x", "m_AnchorMax.y", "m_Pivot.x", "m_Pivot.y", "m_LocalPosition.z",
];

/// The attribute and `customType` of a property that a legacy curve names.
pub(super) fn named(class: i32, name: &str) -> (u32, u8) {
    if let Some(shape) = name.strip_prefix("blendShape.") {
        return (crc32(shape), BLEND_SHAPE);
    }
    // Curves on the material itself (class 21) and on its renderer.
    let Some(property) = name.strip_prefix("material.").or((class == 21).then_some(name)) else {
        return (crc32(name), 0);
    };
    let hash = |n: &str| crc32(n) & 0x0fff_ffff;
    for (suffix, lane) in [(".scale.x", 0), (".scale.y", 1), (".offset.x", 2), (".offset.y", 3)] {
        if let Some(texture) = property.strip_suffix(suffix) {
            return (hash(&format!("{texture}_ST")) | lane << 28, MATERIAL_PROPERTY);
        }
    }
    let lane = property.rsplit_once('.').and_then(|(n, c)| "rgba".find(c).or("xyzw".find(c)).map(|i| (n, i as u32)));
    match lane {
        Some((n, lane)) => (hash(n) | lane << 28, MATERIAL_PROPERTY),
        None => (hash(property) | 0x8000_0000, MATERIAL_PROPERTY),
    }
}

/// Objects referenced by animated values. A sampled reference is its index
/// here, or -1 for none.
#[derive(Default)]
pub(crate) struct ObjectTable {
    index: HashMap<(Option<usize>, i32, i64), usize>,
    items: Vec<(Option<usize>, PPtr)>,
}

impl ObjectTable {
    pub(crate) fn intern(&mut self, file: Option<usize>, p: PPtr) -> f32 {
        if p.is_null() {
            return -1.;
        }
        let file = file.filter(|_| p.file_id != props::INSTANCE_FILE);
        let next = self.items.len();
        let i = *self.index.entry((file, p.file_id, p.path_id)).or_insert(next);
        if i == next {
            self.items.push((file, p));
        }
        i as f32
    }
}

/// Give the clip's object references their engine-wide values.
pub(super) fn intern(files: &mut Files, file: Option<usize>, clip: &mut crate::animator::Clip) {
    clip.object_values = clip.objects.iter().map(|&p| files.animated.intern(file, p)).collect();
}

#[derive(Clone, Debug)]
enum Slot {
    Missing,
    Active(i32),
    Enabled(i32),
    Rect { transform: i32, part: usize },
    /// A number or reference in the serialized fields of a native component.
    Field { id: i32, path: String },
    /// A field of a script: the handles from the object to the value.
    Script { id: i32, steps: Vec<Arc<crysirror_dotnet::clr::value::FieldHandle>>, boolean: bool },
    Material { id: i32, index: usize },
    MaterialProperty { id: i32, name: String, lane: Option<usize> },
    BlendShape { id: i32, index: usize },
}

impl Slot {
    fn object(&self) -> Option<i32> {
        match self {
            Slot::Missing => None,
            Slot::Active(id) | Slot::Enabled(id) | Slot::Rect { transform: id, .. } | Slot::Field { id, .. } | Slot::Script { id, .. }
            | Slot::Material { id, .. } | Slot::MaterialProperty { id, .. } | Slot::BlendShape { id, .. } => Some(*id),
        }
    }
}

#[derive(Default)]
pub(crate) struct Bound {
    hierarchy: (u64, u64),
    paths: HashMap<u32, i32>,
    slots: HashMap<(Binding, u32), Slot>,
}

/// The resolved bindings of one animated root, returned to the engine when
/// the guard ends.
pub(super) struct Root<'a> {
    e: &'a Engine,
    root: i32,
    bound: Bound,
}

impl Drop for Root<'_> {
    fn drop(&mut self) {
        if let Ok(mut roots) = self.e.animated.lock() {
            roots.insert(self.root, std::mem::take(&mut self.bound));
        }
    }
}

impl<'a> Root<'a> {
    pub(super) fn open(e: &'a Engine, root: i32) -> R<Self> {
        let bound = {
            let mut roots = crate::native::lock(&e.animated, "animated")?;
            if roots.len() > 256 {
                let w = e.world()?;
                roots.retain(|id, _| w.objects.contains_key(id));
            }
            roots.remove(&root).unwrap_or_default()
        };
        Ok(Self { e, root, bound })
    }

    /// The GameObject at a clip path. A path stays bound to its object until
    /// the object is destroyed.
    pub(super) fn target(&mut self, path: u32) -> R<Option<i32>> {
        let w = self.e.world()?;
        if let Some(&go) = self.bound.paths.get(&path)
            && w.go(go).is_ok()
        {
            return Ok(Some(go));
        }
        let now = w.hierarchy_revision();
        if self.bound.hierarchy != now {
            self.bound.paths = super::pose::targets(&w, self.root)?;
            self.bound.hierarchy = now;
            // Objects may have appeared under names that had none.
            self.bound.slots.retain(|_, s| s.object().is_some_and(|id| w.objects.contains_key(&id)));
            return Ok(self.bound.paths.get(&path).copied());
        }
        Ok(None)
    }

    fn slot(&mut self, vm: &mut Runtime, go: i32, b: &Binding, script: Option<&str>) -> R<Slot> {
        let key = (b.clone(), script.map_or(0, crc32));
        if let Some(s) = self.bound.slots.get(&key)
            && match s.object() {
                Some(id) => self.e.world()?.objects.contains_key(&id),
                None => true,
            }
        {
            return Ok(s.clone());
        }
        let s = resolve(self.e, vm, go, b, script)?;
        if matches!(s, Slot::Missing) {
            self.e.warn(format!("unsupported animation binding class {} attribute {} custom {} (path {})", b.class_id, b.attribute, b.custom, b.path));
        }
        self.bound.slots.insert(key, s.clone());
        Ok(s)
    }

    /// The live value of a property, before an animation writes it.
    pub(super) fn read(&mut self, vm: &mut Runtime, go: i32, b: &Binding, script: Option<&str>) -> R<Option<f32>> {
        let slot = self.slot(vm, go, b, script)?;
        Self::read_slot(self.e, vm, slot, b.pptr)
    }

    fn read_slot(e: &Engine, vm: &mut Runtime, slot: Slot, pptr: bool) -> R<Option<f32>> {
        Ok(match slot {
            Slot::Missing => None,
            Slot::Active(go) => Some(f32::from(u8::from(e.world()?.go(go)?.active_self))),
            Slot::Enabled(id) => {
                let w = e.world()?;
                Some(f32::from(u8::from(match &w.obj(id)?.kind {
                    Kind::Script(s) => s.enabled,
                    Kind::Component(c) => c.fields.bool("m_Enabled").unwrap_or(c.enabled),
                    _ => return Ok(None),
                })))
            }
            Slot::Rect { transform, part } => {
                let w = e.world()?;
                let Some(r) = &w.tr(transform)?.rect else { return Ok(None) };
                let pair = [r.anchored_position, r.size_delta, r.anchor_min, r.anchor_max, r.pivot];
                Some(match pair.get(part / 2) {
                    Some(v) => v[part % 2],
                    None => w.local_position(transform)?.z,
                })
            }
            Slot::Field { id, path } if pptr => {
                let (v, file) = props::with_fields(e, id, |f, file| (props::field(f, &path).cloned(), file))?;
                let Some(managed::Value::PPtr(p)) = v else { return Ok(None) };
                Some(e.files()?.animated.intern(file, p))
            }
            Slot::Field { id, path } => props::with_fields(e, id, |f, _| number_at(f, &path))?,
            Slot::Script { id, steps, .. } => {
                let Some(at) = place(e, vm, id, &steps)? else { return Ok(None) };
                let v = vm.read_byref(&at)?;
                if pptr {
                    let target = e.world()?.try_id(&v);
                    return Ok(Some(target.map_or(Ok(-1.), |id| reference(e, id))?));
                }
                match v {
                    Value::F32(v) => Some(v),
                    Value::F64(v) => Some(v as f32),
                    Value::I32(v) => Some(v as f32),
                    Value::I64(v) => Some(v as f32),
                    _ => None,
                }
            }
            Slot::Material { id, index } => {
                let ids = crate::native::bind::renderer::shared_materials(e, vm, id)?;
                match ids.get(index) {
                    Some(&Some(m)) => Some(reference(e, m)?),
                    Some(None) => Some(-1.),
                    None => None,
                }
            }
            Slot::MaterialProperty { id, name, lane } => material_value(e, vm, id, &name, lane)?,
            Slot::BlendShape { id, index } => Some(blend_weights(e, id)?.get(index).copied().unwrap_or(0.)),
        })
    }

    /// Write one sampled value. Returns the script whose field changed.
    pub(super) fn write(&mut self, vm: &mut Runtime, go: i32, b: &Binding, script: Option<&str>, value: f32) -> R<Option<i32>> {
        let slot = self.slot(vm, go, b, script)?;
        Self::write_slot(self.e, vm, slot, b.pptr, value)
    }

    fn write_slot(e: &Engine, vm: &mut Runtime, slot: Slot, pptr: bool, value: f32) -> R<Option<i32>> {
        match slot {
            Slot::Missing => {}
            Slot::Active(go) => crate::native::bind::core::set_active(e, vm, go, value > 0.5)?,
            Slot::Enabled(id) => {
                let enabled = value > 0.5;
                if Self::read_slot(e, vm, Slot::Enabled(id), false)? != Some(f32::from(u8::from(enabled))) {
                    crate::native::bind::core::set_behaviour_enabled(e, vm, id, enabled, true)?;
                }
            }
            Slot::Rect { transform, part } => {
                let mut w = e.world()?;
                if part == 10 {
                    let mut p = w.local_position(transform)?;
                    p.z = value;
                    w.set_local_position(transform, p)?;
                } else if let Some(r) = &mut w.tr_mut(transform)?.rect {
                    let v = match part / 2 {
                        0 => &mut r.anchored_position,
                        1 => &mut r.size_delta,
                        2 => &mut r.anchor_min,
                        3 => &mut r.anchor_max,
                        _ => &mut r.pivot,
                    };
                    v[part % 2] = value;
                }
                w.mark_animated(transform, 1);
            }
            Slot::Field { id, path } => {
                let object = if pptr { Some(object(e, vm, value)?) } else { None };
                let target = object.as_ref().map(|v| e.world().map(|w| w.try_id(v))).transpose()?;
                props::update_fields(e, id, |f| {
                    let slot = match leaf(f, &path) {
                        Some(Leaf::Value(v)) => v,
                        Some(Leaf::Lane(v)) => return *v = value,
                        None => return,
                    };
                    match (slot, target) {
                        (slot, Some(t)) => *slot = managed::Value::PPtr(t.map_or(PPtr::default(), |t| PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(t) })),
                        (managed::Value::Float(v), None) => *v = f64::from(value),
                        (managed::Value::Int(v), None) => *v = value.round() as i64,
                        (managed::Value::Bool(v), None) => *v = value > 0.5,
                        _ => {}
                    }
                })?;
            }
            Slot::Script { id, steps, boolean } => {
                let Some(at) = place(e, vm, id, &steps)? else { return Ok(None) };
                let old = vm.read_byref(&at)?;
                let new = if pptr {
                    object(e, vm, value)?
                } else {
                    match old {
                        Value::F32(_) => Value::F32(value),
                        Value::F64(_) => Value::F64(f64::from(value)),
                        Value::I32(_) if boolean => Value::I32(i32::from(value > 0.5)),
                        Value::I32(_) => Value::I32(value.round() as i32),
                        Value::I64(_) => Value::I64(value.round() as i64),
                        _ => return Ok(None),
                    }
                };
                if new == old {
                    return Ok(None);
                }
                vm.write_byref(&at, new)?;
                return Ok(Some(id));
            }
            Slot::Material { id, index } => {
                let object = object(e, vm, value)?;
                let target = e.world()?.try_id(&object);
                let mut ids = crate::native::bind::renderer::shared_materials(e, vm, id)?;
                if ids.get(index).is_some_and(|m| *m != target) {
                    ids[index] = target;
                    crate::native::bind::renderer::set_shared(e, id, &ids)?;
                }
            }
            Slot::MaterialProperty { id, name, lane } => {
                let base = match lane {
                    Some(_) => material_vector(e, vm, id, &name)?.unwrap_or_default(),
                    None => glam::Vec4::ZERO,
                };
                let mut g = e.gfx()?;
                let block = Arc::make_mut(g.property_blocks.entry((id, -1)).or_default());
                match lane {
                    None => {
                        block.floats.insert(name, value);
                    }
                    Some(i) => block.colors.entry(name).or_insert(base)[i] = value,
                }
            }
            Slot::BlendShape { id, index } => {
                let mut weights = blend_weights(e, id)?;
                if weights.len() <= index {
                    weights.resize(index + 1, 0.);
                }
                if weights[index].to_bits() != value.to_bits() {
                    weights[index] = value;
                    props::update_fields(e, id, |f| props::set_field(f, "m_BlendShapeWeights", managed::Value::Floats(weights)))?;
                }
            }
        }
        Ok(None)
    }
}

/// The sampled value of a live object.
fn reference(e: &Engine, id: i32) -> R<f32> {
    Ok(e.files()?.animated.intern(None, PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(id) }))
}

/// The object a sampled reference designates.
pub(super) fn object(e: &Engine, vm: &mut Runtime, value: f32) -> R<Value> {
    if !(value >= 0.) {
        return Ok(Value::Null);
    }
    let item = e.files()?.animated.items.get(value as usize).copied();
    let Some((file, p)) = item else { return Ok(Value::Null) };
    props::resolve_pointer(e, vm, file, Some(p))
}

fn blend_weights(e: &Engine, id: i32) -> R<Vec<f32>> {
    props::with_fields(e, id, |f, _| props::floats(f.get("m_BlendShapeWeights"), 0).unwrap_or_default())
}

fn material_vector(e: &Engine, vm: &mut Runtime, renderer: i32, name: &str) -> R<Option<glam::Vec4>> {
    if let Some(v) = e.gfx()?.property_blocks.get(&(renderer, -1)).and_then(|b| b.colors.get(name).copied()) {
        return Ok(Some(v));
    }
    let texture = name.strip_suffix("_ST");
    for m in crate::native::bind::renderer::shared_materials(e, vm, renderer)?.into_iter().flatten() {
        let m = crate::native::bind::material::material(e, vm, m)?;
        if let Some(v) = m.colors.get(name) {
            return Ok(Some(*v));
        }
        if let Some(t) = texture.and_then(|t| m.textures.get(t)) {
            return Ok(Some(glam::Vec4::new(t.scale.x, t.scale.y, t.offset.x, t.offset.y)));
        }
        if let Some((_, v)) = crate::native::bind::material::declared_property(e, &m, name)? {
            return Ok(Some(glam::Vec4::from_array(v)));
        }
    }
    Ok(None)
}

fn material_value(e: &Engine, vm: &mut Runtime, renderer: i32, name: &str, lane: Option<usize>) -> R<Option<f32>> {
    if let Some(i) = lane {
        return Ok(material_vector(e, vm, renderer, name)?.map(|v| v[i]));
    }
    if let Some(v) = e.gfx()?.property_blocks.get(&(renderer, -1)).and_then(|b| b.floats.get(name).copied()) {
        return Ok(Some(v));
    }
    for m in crate::native::bind::renderer::shared_materials(e, vm, renderer)?.into_iter().flatten() {
        let m = crate::native::bind::material::material(e, vm, m)?;
        if let Some(v) = m.floats.get(name) {
            return Ok(Some(*v));
        }
        if let Some((_, v)) = crate::native::bind::material::declared_property(e, &m, name)? {
            return Ok(Some(v[0]));
        }
    }
    Ok(None)
}

/// The storage of a script field, entered through structs and serialized
/// class instances.
fn place(e: &Engine, vm: &Runtime, id: i32, steps: &[Arc<crysirror_dotnet::clr::value::FieldHandle>]) -> R<Option<ManagedByRef>> {
    let mut object = e.world()?.obj(id)?.wrapper.object();
    let Some((last, path)) = steps.split_last() else { return Ok(None) };
    let mut parent: Option<ManagedByRef> = None;
    let enter = |parent: Option<ManagedByRef>, object, field: &Arc<crysirror_dotnet::clr::value::FieldHandle>| match parent {
        Some(p) => ManagedByRef::StructField { parent: Box::new(p), field: field.clone() },
        None => ManagedByRef::Field { object, field: field.clone() },
    };
    for field in path {
        let at = enter(parent.take(), object, field);
        match vm.read_byref(&at)? {
            Value::Object(o) => object = o,
            Value::Struct(_) => parent = Some(at),
            _ => return Ok(None),
        }
    }
    Ok(Some(enter(parent, object, last)))
}

/// Component names of vectors, colors and rectangles by position.
const LANES: [[&str; 4]; 3] = [["x", "y", "z", "w"], ["r", "g", "b", "a"], ["x", "y", "width", "height"]];

/// One number or reference inside serialized fields. Setters store vectors
/// as plain number lists; serialized ones are structs.
enum Leaf<'a> {
    Value(&'a mut managed::Value),
    Lane(&'a mut f32),
}

/// Dotted path with numeric segments indexing arrays.
fn leaf<'a>(f: &'a mut Fields, path: &str) -> Option<Leaf<'a>> {
    let mut parts = path.split('.');
    let head = parts.next()?;
    let mut v = &mut f.0.iter_mut().find(|(n, _)| n == head)?.1;
    for part in parts {
        v = match v {
            managed::Value::Struct(s) => &mut s.0.iter_mut().find(|(n, _)| n == part)?.1,
            managed::Value::Array(items) => items.get_mut(part.parse::<usize>().ok()?)?,
            managed::Value::Floats(items) => {
                let lane = LANES.iter().find_map(|names| names.iter().position(|n| *n == part))?;
                return items.get_mut(lane).map(Leaf::Lane);
            }
            _ => return None,
        };
    }
    Some(Leaf::Value(v))
}

fn number_at(f: &Fields, path: &str) -> Option<f32> {
    if let Some(v) = props::field(f, path) {
        return props::num(Some(v)).map(|v| v as f32);
    }
    let (base, part) = path.rsplit_once('.')?;
    let managed::Value::Floats(items) = props::field(f, base)? else { return None };
    items.get(LANES.iter().find_map(|names| names.iter().position(|n| *n == part))?).copied()
}

/// The path of the number or reference whose serialized path hashes to
/// `want`; the returned path indexes arrays by plain numbers.
fn find_field(f: &Fields, want: u32) -> Option<String> {
    fn visit(v: &managed::Value, name: String, path: String, want: u32, depth: usize) -> Option<String> {
        match v {
            managed::Value::Struct(s) if depth < 8 => {
                s.0.iter().find_map(|(n, v)| visit(v, format!("{name}.{n}"), format!("{path}.{n}"), want, depth + 1))
            }
            // Large tables hold data, not animated properties.
            managed::Value::Array(items) if depth < 8 && items.len() <= 64 => items
                .iter()
                .enumerate()
                .find_map(|(i, v)| visit(v, format!("{name}.Array.data[{i}]"), format!("{path}.{i}"), want, depth + 1)),
            managed::Value::Floats(items) if items.len() <= 4 => LANES.iter().find_map(|names| {
                names.iter().take(items.len()).find(|n| crc32(&format!("{name}.{n}")) == want).map(|n| format!("{path}.{n}"))
            }),
            managed::Value::Float(_) | managed::Value::Int(_) | managed::Value::Bool(_) | managed::Value::PPtr(_) => {
                (crc32(&name) == want).then_some(path)
            }
            _ => None,
        }
    }
    f.0.iter().find_map(|(n, v)| visit(v, n.clone(), n.clone(), want, 0))
}

/// A component added by a script starts without serialized fields: give the
/// animated one its default.
fn properties(e: &Engine, vm: &mut Runtime, id: i32, class: i32) -> R<Vec<(&'static str, props::P)>> {
    use props::P;
    let mut rows: Vec<(&'static str, P)> = crate::native::bind::defaults::properties(class).copied().collect();
    let ty = e.world()?.obj(id)?.ty.clone();
    let tables: Vec<(&'static str, Vec<(&'static str, P)>)> = {
        let all = crate::native::lock(&e.property_defaults, "property defaults")?;
        all.iter().map(|(name, rows)| (*name, rows.clone())).collect()
    };
    for (name, more) in tables {
        // The tables name classes of every release.
        if e.managed_type_if_loaded(vm, name)?.is_some() && e.derives(vm, &ty, name)? {
            rows.extend(more);
        }
    }
    Ok(rows)
}

fn materialize(e: &Engine, vm: &mut Runtime, id: i32, class: i32, want: u32) -> R<Option<String>> {
    for (path, kind) in properties(e, vm, id, class)? {
        let mut f = Fields::default();
        props::set_field(&mut f, path, kind.initial());
        if let Some(found) = find_field(&f, want) {
            ensure_field(e, id, path, kind.initial())?;
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// Constraint properties are numbered; list entries keep their index above
/// the low byte.
fn constraint(custom: u8, attribute: u32) -> Option<String> {
    let axes = |i: u32| ["x", "y", "z"][i as usize];
    let entry = attribute >> 8;
    let source = |weight: bool| format!("m_Sources.{entry}.{}", if weight { "weight" } else { "sourceTransform" });
    let property = attribute & 0xf;
    let simple = |rest: &str, offset: &str, affect: &str| match property {
        0..=2 => Some(format!("{rest}.{}", axes(property))),
        3 => Some("m_Weight".into()),
        4..=6 => Some(format!("{offset}.{}", axes(property - 4))),
        7..=9 => Some(format!("{affect}{}", ["X", "Y", "Z"][property as usize - 7])),
        10 => Some("m_Active".into()),
        11 | 12 => Some(source(property == 12)),
        _ => None,
    };
    match custom {
        31 => simple("m_RestTranslation", "m_TranslationOffset", "m_AffectTranslation"),
        32 => simple("m_RestRotation", "m_RotationOffset", "m_AffectRotation"),
        33 => simple("m_ScaleAtRest", "m_ScalingOffset", "m_AffectScaling"),
        34 => match property {
            0 => Some("m_Weight".into()),
            1..=3 => Some(format!("m_AffectRotation{}", ["X", "Y", "Z"][property as usize - 1])),
            4 => Some("m_Active".into()),
            5 => Some("m_WorldUpObject".into()),
            6 | 7 => Some(source(property == 7)),
            _ => None,
        },
        35 => match property {
            0 => Some("m_Weight".into()),
            1..=3 => Some(format!("m_AffectTranslation{}", ["X", "Y", "Z"][property as usize - 1])),
            4..=6 => Some(format!("m_AffectRotation{}", ["X", "Y", "Z"][property as usize - 4])),
            7 => Some("m_Active".into()),
            8..=10 => Some(format!("m_TranslationOffsets.{entry}.{}", axes(property - 8))),
            11..=13 => Some(format!("m_RotationOffsets.{entry}.{}", axes(property - 11))),
            _ => Some(source(property == 15)),
        },
        36 => match property {
            0 => Some("m_Weight".into()),
            1 => Some("m_Active".into()),
            2 => Some("m_WorldUpObject".into()),
            3 | 4 => Some(source(property == 4)),
            5 => Some("m_Roll".into()),
            _ => None,
        },
        _ => None,
    }
}

/// Fields of `ty` (through structs and serializable classes) whose dotted
/// path hashes to `want`, and whether the last one is a Boolean.
fn find_script_field(
    vm: &mut Runtime, ty: &TypeHandle, prefix: &str, want: u32, depth: usize,
) -> R<Option<(Vec<Arc<crysirror_dotnet::clr::value::FieldHandle>>, bool)>> {
    let mut nested = Vec::new();
    for f in vm.instance_fields(ty)? {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        let path = if prefix.is_empty() { name } else { format!("{prefix}.{name}") };
        let field = vm.field_type(&f)?;
        if crc32(&path) == want {
            let boolean = vm.type_name(&field)? == "System.Boolean";
            return Ok(Some((vec![Arc::new(f)], boolean)));
        }
        if depth < 6 && !field.is_builtin() && field.token >> 24 == 2 {
            // Structs are sealed layouts; classes nest only when serializable.
            let serializable = vm.assembly(field.assembly)?.type_def(field.token)?.flags & 0x2000 != 0;
            if serializable || vm.is_value_type(&field)? {
                nested.push((f, field, path));
            }
        }
    }
    for (f, field, path) in nested {
        if &field == ty {
            continue;
        }
        if let Some((mut steps, boolean)) = find_script_field(vm, &field, &path, want, depth + 1)? {
            steps.insert(0, Arc::new(f));
            return Ok(Some((steps, boolean)));
        }
    }
    Ok(None)
}

fn resolve(e: &Engine, vm: &mut Runtime, go: i32, b: &Binding, script: Option<&str>) -> R<Slot> {
    if b.class_id == 1 {
        return Ok(if b.attribute == crc32("m_IsActive") { Slot::Active(go) } else { Slot::Missing });
    }
    if b.class_id == 224 {
        let transform = e.world()?.transform_of(go)?;
        return Ok(RECT.iter().position(|n| crc32(n) == b.attribute).map_or(Slot::Missing, |part| Slot::Rect { transform, part }));
    }
    let components: Vec<(i32, i32, TypeHandle)> = {
        let w = e.world()?;
        w.go(go)?.components.iter().filter_map(|&id| w.obj(id).ok().map(|o| (id, o.class, o.ty.clone()))).collect()
    };
    if b.class_id == 114 {
        for (id, _, ty) in components {
            if !matches!(e.world()?.obj(id)?.kind, Kind::Script(_)) {
                continue;
            }
            // A legacy curve names no script: the field identifies it.
            if let Some(name) = script
                && !e.derives(vm, &ty, name)?
            {
                continue;
            }
            if b.attribute == crc32("m_Enabled") {
                return Ok(Slot::Enabled(id));
            }
            if let Some((steps, boolean)) = find_script_field(vm, &ty, "", b.attribute, 0)? {
                return Ok(Slot::Script { id, steps, boolean });
            }
        }
        return Ok(Slot::Missing);
    }
    // A curve on a material animates the renderer that shows it.
    const RENDERERS: [i32; 9] = [23, 137, 212, 96, 120, 199, 227, 26, 1971053207];
    let matches = |class: i32| class == b.class_id || b.class_id == 21 && RENDERERS.contains(&class);
    let Some(id) = components.iter().find(|(_, class, _)| matches(*class)).map(|c| c.0) else {
        return Ok(Slot::Missing);
    };
    match b.custom {
        BLEND_SHAPE => {
            let Some(mesh) = props::object_id(e, vm, id, "m_Mesh")? else { return Ok(Slot::Missing) };
            let mesh = crate::native::bind::mesh::mesh(e, mesh)?;
            let index = mesh.skin.as_ref().and_then(|s| s.shapes.iter().position(|s| crc32(&s.name) == b.attribute));
            return Ok(index.map_or(Slot::Missing, |index| Slot::BlendShape { id, index }));
        }
        MATERIAL_SLOT => return Ok(Slot::Material { id, index: b.attribute as usize }),
        MATERIAL_PROPERTY => {
            let want = b.attribute & 0x0fff_ffff;
            for m in crate::native::bind::renderer::shared_materials(e, vm, id)?.into_iter().flatten() {
                let m = crate::native::bind::material::material(e, vm, m)?;
                for name in crate::native::bind::material::property_names(e, &m)? {
                    if crc32(&name) & 0x0fff_ffff == want {
                        let lane = (b.attribute & 0x8000_0000 == 0).then_some((b.attribute >> 28 & 3) as usize);
                        return Ok(Slot::MaterialProperty { id, name, lane });
                    }
                }
            }
            return Ok(Slot::Missing);
        }
        SPRITE if b.attribute == 0 => {
            ensure_field(e, id, "m_Sprite", managed::Value::PPtr(PPtr::default()))?;
            return Ok(Slot::Field { id, path: "m_Sprite".into() });
        }
        _ => {}
    }
    if b.attribute == crc32("m_Enabled") {
        return Ok(Slot::Enabled(id));
    }
    let path = match constraint(b.custom, b.attribute) {
        Some(path) => props::with_fields(e, id, |f, _| props::field(f, &path).is_some())?.then_some(path),
        None => props::with_fields(e, id, |f, _| find_field(f, b.attribute))?,
    };
    if let Some(path) = path {
        return Ok(Slot::Field { id, path });
    }
    Ok(materialize(e, vm, id, b.class_id, b.attribute)?.map_or(Slot::Missing, |path| Slot::Field { id, path }))
}

fn ensure_field(e: &Engine, id: i32, name: &str, v: managed::Value) -> R<()> {
    if props::with_fields(e, id, |f, _| props::field(f, name).is_none())? {
        props::update_fields(e, id, |f| props::set_field(f, name, v))?;
    }
    Ok(())
}

pub(super) fn notify(e: &Engine, vm: &mut Runtime, changed: Vec<i32>) -> R<()> {
    for id in changed {
        lifecycle::send(e, vm, id, "OnDidApplyAnimationProperties")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialized_paths_resolve_by_their_hash() {
        let number = managed::Value::Float;
        let fields = |v: Vec<(&str, managed::Value)>| Fields(v.into_iter().map(|(n, v)| (n.to_owned(), v)).collect());
        let mut f = fields(vec![
            ("m_Color", managed::Value::Struct(fields(vec![("r", number(1.)), ("a", number(0.5))]))),
            ("m_Sources", managed::Value::Array(vec![managed::Value::Struct(fields(vec![("weight", number(0.25))])); 2])),
        ]);
        assert_eq!(find_field(&f, crc32("m_Color.a")).as_deref(), Some("m_Color.a"));
        assert_eq!(find_field(&f, crc32("m_Sources.Array.data[1].weight")).as_deref(), Some("m_Sources.1.weight"));
        assert_eq!(find_field(&f, crc32("m_Color")), None);
        let Some(Leaf::Value(v)) = leaf(&mut f, "m_Sources.1.weight") else { panic!("weight") };
        *v = number(0.75);
        assert_eq!(number_at(&f, "m_Sources.1.weight"), Some(0.75));
        // The same color after a script set it.
        props::set_field(&mut f, "m_Color", managed::Value::Floats(vec![1., 0.5, 0.25, 0.]));
        assert_eq!(find_field(&f, crc32("m_Color.b")).as_deref(), Some("m_Color.b"));
        assert_eq!(number_at(&f, "m_Color.b"), Some(0.25));
        assert_eq!(constraint(35, 9 | 2 << 8).as_deref(), Some("m_TranslationOffsets.2.y"));
        assert_eq!(constraint(31, 12 | 1 << 8).as_deref(), Some("m_Sources.1.weight"));
        assert_eq!(constraint(0, 3), None);
    }

    #[test]
    fn legacy_names_carry_the_material_component() {
        let color = crc32("_Color") & 0x0fff_ffff;
        assert_eq!(named(23, "material._Color.b"), (color | 2 << 28, MATERIAL_PROPERTY));
        assert_eq!(named(21, "_Color.a"), (color | 3 << 28, MATERIAL_PROPERTY));
        assert_eq!(named(21, "_MainTex.offset.x"), (crc32("_MainTex_ST") & 0x0fff_ffff | 2 << 28, MATERIAL_PROPERTY));
        assert_eq!(named(23, "material._Cutoff"), (crc32("_Cutoff") & 0x0fff_ffff | 0x8000_0000, MATERIAL_PROPERTY));
        assert_eq!(named(137, "blendShape.smile"), (crc32("smile"), BLEND_SHAPE));
        assert_eq!(named(108, "m_Intensity"), (crc32("m_Intensity"), 0));
    }

    #[test]
    fn references_keep_one_value_per_object() {
        let mut t = ObjectTable::default();
        let p = PPtr { file_id: 1, path_id: 9 };
        assert_eq!(t.intern(Some(3), PPtr::default()), -1.);
        assert_eq!([t.intern(Some(3), p), t.intern(Some(4), p), t.intern(Some(3), p)], [0., 1., 0.]);
    }
}
