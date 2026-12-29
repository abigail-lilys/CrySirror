// SPDX-License-Identifier: MPL-2.0
//! Serialized objects to native objects with managed wrappers. Loading a
//! pointer registers its target immediately; script field restores are
//! queued and drained by the outermost load so reference chains never
//! recurse through the native stack.
use super::{
    Engine, R, anyhow_err, assets::Source, classes, host,
    serial::{self, Context},
    world::{self, Component, GameObject, Kind, RectData, Script, Transform},
};
use crate::{PPtr, managed::{self, Fields}};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, value::{ManagedByRef, ObjectData}};
use glam::{Quat, Vec2, Vec3};
use std::collections::HashMap;

mod legacy3_scalars;

/// Scene handle of objects that belong to an asset (prefab) rather than a scene.
pub(crate) const ASSET_SCENE: i32 = 0;

#[derive(Default)]
pub(crate) struct Pending {
    restores: Vec<(i32, Restore)>,
    draining: bool,
}

enum Restore {
    TypeTree { file: usize, fields: Fields },
    Historical(legacy3_scalars::RestoreFields),
}

fn tag_name(engine: &Engine, tag: i64) -> String {
    match tag {
        0 => "Untagged".into(),
        1 => "Respawn".into(),
        2 => "Finish".into(),
        3 => "EditorOnly".into(),
        5 => "MainCamera".into(),
        6 => "Player".into(),
        7 => "GameController".into(),
        t if t >= 20000 => engine.tags.get((t - 20000) as usize).cloned().unwrap_or_default(),
        _ => "Untagged".into(),
    }
}

pub(crate) fn tag_index(engine: &Engine, tag: &str) -> Option<i64> {
    Some(match tag {
        "Untagged" => 0,
        "Respawn" => 1,
        "Finish" => 2,
        "EditorOnly" => 3,
        "MainCamera" => 5,
        "Player" => 6,
        "GameController" => 7,
        other => 20000 + engine.tags.iter().position(|t| t == other)? as i64,
    })
}

fn vec3(f: &Fields, name: &str, default: Vec3) -> Vec3 {
    f.components(name).filter(|v| v.len() >= 3).map_or(default, |v| Vec3::new(v[0], v[1], v[2]))
}
fn vec2(f: &Fields, name: &str, default: Vec2) -> Vec2 {
    f.components(name).filter(|v| v.len() >= 2).map_or(default, |v| Vec2::new(v[0], v[1]))
}

/// The managed script class of a MonoBehaviour's `m_Script`.
pub(super) fn script_type(
    engine: &Engine,
    vm: &mut Runtime,
    file: usize,
    script: PPtr,
    require_mono_script: bool,
) -> R<Option<TypeHandle>> {
    if script.is_null() {
        return Ok(None);
    }
    let fields = {
        let mut files = engine.files()?;
        let Some(target) = files.resolve(file, script.file_id).map_err(anyhow_err)? else {
            return Ok(None);
        };
        let source = Source { file: target, path_id: script.path_id };
        if require_mono_script
            && files.info(source).map_err(anyhow_err)?.class_id != crate::class_id::MONO_SCRIPT
        {
            return Err(host("Unity legacy m_Script must point to a MonoScript"));
        }
        files.decode(source).map_err(anyhow_err)?
    };
    let class = fields.string("m_ClassName").unwrap_or_default();
    let ns = fields.string("m_Namespace").unwrap_or_default();
    let assembly = fields.string("m_AssemblyName").or_else(|| fields.string("m_AssemblyIdentifier")).unwrap_or_default();
    let resolved = engine.files()?.script_aliases.get(assembly).cloned();
    let assembly = resolved.as_deref().unwrap_or(assembly);
    let full = if ns.is_empty() { class.to_owned() } else { format!("{ns}.{class}") };
    let asm = assembly.strip_suffix(".dll").unwrap_or(assembly);
    let mut found = vm
        .assemblies()
        .filter(|(_, a)| a.name.eq_ignore_ascii_case(asm))
        .find_map(|(id, _)| vm.find_type(id, &full).ok());
    // Built-in resources name the monolithic UnityEngine.dll; module players
    // (2017.2+) keep its types in UnityEngine.*Module assemblies.
    if found.is_none() && asm.eq_ignore_ascii_case("UnityEngine") {
        found = vm
            .assemblies()
            .filter(|(_, a)| a.name.starts_with("UnityEngine.") && a.name.ends_with("Module"))
            .find_map(|(id, _)| vm.find_type(id, &full).ok());
    }
    if let Some(ty) = &found {
        super::lifecycle::register_script_order(engine, vm, ty, fields.int("m_ExecutionOrder").unwrap_or_default() as i32)?;
    } else if fields.string("m_AssemblyIdentifier").is_some() {
        return Err(host(format!("legacy MonoScript {assembly}!{full} has no loaded type")));
    } else {
        engine.warn(format!("MonoScript {assembly}!{full} has no loaded type"));
    }
    Ok(found)
}

/// Load (or return) the object a pointer in `file` designates.
pub(crate) fn load_pptr(engine: &Engine, vm: &mut Runtime, file: usize, p: PPtr) -> R<Value> {
    if p.is_null() {
        return Ok(Value::Null);
    }
    let target = engine.files()?.resolve(file, p.file_id).map_err(anyhow_err)?;
    let Some(target) = target else { return Ok(Value::Null) };
    let id = load(engine, vm, Source { file: target, path_id: p.path_id })?;
    Ok(engine.world()?.wrapper_opt(id))
}

/// Load an object and drain the queued script restores.
pub(crate) fn load(engine: &Engine, vm: &mut Runtime, src: Source) -> R<Option<i32>> {
    let id = load_one(engine, vm, src)?;
    drain(engine, vm)?;
    Ok(id)
}

pub(crate) fn drain(engine: &Engine, vm: &mut Runtime) -> R<()> {
    let _scope = engine.scope();
    {
        let mut s = engine.schedule()?;
        if s.pending.draining {
            return Ok(());
        }
        s.pending.draining = true;
    }
    let result = (|| -> R<()> {
        loop {
            let next = engine.schedule()?.pending.restores.pop();
            let Some((id, restore)) = next else { return Ok(()) };
            let (wrapper, ty) = {
                let w = engine.world()?;
                let Ok(o) = w.obj(id) else { continue };
                (o.wrapper.object(), o.ty.clone())
            };
            if let Some(ctor) = engine.message(vm, &ty, ".ctor")? {
                vm.invoke(ctor, &[Value::Object(wrapper)]).map_err(|err| match err {
                    crysirror_dotnet::clr::Error::TypeLoad(reason) =>
                        crysirror_dotnet::clr::Error::TypeLoad(format!("{}.ctor: {reason}", vm.type_name(&ty).unwrap_or_default())),
                    other => other,
                })?;
            }
            match restore {
                Restore::TypeTree { file, fields } => {
                    serial::restore(engine, vm, wrapper, &ty, &fields, Context::File(file), 0)
                        .map_err(|e| host(format!("{}: {e}", vm.type_name(&ty).unwrap_or_default())))?;
                }
                Restore::Historical(fields) => {
                    for (field, value) in fields {
                        let value = value.materialize(vm)?;
                        vm.write_byref(&ManagedByRef::Field { object: wrapper, field: field.into() }, value)?;
                    }
                }
            }
            serial::after_deserialize(engine, vm, wrapper, &ty)?;
            // ScriptableObject assets receive Awake/OnEnable when loaded.
            let is_asset = matches!(&engine.world()?.obj(id)?.kind, Kind::Script(s) if s.go.is_none());
            if is_asset {
                super::lifecycle::scriptable_loaded(engine, vm, id)?;
            }
        }
    })();
    engine.schedule()?.pending.draining = false;
    result
}

fn load_one(engine: &Engine, vm: &mut Runtime, src: Source) -> R<Option<i32>> {
    if let Some(&id) = engine.loaded.lock().map_err(|_| host("loaded lock"))?.get(&src)
        && engine.world()?.objects.contains_key(&id)
    {
        return Ok(Some(id));
    }
    let (info, mut fields, deferred_name, particle, script_payload) = {
        let mut files = engine.files()?;
        if files.unavailable_after_patch.contains(&src) {
            return Ok(None);
        }
        let info = files.info(src).map_err(anyhow_err)?;
        let deferred = if info.class_id == super::bind::mesh::CLASS_MESH && !super::assets::retain_serialized() {
            files.mesh_name(src, &info).map_err(anyhow_err)?
        } else {
            None
        };
        let (fields, particle, script_payload) = if deferred.is_some() {
            (Fields::default(), None, None)
        } else if let Some((header, source)) = files.particle_source(src, &info).map_err(anyhow_err)? {
            (header, Some(source), None)
        } else if let Some((header, payload)) = files.original_attached_script(src, &info).map_err(anyhow_err)? {
            (header, None, Some(payload))
        } else {
            (files.decode_live(src, &info).map_err(anyhow_err)?, None, None)
        };
        (info, fields, deferred, particle, script_payload)
    };
    let class = info.class_id;
    let deferred = deferred_name.is_some();
    let name = if let Some(name) = deferred_name {
        name
    } else if class == super::bind::material::CLASS_SHADER {
        super::bind::material::shader_field_name(&fields)
    } else {
        fields.string("m_Name").unwrap_or_default().to_owned()
    };
    if !super::assets::retain_serialized() {
        super::assets::release_decoded_payload(class, &mut fields);
    }
    // Wrapper type.
    let lod_filter = class == 33 && engine.unity_version.starts_with("1.")
        && fields.pptr("m_Mesh").is_none() && fields.pptr("m_LodMesh").is_some();
    let early = if lod_filter {
        for (key, _) in &mut fields.0 {
            if key == "m_LodMesh" { *key = "m_Mesh".into(); }
        }
        Some("UnityEngine.LodMeshFilter")
    } else {
        classes::early_component(&engine.unity_version, class)
    };
    let ty = if let Some(name) = early {
        engine.managed_type(vm, name)?
    } else if class == world::CLASS_MONO_BEHAVIOUR {
        match script_type(
            engine, vm, src.file, fields.pptr("m_Script").unwrap_or_default(), script_payload.is_some()
        )? {
            Some(t) => t,
            None if script_payload.is_some() => return Err(host("Unity legacy scalar script type unresolved")),
            None => return Ok(None),
        }
    } else if class == classes::RAY_TRACING_SHADER
        && let Some(t) = engine.managed_type_if_loaded(vm, "UnityEngine.Rendering.RayTracingShader")?
    {
        t
    } else {
        let Some(managed) = classes::managed(class) else {
            engine.warn(format!("Unity class {class} has no scripting type"));
            return Ok(None);
        };
        match engine.managed_type(vm, &managed) {
            Ok(t) => t,
            Err(_) => {
                engine.warn(format!("Unity class {managed} is not in the loaded assemblies"));
                return Ok(None);
            }
        }
    };
    let script_fields = script_payload
        .map(|bytes| legacy3_scalars::read(engine, vm, &ty, &bytes))
        .transpose()?;
    let wrapper = engine.new_wrapper(vm, &ty).map_err(|err| match err {
        crysirror_dotnet::clr::Error::TypeLoad(reason) =>
            crysirror_dotnet::clr::Error::TypeLoad(format!("wrapper {} ({}): {reason}", vm.type_name(&ty).unwrap_or_default(), src.path_id)),
        other => other,
    })?;
    let root = vm.root(wrapper)?;
    let kind = match class {
        world::CLASS_GAME_OBJECT => Kind::GameObject(GameObject {
            components: Vec::new(),
            layer: fields.int("m_Layer").unwrap_or(0) as i32,
            tag: tag_name(engine, fields.int("m_Tag").unwrap_or(0)),
            active_self: fields.bool("m_IsActive").unwrap_or(true),
            scene: ASSET_SCENE,
        }),
        world::CLASS_TRANSFORM | world::CLASS_RECT_TRANSFORM => Kind::Transform(Transform {
            go: 0,
            parent: None,
            children: Vec::new(),
            position: vec3(&fields, "m_LocalPosition", Vec3::ZERO),
            rotation: fields
                .components("m_LocalRotation")
                .filter(|q| q.len() >= 4)
                .map_or(Quat::IDENTITY, |q| world::unit_rotation(Quat::from_xyzw(q[0], q[1], q[2], q[3]))),
            scale: vec3(&fields, "m_LocalScale", Vec3::ONE),
            rect: (class == world::CLASS_RECT_TRANSFORM).then(|| RectData {
                anchor_min: vec2(&fields, "m_AnchorMin", Vec2::splat(0.5)),
                anchor_max: vec2(&fields, "m_AnchorMax", Vec2::splat(0.5)),
                anchored_position: vec2(&fields, "m_AnchoredPosition", Vec2::ZERO),
                size_delta: vec2(&fields, "m_SizeDelta", Vec2::splat(100.0)),
                pivot: vec2(&fields, "m_Pivot", Vec2::splat(0.5)),
            }),
            has_changed: true,
        }),
        world::CLASS_MONO_BEHAVIOUR => {
            let go = fields.pptr("m_GameObject").filter(|p| !p.is_null());
            Kind::Script(Script {
                go: go.map(|_| 0),
                enabled: fields.bool("m_Enabled").unwrap_or(true),
                ..Script::default()
            })
        }
        c if early.is_some() || classes::is_component(c) => Kind::Component(Component {
            go: 0,
            enabled: fields.bool("m_Enabled").unwrap_or(true),
            fields: Fields::default(),
            file: Some(src.file),
        }),
        _ => Kind::Asset(world::Asset { source: Some(src), fields: None }),
    };
    let id = {
        let mut w = engine.world()?;
        let id = w.allocate_id(true);
        w.insert(vm, id, wrapper, class, ty.clone(), name, kind)?;
        if class == super::bind::assets::resources_2017::TEXT_ASSET {
            w.publish_resource_instance_id(src, id);
        }
        id
    };
    engine.loaded.lock().map_err(|_| host("loaded lock"))?.insert(src, id);
    drop(root);
    // Links to other objects.
    let file = src.file;
    let link = |vm: &mut Runtime, p: Option<PPtr>| -> R<Option<i32>> {
        let Some(p) = p.filter(|p| !p.is_null()) else { return Ok(None) };
        let Some(target) = engine.files()?.resolve(file, p.file_id).map_err(anyhow_err)? else {
            return Ok(None);
        };
        load_one(engine, vm, Source { file: target, path_id: p.path_id })
    };
    match class {
        world::CLASS_GAME_OBJECT => {
            let mut components = Vec::new();
            for entry in fields.array("m_Component").unwrap_or(&[]) {
                let p = match entry {
                    crate::managed::Value::Struct(s) => {
                        s.pptr("component").or_else(|| s.pptr("second"))
                    }
                    crate::managed::Value::PPtr(p) => Some(*p),
                    _ => None,
                };
                if let Some(c) = link(vm, p)? {
                    components.push(c);
                }
            }
            let mut w = engine.world()?;
            for &c in &components {
                match &mut w.obj_mut(c)?.kind {
                    Kind::Transform(t) => t.go = id,
                    Kind::Component(k) => k.go = id,
                    Kind::Script(s) => s.go = Some(id),
                    _ => {}
                }
            }
            w.membership += 1;
            w.script_generation += 1;
            // The transform is always the first component.
            if let Some(pos) = components
                .iter()
                .position(|&c| matches!(w.objects.get(&c).map(|o| &o.kind), Some(Kind::Transform(_))))
            {
                let t = components.remove(pos);
                components.insert(0, t);
            }
            w.go_mut(id)?.components = components;
        }
        world::CLASS_TRANSFORM | world::CLASS_RECT_TRANSFORM => {
            let parent = link(vm, fields.pptr("m_Father"))?;
            let mut children = Vec::new();
            for c in fields.array("m_Children").unwrap_or(&[]) {
                if let crate::managed::Value::PPtr(p) = c
                    && let Some(c) = link(vm, Some(*p))?
                {
                    children.push(c);
                }
            }
            let go = link(vm, fields.pptr("m_GameObject"))?;
            let mut w = engine.world()?;
            let t = w.tr_mut(id)?;
            t.parent = parent;
            t.children = children;
            if let Some(go) = go {
                t.go = go;
            }
        }
        world::CLASS_MONO_BEHAVIOUR => {
            let go = link(vm, fields.pptr("m_GameObject"))?;
            {
                let mut w = engine.world()?;
                if let Kind::Script(s) = &mut w.obj_mut(id)?.kind {
                    s.go = go;
                }
                w.membership += 1;
                w.script_generation += 1;
            }
            let restore = match script_fields {
                Some(fields) => Restore::Historical(fields),
                None => Restore::TypeTree { file: src.file, fields },
            };
            engine.schedule()?.pending.restores.push((id, restore));
        }
        c if early.is_some() || classes::is_component(c) => {
            let go = link(vm, fields.pptr("m_GameObject"))?;
            let mut w = engine.world()?;
            if let Kind::Component(k) = &mut w.obj_mut(id)?.kind {
                if let Some(go) = go {
                    k.go = go;
                }
                k.fields = fields;
                w.obj_mut(id)?.particle_source = particle;
            }
        }
        _ => {
            if let Kind::Asset(a) = &mut engine.world()?.obj_mut(id)?.kind {
                a.fields = (!deferred).then_some(fields);
            }
        }
    }
    if class == 185 || class == 186 {
        super::bind::substance::loaded(engine, vm, id, class)?;
    }
    if class == super::bind::audio::CLASS_AUDIO_CLIP {
        super::bind::audio::loading::preload(engine, id)?;
    }
    Ok(Some(id))
}

/// Load every GameObject of a scene file into `scene`. Returns the roots in
/// file order and all GameObjects.
pub(crate) fn load_scene(
    engine: &Engine,
    vm: &mut Runtime,
    file: usize,
    scene: i32,
) -> R<Vec<i32>> {
    let objects: Vec<i64> = engine.files()?.files[file]
        .file
        .objects
        .iter()
        .filter(|o| o.class_id == world::CLASS_GAME_OBJECT)
        .map(|o| o.path_id)
        .collect();
    let mut gos = Vec::new();
    for path_id in objects {
        if let Some(id) = load_one(engine, vm, Source { file, path_id })? {
            gos.push(id);
        }
    }
    super::session::trace_phase(engine, vm, "scene_restore", |vm| drain(engine, vm))?;
    let mut w = engine.world()?;
    let mut roots = Vec::new();
    for &g in &gos {
        w.place_game_object(g, scene)?;
        let tr = w.transform_of(g)?;
        if w.tr(tr)?.parent.is_none() {
            roots.push(g);
        }
    }
    if let Some(r) = w.roots_mut(scene) {
        r.extend(roots.iter().copied());
    }
    for &root in &roots {
        w.refresh_legacy_view_hierarchy(root)?;
    }
    drop(w);
    super::bind::camera::sorting_2017::refresh_objects(engine, &gos)?;
    super::realtime_gi_2017::register(engine, file, scene)?;
    Ok(gos)
}

fn remap_skin_pointers(fields: &mut Fields, remap: impl Fn(PPtr) -> R<PPtr>) -> R<()> {
    for (name, field) in &mut fields.0 {
        match (name.as_str(), field) {
            ("m_Bones", managed::Value::Array(bones)) => {
                for bone in bones {
                    if let managed::Value::PPtr(p) = bone { *p = remap(*p)?; }
                }
            }
            ("m_RootBone", managed::Value::PPtr(p)) => *p = remap(*p)?,
            _ => {}
        }
    }
    Ok(())
}

/// Clone a GameObject hierarchy (`Object.Instantiate`). References inside
/// the hierarchy are remapped to the clones; others are kept.
pub(crate) fn instantiate(
    engine: &Engine,
    vm: &mut Runtime,
    root: i32,
    parent: Option<i32>,
    scene: i32,
) -> R<(i32, HashMap<i32, i32>)> {
    let _scope = engine.scope();
    let (gos, mut map) = {
        let w = engine.world()?;
        (w.hierarchy(root), HashMap::new())
    };
    // Phase 1: allocate wrappers and native copies.
    let mut members = Vec::new();
    for &g in &gos {
        let comps = engine.world()?.go(g)?.components.clone();
        members.push(g);
        members.extend(comps);
    }
    for &old in &members {
        let (ty, class, name) = {
            let w = engine.world()?;
            let o = w.obj(old)?;
            (o.ty.clone(), o.class, o.name.clone())
        };
        let wrapper = engine.new_wrapper(vm, &ty)?;
        let kind = {
            let w = engine.world()?;
            match &w.obj(old)?.kind {
                Kind::GameObject(g) => Kind::GameObject(GameObject {
                    components: Vec::new(),
                    layer: g.layer,
                    tag: g.tag.clone(),
                    active_self: g.active_self,
                    scene,
                }),
                Kind::Transform(t) => Kind::Transform(Transform {
                    go: 0,
                    parent: None,
                    children: Vec::new(),
                    position: t.position,
                    rotation: t.rotation,
                    scale: t.scale,
                    rect: t.rect.clone(),
                    has_changed: true,
                }),
                Kind::Component(c) => {
                    let mut fields = c.fields.clone();
                    if class == super::bind::camera::CLASS_CAMERA && super::bind::camera::sorting_2017::active(engine) {
                        // The original Camera clone copies serialized fields, not
                        // the current projection/view/aspect overrides.
                        super::bind::camera::sorting_2017::strip_clone_overrides(&mut fields);
                    }
                    Kind::Component(Component { go: 0, enabled: c.enabled, fields, file: c.file })
                },
                Kind::Script(s) => Kind::Script(Script { go: Some(0), enabled: s.enabled, ..Script::default() }),
                Kind::Asset(_) => return Err(host("cannot instantiate an asset inside a hierarchy")),
            }
        };
        let mut w = engine.world()?;
        let id = w.allocate_id(false);
        let display = if old == root { format!("{name}(Clone)") } else { name };
        w.insert(vm, id, wrapper, class, ty, display, kind)?;
        if class == crate::particles::PARTICLE_SYSTEM {
            let source = w.obj(old)?.particle_source.clone();
            w.obj_mut(id)?.particle_source = source;
        }
        drop(w);
        if class == super::bind::tilemap::CLASS_TILEMAP {
            engine.gfx()?.tilemaps.copy(old, id);
        }
        map.insert(old, id);
    }
    // Phase 2: links.
    {
        let mut w = engine.world()?;
        for &g in &gos {
            let comps: Vec<i32> = w.go(g)?.components.iter().map(|c| map[c]).collect();
            let ng = map[&g];
            for &c in &comps {
                match &mut w.obj_mut(c)?.kind {
                    Kind::Transform(t) => t.go = ng,
                    Kind::Component(k) => k.go = ng,
                    Kind::Script(s) => s.go = Some(ng),
                    _ => {}
                }
                w.membership += 1;
                w.script_generation += 1;
            }
            w.go_mut(ng)?.components = comps;
            let tr = w.transform_of(g)?;
            let children: Vec<i32> = w.tr(tr)?.children.iter().filter_map(|c| map.get(c).copied()).collect();
            let old_parent = w.tr(tr)?.parent;
            let ntr = map[&tr];
            let t = w.tr_mut(ntr)?;
            t.children = children;
            t.parent = if g == root { None } else { old_parent.and_then(|p| map.get(&p).copied()) };
        }
        let nroot = map[&root];
        if let Some(r) = w.roots_mut(scene) {
            r.push(nroot);
        }
        if let Some(p) = parent {
            let ntr = w.transform_of(nroot)?;
            w.set_parent(ntr, Some(p), false)?;
        }
    }
    // A cloned SkinnedMeshRenderer follows the cloned skeleton. Keep
    // external bones when only part of the hierarchy is instantiated.
    for &old in &members {
        let new = map[&old];
        let (is_skin, is_legacy_view) = {
            let world = engine.world()?;
            let class = world.obj(new)?.class;
            (
                class == super::bind::renderer::CLASS_SKINNED_MESH_RENDERER,
                class == world::legacy_views::CLASS && world.legacy_views.is_some(),
            )
        };
        if !is_skin && !is_legacy_view {
            continue;
        }
        let (mut fields, file) = super::bind::props::component_fields(engine, new)?;
        let remap = |p: PPtr| -> R<PPtr> {
            if p.is_null() { return Ok(p); }
            let source_id = if p.file_id == super::bind::props::INSTANCE_FILE {
                i32::try_from(p.path_id).ok()
            } else if let Some(file) = file {
                let target = engine.files()?.resolve(file, p.file_id).map_err(anyhow_err)?;
                match target {
                    Some(file) => engine.loaded.lock().map_err(|_| host("loaded objects lock"))?
                        .get(&Source { file, path_id: p.path_id }).copied(),
                    None => None,
                }
            } else {
                None
            };
            Ok(source_id.and_then(|id| map.get(&id)).map_or(p, |&id| PPtr {
                file_id: super::bind::props::INSTANCE_FILE,
                path_id: i64::from(id),
            }))
        };
        if is_legacy_view {
            // Retail clones retain the transferred b/c ID words and reset the
            // runtime prefix in a detached session; group is not transferred.
            let mut w = engine.world()?;
            let [_, id, kind] = w.legacy_view_id(old)?;
            w.set_legacy_view_id(new, [0, id, kind])?;
            drop(w);
            fields.0.retain(|(n, _)| n != world::legacy_views::GROUP);
            if let Some((_, managed::Value::PPtr(p))) =
                fields.0.iter_mut().find(|(n, _)| n == "m_Observed")
            {
                *p = remap(*p)?;
            }
        } else {
            remap_skin_pointers(&mut fields, remap)?;
        }
        super::bind::props::update_fields(engine, new, |f| *f = fields)?;
    }
    engine.world()?.refresh_legacy_view_hierarchy(map[&root])?;
    if super::bind::camera::sorting_2017::active(engine) {
        let gos = engine.world()?.hierarchy(map[&root]);
        super::bind::camera::sorting_2017::refresh_objects(engine, &gos)?;
    }
    // Phase 3: script fields (constructor, then a copy of serialized fields).
    for &old in &members {
        let new = map[&old];
        let is_script = matches!(engine.world()?.obj(old)?.kind, Kind::Script(_));
        if !is_script {
            continue;
        }
        let (src, dst, ty) = {
            let w = engine.world()?;
            (w.obj(old)?.wrapper.object(), w.obj(new)?.wrapper.object(), w.obj(old)?.ty.clone())
        };
        if let Some(ctor) = engine.message(vm, &ty, ".ctor")? {
            vm.invoke(ctor, &[Value::Object(dst)])?;
        }
        copy_fields(engine, vm, src, dst, &ty, &map, 0)?;
    }
    Ok((map[&root], map))
}

pub(crate) fn copy_fields(
    engine: &Engine,
    vm: &mut Runtime,
    src: crysirror_dotnet::clr::ObjectRef,
    dst: crysirror_dotnet::clr::ObjectRef,
    ty: &TypeHandle,
    map: &HashMap<i32, i32>,
    depth: usize,
) -> R<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    let name = vm.type_name(ty)?;
    if super::bind::values::copy_inline(engine, vm, src, dst, &name)? {
        return Ok(());
    }
    // Instantiate serializes the source and deserializes the copy.
    super::session::trace_phase(engine, vm, "before_serialize", |vm| serial::before_serialize(engine, vm, src, ty))?;
    #[cfg(feature = "il2cpp-guest")]
    let restored = crate::player_il2cpp::restored_fields(engine, src);
    #[cfg(not(feature = "il2cpp-guest"))]
    let restored = None;
    #[cfg(feature = "il2cpp-guest")]
    let mut copied = restored.as_ref().map(|_| Vec::new());
    let fields = match restored {
        Some(fields) => fields,
        None => crysirror_dotnet::clr::unity::serialized_field_handles(vm, ty)?,
    };
    for f in fields {
        #[cfg(feature = "il2cpp-guest")]
        if let Some(handles) = &mut copied { handles.push(f.clone()); }
        let v = vm.read_byref(&ManagedByRef::Field { object: src, field: f.clone().into() })?;
        if let Value::Object(source) = &v
            && let ObjectData::Instance { ty: actual, .. } = vm.heap.get(*source)?
            && !actual.is_builtin()
        {
            let target = vm.field_type(&f)?;
            // SerializeField does not make an interface a by-value field.
            // In particular, cloning it would overwrite the new owner's
            // backlink with the source, or recurse back into the component.
            if !target.is_builtin() && target.token >> 24 == 2
                && vm.assembly(target.assembly)?.type_def(target.token)?.flags & 0x20 != 0
                && !vm.assembly(f.assembly)?.has_custom_attribute(f.token, "UnityEngine.SerializeReference")?
            {
                #[cfg(feature = "il2cpp-guest")]
                if let Some(handles) = &mut copied { handles.pop(); }
                continue;
            }
            if depth < 12 && *source != src
                && let Some(child) = serial::owned_inline(engine, vm, dst, &f, &target)?
                && child != *source && matches!(vm.heap.get(*source)?, ObjectData::Instance { ty, .. } if ty == &target)
            {
                copy_fields(engine, vm, *source, child, &target, map, depth + 1)?;
                continue;
            }
        }
        let v = copy_value(engine, vm, v, map, depth + 1)?;
        vm.write_byref(&ManagedByRef::Field { object: dst, field: f.into() }, v)?;
    }
    #[cfg(feature = "il2cpp-guest")]
    if let Some(fields) = copied {
        crate::player_il2cpp::publish_restore(engine, vm, dst, &fields)?;
    }
    super::session::trace_phase(engine, vm, "after_deserialize", |vm| serial::after_deserialize(engine, vm, dst, ty))
}

fn copy_value(
    engine: &Engine,
    vm: &mut Runtime,
    v: Value,
    map: &HashMap<i32, i32>,
    depth: usize,
) -> R<Value> {
    if depth > 12 {
        return Ok(v);
    }
    match v {
        Value::Object(o) => {
            let known = engine.world()?.by_wrapper.get(&o).copied();
            if let Some(id) = known {
                let w = engine.world()?;
                return Ok(match map.get(&id) {
                    Some(n) => w.wrapper(*n)?,
                    None => Value::Object(o),
                });
            }
            match vm.heap.get(o)? {
                // Packed elements contain no managed references to remap.
                // Preserve shape and independent storage without unpacking.
                data @ ObjectData::Array { elements, .. } if elements.packed().is_some() => {
                    let copy = data.clone();
                    Ok(Value::Object(vm.heap.allocate(copy)?))
                }
                ObjectData::Array { element_type, elements, .. } => {
                    let element_type = element_type.clone();
                    let mut out: Vec<_> = elements.iter().collect();
                    for e in &mut out {
                        *e = copy_value(engine, vm, std::mem::replace(e, Value::Null), map, depth + 1)?;
                        engine.keep(vm, e)?;
                    }
                    Ok(Value::Object(vm.new_array(element_type, out)?))
                }
                ObjectData::Instance { ty, .. } => {
                    let ty = ty.clone();
                    let name = vm.type_name(&ty)?;
                    if ty.is_builtin() && name.starts_with("System.Collections.Generic.List") {
                        let items = vm.list_values(o)?;
                        let mut out = Vec::with_capacity(items.len());
                        for e in items {
                            let c = copy_value(engine, vm, e, map, depth + 1)?;
                            engine.keep(vm, &c)?;
                            out.push(c);
                        }
                        return Ok(Value::Object(vm.new_list(&ty, out)?));
                    }
                    if ty.is_builtin() {
                        return Ok(Value::Object(o));
                    }
                    let copy = serial::construct(engine, vm, &ty)?;
                    copy_fields(engine, vm, o, copy, &ty, map, depth + 1)?;
                    Ok(Value::Object(copy))
                }
                _ => Ok(Value::Object(o)),
            }
        }
        Value::Struct(mut s) => {
            let keys: Vec<_> = s.fields.keys().cloned().collect();
            for k in keys {
                if let Some(inner) = s.fields.get(&k).cloned() {
                    let c = copy_value(engine, vm, inner, map, depth + 1)?;
                    s.fields.insert(k, c);
                }
            }
            Ok(Value::Struct(s))
        }
        other => Ok(other),
    }
}

#[cfg(test)]
mod skin_clone_tests {
    use super::*;
    #[test]
    fn prefab_restores_and_clones_packed_arrays_without_aliasing() -> R<()> {
        let engine = super::super::session::empty_engine("2018.2.21f1", [640, 480]);
        let _scope = engine.scope();
        let mut vm = Runtime::new();
        let byte = vm.builtin("System.Byte");
        let ty = vm.sz_array_type(&byte)?;
        let bytes: Vec<_> = (0..=255u8).cycle().take(1 << 20).collect();
        let source = managed::Value::Struct(Fields(vec![("Array".into(), managed::Value::Bytes(bytes))]));
        let v = serial::convert(&engine, &mut vm, &ty, &source, Context::Instances, 0)?.unwrap();
        let copy = copy_value(&engine, &mut vm, v.clone(), &HashMap::new(), 0)?.as_object()?;
        let original = v.as_object()?;
        assert_ne!(original, copy);
        let ObjectData::Array { elements, .. } = vm.heap.get_mut(copy)? else { panic!() };
        assert_eq!(elements.packed().unwrap().bytes().len(), 1 << 20);
        elements.set(1, Value::I32(255))?;
        assert_eq!(vm.byte_array(original)?[1], 1);
        assert_eq!(vm.byte_array(copy)?[1], 255);
        let i32_ty = vm.builtin("System.Int32");
        let array = vm.sz_array_type(&i32_ty)?;
        let numbers = managed::Value::Array(vec![managed::Value::Int(-1), managed::Value::Int(257)]);
        let v = serial::convert(&engine, &mut vm, &array, &numbers, Context::Instances, 0)?.unwrap();
        assert_eq!(vm.array_values(&v)?, [Value::I32(-1), Value::I32(257)]);
        eprintln!("serialized={} CLR={} bytes per expanded element",
            std::mem::size_of::<managed::Value>(), std::mem::size_of::<Value>());
        Ok(())
    }

    #[test]
    fn skinned_prefab_clones_its_bones_preserving_external_and_asset_references() {
        use managed::Value::{Array, PPtr as Ref};
        let inside = PPtr {file_id: 0, path_id: 4};
        let outside = PPtr {file_id: 1, path_id: 4};
        let instance = PPtr {file_id: super::super::bind::props::INSTANCE_FILE, path_id: 20};
        let mut f = Fields(vec![
            ("m_RootBone".into(), Ref(inside)),
            ("m_Bones".into(), Array(vec![Ref(inside), Ref(outside), Ref(PPtr::default())])),
            ("m_Mesh".into(), Ref(inside)),
        ]);
        remap_skin_pointers(&mut f, |p| Ok(if p == inside { instance } else { p })).unwrap();
        assert_eq!(f.pptr("m_RootBone"), Some(instance));
        assert_eq!(f.array("m_Bones").unwrap(), [Ref(instance), Ref(outside), Ref(PPtr::default())]);
        assert_eq!(f.pptr("m_Mesh"), Some(inside));
    }
}

#[test]
#[ignore = "requires UNITY_MODULES_2018 and UNITY_ODIN_HARNESS"]
fn odin_instantiates_serialized_component_through_unity() -> anyhow::Result<()> {
    use anyhow::Context as _;
    use crate::native::{bind, session, CORLIB_IL_TYPES};
    let modules = std::path::PathBuf::from(
        std::env::var_os("UNITY_MODULES_2018").context("UNITY_MODULES_2018")?,
    );
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_file(modules.join("mscorlib.dll"))?;
    vm.select_core_library_types(core, CORLIB_IL_TYPES)?;
    for name in ["System", "System.Xml"] {
        let id = vm.load_file(modules.join(format!("{name}.dll")))?;
        vm.select_managed_framework_assembly(id)?;
    }
    for name in [
        "System.Core", "System.Configuration", "UnityEngine",
        "UnityEngine.CoreModule", "UnityEngine.SharedInternalsModule",
        "UnityEngine.UIModule", "UnityEngine.IMGUIModule", "UnityEngine.TextRenderingModule",
        "UnityEngine.AnimationModule", "UnityEngine.PhysicsModule", "UnityEngine.AudioModule",
        "UnityEngine.JSONSerializeModule", "Sirenix.Utilities", "Sirenix.Serialization.Config",
        "Sirenix.OdinInspector.Attributes", "Sirenix.Serialization",
    ] {
        vm.load_file(modules.join(format!("{name}.dll")))?;
    }
    let probe = vm.load_file(std::path::PathBuf::from(
        std::env::var_os("UNITY_ODIN_HARNESS").context("UNITY_ODIN_HARNESS")?,
    ))?;
    let engine = session::empty_engine("2018.2.21f1", [640, 480]);
    bind::install(&mut vm, &engine);
    let scene = engine.world()?.new_scene("UI", "UI.unity", 0);
    engine.world()?.active_scene = scene;
    // The script checks data on the clone, plus one callback per side.
    let result = vm.invoke_static(probe, "OdinClone", "Check", &[]);
    let messages = engine.log.lock().unwrap();
    for message in messages.iter() {
        eprintln!("{message}");
    }
    assert_eq!(result?, Some(Value::I32(11)));
    assert!(!messages.iter().any(|m| m.contains("Exception")));
    Ok(())
}

#[test]
#[ignore = "requires UNITY_MODULES_2018 and UNITY_BLIT_HARNESS"]
fn installed_blit_and_mips() -> anyhow::Result<()> {
    use anyhow::Context as _;
    use crate::native::{bind, session};
    let modules = std::path::PathBuf::from(
        std::env::var_os("UNITY_MODULES_2018").context("UNITY_MODULES_2018")?,
    );
    let mut vm = Runtime::with_game_config(Default::default());
    for name in ["mscorlib", "System", "System.Core", "UnityEngine",
        "UnityEngine.CoreModule", "UnityEngine.SharedInternalsModule"] {
        vm.load_file(modules.join(format!("{name}.dll")))?;
    }
    let probe = vm.load_file(std::path::PathBuf::from(
        std::env::var_os("UNITY_BLIT_HARNESS").context("UNITY_BLIT_HARNESS")?,
    ))?;
    let engine = session::empty_engine("2018.2.21f1", [640, 480]);
    bind::install(&mut vm, &engine);
    // The original render-target harness is independent of a game session.
    let readback = vm.load_assembly(include_bytes!("../../tests/fixtures/RenderTargetBinding.dll.bytes"))?;
    assert_eq!(vm.invoke_static(readback, "RenderTargetBinding", "Run", &[])?, Some(Value::I32(0)));
    for test in 0..16 {
        engine.settings()?.quality.color_space = i32::from((10..=12).contains(&test));
        let result = vm.invoke_static(probe, "BlitProbe", "Run", &[Value::I32(test)])?.unwrap();
        let id = engine.world()?.id(&result)?;
        let pixels = |m| bind::material::mips::published(&engine, id, m);
        let base = pixels(0)?;
        if test >= 10 {
            let color = match test {
                10 => [55,55,55,128], 11 => [128;4], 12 => [188,188,188,128],
                13 => [0,0,255,255], 14 => [0,128,128,255], _ => [0,255,0,255],
            };
            assert_eq!(base.width, if test == 13 || test == 14 { 2 } else { 1 });
            for pixel in base.rgba.chunks_exact(4) {
                assert_eq!(pixel, color, "case {test}");
            }
            continue;
        }
        let expected: &[u8] = match test {
            0 => &[255,255,0,0],
            1 => &[255,191,64,0],
            2 => &[0,64,191,255],
            _ => &[0; 4],
        };
        let check = |p: &crate::native::gfx::Pixels, values: &[u8]| {
            assert_eq!(p.rgba.len(), values.len()*4);
            for (px, r) in p.rgba.chunks_exact(4).zip(values) {
                assert_eq!(px, [*r,0,255-r,255], "case {test}, {:?}", p.rgba);
            }
        };
        check(&base, expected);
        if test >= 3 {
            assert_eq!(bind::material::mips::count(&engine,id)?, 3);
            check(&pixels(1)?, match test {
                4 | 5 => &[0, 0],
                6 => &[255, 0],
                7 => &[223, 255],
                _ => &[223, 32],
            });
        }
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_MODULES_2018 and UNITY_OWNED_BEHAVIOR_HARNESS point to local managed assemblies"]
fn installed_inline_behavior_keeps_its_constructor_owner_across_restore_and_clone() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::{ObjectRef, value::ManagedByRef};
    fn read(vm: &mut Runtime, obj: ObjectRef, name: &str) -> R<ObjectRef> {
        let ObjectData::Instance { ty, .. } = vm.heap.get(obj)? else { panic!() };
        let ty = ty.clone();
        let field = serial::field_map(vm, &ty)?[name].clone();
        vm.read_byref(&ManagedByRef::Field { object: obj, field: field.into() })?.as_object()
    }
    let modules = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2018")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in ["mscorlib", "System", "System.Core", "UnityEngine", "UnityEngine.CoreModule",
        "UnityEngine.SharedInternalsModule", "UnityEngine.PhysicsModule", "UnityEngine.AnimationModule",
        "UnityEngine.IMGUIModule", "BehaviorDesigner.Runtime"] {
        vm.load_file(modules.join(format!("{name}.dll")))?;
    }
    let probe = vm.load_file(std::env::var("UNITY_OWNED_BEHAVIOR_HARNESS")?)?;
    let engine = session::empty_engine("2018.2.21f1", [640, 480]);
    bind::install(&mut vm, &engine);
    let _scope = engine.scope();
    let ty = vm.find_type(probe, "OwnedBehavior")?;
    let src = serial::construct(&engine, &mut vm, &ty)?;
    let dst = serial::construct(&engine, &mut vm, &ty)?;
    let before = read(&mut vm, src, "mBehaviorSource")?;
    let other = read(&mut vm, dst, "mBehaviorSource")?;
    assert_ne!(before, other);
    assert_eq!(read(&mut vm, before, "mOwner")?, src);
    let data = Fields(vec![("behaviorName".into(), managed::Value::String("Start".into()))]);
    let fields = Fields(vec![("mBehaviorSource".into(), managed::Value::Struct(data))]);
    serial::restore(&engine, &mut vm, src, &ty, &fields, Context::File(0), 0)?;
    assert_eq!(read(&mut vm, src, "mBehaviorSource")?, before);
    copy_fields(&engine, &mut vm, src, dst, &ty, &HashMap::new(), 0)?;
    assert_eq!(read(&mut vm, dst, "mBehaviorSource")?, other);
    for (child, parent) in [(before, src), (other, dst)] {
        assert_eq!(read(&mut vm, child, "mOwner")?, parent);
        let name = read(&mut vm, child, "behaviorName")?;
        assert_eq!(vm.string_value(&Value::Object(name))?, "Start".encode_utf16().collect::<Vec<_>>());
    }
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires UNITY_MODULES_2018"]
fn installed_prefab_curve_and_gradient_clone_own_their_keys() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use bind::values::{Curve, GradientData, Key, NativeValue};
    let modules = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2018")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in ["mscorlib", "System", "System.Core", "UnityEngine", "UnityEngine.CoreModule",
        "UnityEngine.SharedInternalsModule", "UnityEngine.AnimationModule"] {
        vm.load_file(modules.join(format!("{name}.dll")))?;
    }
    let engine = session::empty_engine("2018.2.21f1", [640, 480]);
    bind::install(&mut vm, &engine);
    let pointer = |vm: &mut Runtime, object: &Value| -> R<_> {
        vm.get_field(object.as_object()?, "m_Ptr")?.as_native_int()
    };
    for (name, payload) in [
        ("UnityEngine.AnimationCurve", NativeValue::Curve(Curve {
            keys: vec![Key { time: 0., value: 1.75, ..Default::default() }],
            ..Default::default()
        })),
        ("UnityEngine.Gradient", NativeValue::Gradient(GradientData {
            colors: vec![([0.25, 0.5, 0.75], 0.), ([1.; 3], 1.)],
            ..Default::default()
        })),
    ] {
        let ty = engine.managed_type(&vm, name)?;
        let original = Value::Object(serial::construct(&engine, &mut vm, &ty)?);
        let src = pointer(&mut vm, &original)?;
        engine.native_set(src, payload)?;
        let clone = copy_value(&engine, &mut vm, original, &HashMap::new(), 0)?;
        let dst = pointer(&mut vm, &clone)?;
        assert_ne!(src, dst);
        engine.native_drop(src);
        match engine.native_get(dst)? {
            NativeValue::Curve(c) => assert_eq!(c.evaluate(0.5), 1.75),
            NativeValue::Gradient(g) => assert_eq!(g.evaluate(0.), [0.25, 0.5, 0.75, 1.]),
            _ => anyhow::bail!("unexpected cloned value"),
        }
    }
    Ok(())
}
