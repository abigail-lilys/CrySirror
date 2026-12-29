// SPDX-License-Identifier: MPL-2.0
//! Material, Shader, Texture, Texture2D, Sprite (and `Sprites.DataUtility`),
//! ImageConversion and the presentation-only Graphics/RenderTexture calls.
pub(crate) mod volume;
mod introspection;
mod modern_material;
pub(super) use modern_material::{install_stack_query, tracking::install as install_tracking};
pub(crate) use modern_material::tracking::{Changes, GlobalChanges};
mod legacy_scalar55;
mod legacy_material_lists55;
mod legacy_texture_uv55;
mod legacy_texture55;
mod legacy_globals55;
mod legacy_global_texture55;
pub(crate) use introspection::{render_pipeline_tag, tag_id};
pub(crate) use introspection::{info as shader_info, render_type_tag, shader_tag};
mod empty_texture;
mod sprite_create;
mod sprite_data;
mod sprite_shapes;
pub(crate) use sprite_shapes::physics_paths;
mod pixel_data;
pub(super) use pixel_data::sample_image;
pub(super) mod float_plane;
pub(crate) mod pages;
pub(crate) mod mips;
pub(crate) mod textures;
pub(crate) use volume::array_bytes;
use super::{on, props::{self, P, table}};
use crate::managed::{self, Fields};
use crate::native::{
    Engine, R, Shared, anyhow_err,
    gfx::{MaterialData, Pixels, TexEnv},
    host, loader,
    math::{bool_arg, boolean, f32_arg},
    text,
    world::{self, Kind},
};
use crysirror_dotnet::clr::{Runtime, Value, value::ObjectData};
use glam::{Vec2, Vec4};

// Unity retains the tail of a fixed-size array when a shorter update arrives.
pub(super) fn fix_array_length(values: &mut Vec<f32>, old: &[f32]) {
    if !old.is_empty() {
        values.truncate(old.len());
        values.extend_from_slice(&old[values.len()..]);
    }
}

#[test]
fn property_arrays_keep_tail_and_clamp_after_first_assignment() {
    let mut a = vec![4.];
    fix_array_length(&mut a, &[1., 2., 3.]);
    assert_eq!(a, [4., 2., 3.]);
    fix_array_length(&mut a, &[1.]);
    assert_eq!(a, [4.]);
}

pub(super) fn color_element(element: i32) -> R<()> {
    match element {
        0 | 3 => Ok(()),
        _ => Err(host(format!(
            "unsupported RenderTexture subelement {element} for sampler"
        ))),
    }
}

pub(crate) const CLASS_MATERIAL: i32 = 21;
pub(crate) const CLASS_TEXTURE_2D: i32 = 28;
pub(crate) const CLASS_SHADER: i32 = 48;
pub(crate) const CLASS_SPRITE: i32 = 213;

pub(crate) fn asset_fields(e: &Engine, id: i32) -> R<(Fields, Option<usize>)> {
    let w = e.world()?;
    match &w.obj(id)?.kind {
        Kind::Asset(a) => Ok((a.fields.clone().unwrap_or_default(), a.source.map(|s| s.file))),
        _ => Err(host("not an asset")),
    }
}

/// Named extra textures of a sprite (normal and mask maps), 2019.3 on.
pub(super) fn secondary(e: &Engine, vm: &mut Runtime, sprite: i32) -> R<Vec<(String, Value)>> {
    let (rows, file) = props::with_fields(e, sprite, |f, file| {
        (props::field(f, "m_RD.secondaryTextures").cloned(), file)
    })?;
    let Some(managed::Value::Array(rows)) = rows else { return Ok(Vec::new()) };
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let managed::Value::Struct(row) = row else { continue };
        let texture = props::resolve_pointer(e, vm, file, row.pptr("texture"))?;
        out.push((row.string("name").unwrap_or_default().to_owned(), texture));
    }
    Ok(out)
}

fn secondary_textures(vm: &mut Runtime, e: &Shared) {
    const SPRITE: &str = "UnityEngine.Sprite";
    on(vm, e, SPRITE, &["GetSecondaryTextureCount"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(secondary(e, vm, id)?.len() as i32)))
    });
    on(vm, e, SPRITE, &["GetSecondaryTexture"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let index = usize::try_from(a[1].as_i32()?).unwrap_or(usize::MAX);
        Ok(Some(secondary(e, vm, id)?.into_iter().nth(index).map_or(Value::Null, |(_, t)| t)))
    });
    on(vm, e, SPRITE, &["GetSecondaryTextures"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let rows = secondary(e, vm, id)?;
        let mut out = Vec::with_capacity(rows.len());
        for (name, texture) in rows {
            let name = e.string(vm, &name)?.unwrap_or(Value::Null);
            out.push(super::text::make_struct(e, vm, "UnityEngine.SecondarySpriteTexture", &[("name", name), ("texture", texture)])?);
        }
        super::extras::fill_array(vm, &a[1], out).map(|n| Some(Value::I32(n)))
    });
}

/// Bytes of a texture's raw data, all levels.
pub(super) fn raw_size(e: &Engine, id: i32) -> R<usize> {
    Ok(textures::raw_data(e, id)?.len())
}

pub(crate) fn new_asset(e: &Engine, vm: &mut Runtime, wrapper: crysirror_dotnet::clr::ObjectRef, class: i32, name: &str, fields: Fields) -> R<i32> {
    if let Some(id) = e.world()?.try_id(&Value::Object(wrapper)) {
        return Ok(id);
    }
    let ty = vm.runtime_type(&Value::Object(wrapper))?;
    let mut w = e.world()?;
    let id = w.allocate_id(false);
    w.insert(vm, id, wrapper, class, ty, name.to_owned(), Kind::Asset(world::Asset { source: None, fields: Some(fields) }))?;
    Ok(id)
}

/// Material state, initialized from the serialized material on first use.
pub(crate) fn material(e: &Engine, vm: &mut Runtime, id: i32) -> R<std::sync::Arc<MaterialData>> {
    if let Some(m) = e.gfx()?.materials.get(&id) {
        return Ok(m.clone());
    }
    let (fields, file) = asset_fields(e, id)?;
    let mut refs = Vec::new();
    let mut probe = |p: crate::PPtr| {
        refs.push(p);
        Some(refs.len() as i32 - 1)
    };
    let mut m = crate::native::gfx::material_from_fields(&fields, &mut probe);
    // Resolve the collected pointers to instance ids.
    let mut ids = Vec::new();
    for p in refs {
        let v = match file {
            Some(f) => loader::load_pptr(e, vm, f, p)?,
            None => Value::Null,
        };
        ids.push(e.world()?.try_id(&v));
    }
    m.shader = m.shader.and_then(|i| ids.get(i as usize).copied().flatten());
    for t in m.textures.values_mut() {
        t.texture = t.texture.and_then(|i| ids.get(i as usize).copied().flatten());
    }
    let m = std::sync::Arc::new(m);
    e.gfx()?.materials.insert(id, m.clone());
    Ok(m)
}

/// Default values and property existence come from the assigned shader.
/// Every property the material stores or its shader declares, and the
/// `_ST` vectors of its textures.
pub(super) fn property_names(e: &Engine, material: &MaterialData) -> R<Vec<String>> {
    let mut out: Vec<String> = material.floats.keys().chain(material.integers.keys()).chain(material.colors.keys()).cloned().collect();
    out.extend(material.textures.keys().map(|t| format!("{t}_ST")));
    if let Some(shader) = material.shader {
        out.extend(introspection::info(e, shader)?.properties.iter().map(|p| p.name.clone()));
    }
    Ok(out)
}

pub(super) fn declared_property(e: &Engine, material: &MaterialData, name: &str) -> R<Option<(i64, [f32; 4])>> {
    let Some(shader) = material.shader else { return Ok(None) };
    let info = introspection::info(e, shader)?;
    Ok(info.properties.iter().find(|p| p.name == name).map(|p| (p.ty, p.default)))
}

pub(crate) fn update_material(e: &Engine, vm: &mut Runtime, id: i32, f: impl FnOnce(&mut MaterialData)) -> R<()> {
    let mut m = material(e, vm, id)?;
    f(std::sync::Arc::make_mut(&mut m));
    let mut gfx = e.gfx()?;
    let gfx = &mut *gfx;
    if let Some(changes) = gfx.material_changes.get_mut(&id).filter(|c| c.enabled) {
        if let Some(previous) = gfx.materials.get(&id) {
            changes.record_keywords(&previous.keywords, &m.keywords);
        }
    }
    gfx.materials.insert(id, m);
    Ok(())
}

pub(crate) fn shader_name(e: &Engine, id: i32) -> R<String> {
    Ok(e.world()?.obj(id)?.name.clone())
}

/// `Shader.Find`: loaded shaders, the build's ScriptMapper, then built-ins.
pub(crate) fn find_shader(e: &Engine, vm: &mut Runtime, name: &str) -> R<Option<i32>> {
    let found = e.world()?.named_shader(name);
    if found.is_some() {
        return Ok(found);
    }
    let registered = e.files()?.registered_shader(name).map_err(anyhow_err)?;
    if let Some((file, p)) = registered {
        // Some 2017 players index built-in shaders against the default
        // resource file even when the object is in unity_builtin_extra.
        // Only recover a missing built-in by class and exact shader name.
        let target = e.files()?.resolve(file, p.file_id).map_err(anyhow_err)?;
        let missing_builtin = if let Some(index) = target {
            let files = e.files()?;
            let entry = &files.files[index];
            entry.name == "library/unity default resources" && entry.file.object(p.path_id).is_none()
        } else {
            false
        };
        if !missing_builtin {
            let value = loader::load_pptr(e, vm, file, p)?;
            return Ok(e.world()?.try_id(&value));
        }
    }
    for file in ["resources/unity_builtin_extra", "library/unity default resources", "globalgamemanagers.assets"] {
        let Ok(index) = e.files()?.player_file(file) else { continue };
        let shader = e.files()?.fallback_shader(index, name);
        if let Some(path_id) = shader {
            let v = loader::load_pptr(e, vm, index, crate::PPtr { file_id: 0, path_id })?;
            return Ok(e.world()?.try_id(&v));
        }
    }
    // The panel renderer implements the UI Toolkit shaders itself and only
    // needs the objects its materials name.
    let sub_shaders = Vec::new();
    #[cfg(test)]
    let sub_shaders = if name.starts_with("Probe/") { vec![crate::shader::SubShader::blank(48)] } else { sub_shaders };
    if !sub_shaders.is_empty() || name.starts_with("Hidden/Internal-UIR") || name.starts_with("Hidden/UIE-") || name.starts_with("Hidden/Internal-UIE") {
        let ty = e.managed_type(vm, "UnityEngine.Shader")?;
        let shader = vm.new_object(&ty)?;
        let _root = vm.root(shader)?;
        let id = new_asset(e, vm, shader, CLASS_SHADER, name, Fields::default())?;
        let info = crate::shader::ShaderInfo {
            name: name.to_owned(),
            fallback: String::new(),
            sub_shaders,
            texture_defaults: Default::default(),
            properties: Vec::new(),
            dependencies: Vec::new(),
            keywords: Vec::new(),
        };
        e.gfx()?.parsed_shaders.insert(id, info.into());
        return Ok(Some(id));
    }
    Ok(None)
}

pub(crate) fn shader_field_name(f: &Fields) -> String {
    f.fields("m_ParsedForm")
        .and_then(|p| p.string("m_Name"))
        .or_else(|| f.string("m_Format8ShaderName"))
        .or_else(|| f.string("m_Name"))
        .unwrap_or("")
        .to_owned()
}

/// The stored bytes of a readable texture, bottom row first.
pub(super) fn raw_texels(e: &Engine, id: i32) -> R<Vec<u8>> {
    textures::raw_data(e, id)
}

/// Pixels of a texture (decoding serialized data once).
pub(crate) fn pixels(e: &Engine, id: i32) -> R<Option<Pixels>> {
    let id = pages::resolve(e,id)?;
    if let Some(p) = e.gfx()?.textures.get(&id) {
        return Ok(Some(p.clone()));
    }
    if let Some(p) = pages::sparse(e,id,0)? { return Ok(Some(p)); }
    let Some(mut p) = serialized_pixels(e, id, 0)? else { return Ok(None) };
    let mut g = e.gfx()?;
    p.revision = g.revision();
    g.share_image(&mut p);
    g.textures.insert(id, p.clone());
    Ok(Some(p))
}

/// A model conversion owns its staging pixels. Runtime textures (including
/// guest writes) still use the same authoritative storage as other readers.
pub(crate) fn model_pixels(e: &Engine, id: i32) -> R<Option<Pixels>> {
    let id = pages::resolve(e,id)?;
    if let Some(p) = e.gfx()?.textures.get(&id) {
        return Ok(Some(p.clone()));
    }
    if let Some(p) = pages::sparse(e,id,0)? { return Ok(Some(p)); }
    serialized_pixels(e, id, 0)
}

/// Supply untouched GPU blocks for an explicit profile, keeping the normal
/// pixel route for mutable/non-BC textures. Full size retains every authored
/// mip and accounts for the existing default path's RGBA staging budget.
pub(crate) fn authored_program_bc(e: &Engine, id: i32, budget: u64, started: bool, full_size: bool)
    -> R<Option<(u64, Option<Vec<u8>>)>> {
    use crysirror_scene::program::{BcFormat, encode_bc_texture, encode_full_bc_texture};
    if e.unity_version.starts_with("1.") && props::get_num(e, id, "m_Frame", 0.)? != 0. { return Ok(None); }
    if e.gfx()?.textures.contains_key(&id) || pages::resolve(e, id)? != id {
        return Ok(None);
    }
    if full_size && e.gfx()?.pages.is_sparse(id) {
        return Ok(None);
    }
    let (width, height, format, levels, file, charge) = {
        let world = e.world()?;
        let obj = world.obj(id)?;
        let Kind::Asset(asset) = &obj.kind else { return Ok(None); };
        if obj.class != CLASS_TEXTURE_2D || full_size && asset.source.is_none() { return Ok(None); }
        let Some(fields) = &asset.fields else { return Ok(None); };
        let format = match fields.int("m_TextureFormat") {
            Some(10) => BcFormat::Bc1,
            Some(12) => BcFormat::Bc3,
            Some(25) => BcFormat::Bc7,
            _ => return Ok(None),
        };
        let (Some(w), Some(h)) = (fields.int("m_Width").and_then(|n| u32::try_from(n).ok()),
                                 fields.int("m_Height").and_then(|n| u32::try_from(n).ok())) else { return Ok(None); };
        if w.min(h) < 4 || w.max(h) > 8192 || !w.is_power_of_two() || !h.is_power_of_two()
            || crate::unity6::mip_count(fields) != i64::from(w.max(h).ilog2() + 1) {
            return Ok(None);
        }
        let base = if full_size { 0 } else { w.max(h).ilog2().saturating_sub(10) };
        let count = w.max(h).ilog2() + 1;
        let size: u64 = (base..count).map(|i| format.level_bytes((w >> i).max(1), (h >> i).max(1)) as u64).sum();
        // A skinny texture may reach a sub-block edge before the cap.
        if (w >> base).min(h >> base) < 4 { return Ok(None); }
        let charge = if full_size { u64::from(w) * u64::from(h) * 4 } else { size };
        if started && charge > budget { return Ok(Some((charge, None))); }
        let Ok(levels) = (base..count).map(|i| crate::unity6::TextureLevel::select(fields, i)).collect::<anyhow::Result<Vec<_>>>() else { return Ok(None); };
        (w >> base, h >> base, format, levels, asset.source.map(|src| src.file), charge)
    };
    let files = e.files()?;
    let Ok(levels) = levels.into_iter().map(|mip| mip.bytes(&|path| texture_stream(&files, file, path))).collect::<anyhow::Result<Vec<_>>>() else { return Ok(None); };
    let encode = if full_size { encode_full_bc_texture } else { encode_bc_texture };
    Ok(encode(width, height, format, levels).ok().map(|data| (charge, Some(data))))
}

/// An immutable serialized BC base level can use the existing RGBA renderer
/// exactly once. Never substitute it for a live, aliased, or sparse texture.
pub(crate) fn compact_program_bc_base(e: &Engine, id: i32) -> R<Option<(u64, Vec<u8>)>> {
    use crysirror_scene::program::{BcFormat, encode_bc_rgba_texture};
    {
        let g = e.gfx()?;
        if g.textures.contains_key(&id) || g.pages.resolve(id) != id || g.pages.is_sparse(id) {
            return Ok(None);
        }
    }
    if e.unity_version.starts_with("1.") && props::get_num(e, id, "m_Frame", 0.)? != 0. { return Ok(None); }
    let (format, level, file) = {
        let world = e.world()?;
        let obj = world.obj(id)?;
        if obj.class != CLASS_TEXTURE_2D { return Ok(None); }
        let Kind::Asset(asset) = &obj.kind else { return Ok(None); };
        let (Some(fields), Some(src)) = (&asset.fields, asset.source) else { return Ok(None); };
        let format = match fields.int("m_TextureFormat") {
            Some(10) => BcFormat::Bc1,
            Some(12) => BcFormat::Bc3,
            Some(25) => BcFormat::Bc7,
            _ => return Ok(None),
        };
        let Ok(level) = crate::unity6::TextureLevel::select(fields, 0) else { return Ok(None); };
        (format, level, src.file)
    };
    let (w, h) = level.dimensions();
    let files = e.files()?;
    let Ok(blocks) = level.bytes(&|path| texture_stream(&files, Some(file), path)) else { return Ok(None); };
    Ok(encode_bc_rgba_texture(w, h, format, &blocks).ok().map(|payload| (u64::from(w) * u64::from(h) * 4, payload)))
}

pub(crate) fn texture_stream(files: &crate::native::assets::Files, file: Option<usize>, path: &str) -> Option<std::sync::Arc<dyn crysirror_core::service::AssetReader>> {
    let name = crate::native::assets::key(path);
    let short = name.rsplit('/').next().unwrap_or(&name);
    file.and_then(|i| files.files.get(i)).into_iter().chain(files.files.iter())
        .find_map(|f| f.streams.get(&name).or_else(|| f.streams.get(short)).cloned())
}

fn serialized_pixels(e: &Engine, id: i32, mip: u32) -> R<Option<Pixels>> {
    let (level, file) = {
        let world = e.world()?;
        let obj = world.obj(id)?;
        if obj.class != CLASS_TEXTURE_2D { return Ok(None); }
        let Kind::Asset(asset) = &obj.kind else { return Ok(None) };
        let Some(fields) = &asset.fields else { return Ok(None) };
        let image = if e.unity_version.starts_with("1.") { fields.int("m_Frame").unwrap_or(0) as u32 } else { 0 };
        (crate::unity6::TextureLevel::select_image(fields, mip, image), asset.source.map(|s| s.file))
    };
    let surface = if e.unity_version.starts_with("1.") {
        level.and_then(crate::unity6::TextureLevel::decode_legacy)
    } else {
        let files = e.files()?;
        level.and_then(|level| level.decode(&|path| texture_stream(&files, file, path)))
    };
    match surface {
        Ok(s) => Ok(Some(Pixels {
            width: s.width, height: s.height, rgba: s.rgba.into(), revision: 0,
        })),
        Err(err) => {
            e.warn(format!("texture {}: {err:#}", e.world()?.obj(id)?.name));
            Ok(None)
        }
    }
}

pub(crate) fn texture_size(e: &Engine, id: i32) -> R<(i32, i32)> {
    if let Some(p) = e.gfx()?.textures.get(&id) {
        return Ok((p.width as i32, p.height as i32));
    }
    props::with_fields(e, id, |f, _| (f.int("m_Width").unwrap_or(0) as i32, f.int("m_Height").unwrap_or(0) as i32))
}

fn colors_in(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Vec<[u8; 4]>> {
    let (ty, rows) = crate::native::bind::mesh::elements(e, vm, v, None)?;
    let scale = if ty == "UnityEngine.Color32" { 1.0 } else { 255.0 };
    Ok(rows.iter().map(|c| std::array::from_fn(|i| (c.get(i).copied().unwrap_or(1.0) * scale).round().clamp(0.0, 255.0) as u8)).collect())
}

fn is_readable(e: &Engine, id: i32) -> R<bool> {
    let world = e.world()?;
    let object = world.obj(id)?;
    Ok(match &object.kind {
        Kind::Asset(asset) => asset.fields.as_ref().and_then(|f| f.bool("m_IsReadable")).unwrap_or(false),
        _ => false,
    })
}

fn require_readable(e: &Engine, id: i32) -> R<()> {
    if is_readable(e, id)? { return Ok(()); }
    Err(crysirror_dotnet::clr::Error::Managed {
        type_name: "UnityEngine.UnityException".into(),
        message: format!("Texture '{}' is not readable, the texture memory can not be accessed from scripts.", e.world()?.obj(id)?.name),
        stack_trace: Vec::new(),
    })
}

pub(crate) fn cpu_pixels(e: &Engine, id: i32) -> R<Pixels> {
    require_readable(e, id)?;
    if let Some(p) = e.gfx()?.texture_edits.get(&id) {
        return Ok(p.clone());
    }
    if let Some(raw) = e
        .gfx()?
        .mip_chains
        .get(&id)
        .and_then(|c| c.staged_raw.clone())
    {
        return raw.decode(0);
    }
    pixels(e, id)?.ok_or_else(|| host("texture has no pixel data"))
}

/// Write a block in Unity (bottom-up) coordinates.
pub(crate) fn write_block(
    e: &Engine,
    id: i32,
    mip: i32,
    x: i32,
    y: i32,
    bw: i32,
    bh: i32,
    colors: &[[u8; 4]],
) -> R<()> {
    require_readable(e, id)?;
    let (width, height) = mips::size(e, id, mip)?;
    let (left, bottom) = (x.max(0), y.max(0));
    let (right, top) = (
        x.saturating_add(bw).min(width),
        y.saturating_add(bh).min(height),
    );
    if colors.is_empty() || left >= right || bottom >= top {
        return Ok(());
    }
    let mut g = e.gfx()?;
    let p = if mip == 0 {
        if !g.texture_edits.contains_key(&id) {
            drop(g);
            let data = mips::cpu(e, id, mip)?;
            g = e.gfx()?;
            g.texture_edits.insert(id, data);
        }
        g.texture_edits.get_mut(&id).unwrap()
    } else {
        if !g
            .mip_chains
            .get(&id)
            .is_some_and(|c| c.pending.contains_key(&(mip as u32)))
        {
            drop(g);
            let data = mips::cpu(e, id, mip)?;
            g = e.gfx()?;
            g.mip_chains
                .entry(id)
                .or_default()
                .pending
                .insert(mip as u32, data);
        }
        g.mip_chains
            .get_mut(&id)
            .unwrap()
            .pending
            .get_mut(&(mip as u32))
            .unwrap()
    };
    let mut touched = false;
    for ty in bottom..top {
        let row = (i64::from(ty) - i64::from(y)) * i64::from(bw);
        for tx in left..right {
            let Ok(index) = usize::try_from(row + i64::from(tx) - i64::from(x)) else {
                break;
            };
            let Some(color) = colors.get(index) else {
                break;
            };
            let at = (((height - 1 - ty) as usize) * (width as usize) + tx as usize) * 4;
            std::sync::Arc::make_mut(&mut p.rgba)[at..at + 4].copy_from_slice(color);
            touched = true;
        }
    }
    if touched && let Some(chain) = g.mip_chains.get_mut(&id) {
        chain.encoded_levels.remove(&(mip as u32));
    }
    Ok(())
}

pub(super) fn read_block(e: &Engine, id: i32, mip: i32, x: i32, y: i32, bw: i32, bh: i32) -> R<Vec<[u8; 4]>> {
    let p = mips::cpu(e, id, mip)?;
    let (w, h) = (p.width as i32, p.height as i32);
    let count = usize::try_from(bw)
        .ok()
        .zip(usize::try_from(bh).ok())
        .and_then(|(x, y)| x.checked_mul(y))
        .filter(|&n| n <= crysirror_image::MAX_DECODED_BYTES as usize / 4)
        .ok_or_else(|| host("invalid pixel block extent"))?;
    let mut out = Vec::new();
    out.try_reserve_exact(count)
        .map_err(|_| host("pixel block allocation failed"))?;
    if w == 0 || h == 0 {
        out.resize(count, [0; 4]);
        return Ok(out);
    }
    for j in 0..bh {
        for i in 0..bw {
            let (tx, ty) = (
                x.saturating_add(i).clamp(0, w - 1),
                y.saturating_add(j).clamp(0, h - 1),
            );
            let at = (((h - 1 - ty) * w + tx) * 4) as usize;
            out.push([p.rgba[at], p.rgba[at + 1], p.rgba[at + 2], p.rgba[at + 3]]);
        }
    }
    Ok(out)
}

pub(super) fn color_array(e: &Engine, vm: &mut Runtime, colors: &[[u8; 4]], c32: bool) -> R<Value> {
    let name = if c32 { "UnityEngine.Color32" } else { "UnityEngine.Color" };
    let mut values = Vec::with_capacity(colors.len());
    for c in colors {
        let f: Vec<f32> = c.iter().map(|&b| if c32 { f32::from(b) } else { f32::from(b) / 255.0 }).collect();
        values.push(e.layouts.make(vm, name, &f)?);
    }
    let ty = e.layouts.get(vm, name)?.ty;
    Ok(Value::Object(vm.new_array(ty, values)?))
}

// Converting a GraphicsFormat to TextureFormat erases the transfer function.
// Preserve it separately, as on serialized Unity textures.
fn set_transfer(e: &Engine, id: i32, srgb: bool) -> R<()> {
    props::update_fields(e, id, |f| {
        props::set_field(f, "m_ColorSpace", managed::Value::Int(i64::from(srgb)));
    })
}

pub(crate) fn create_texture(e: &Engine, vm: &mut Runtime, wrapper: &Value, w: i32, h: i32, format: i32) -> R<i32> {
    let (width,height) = (u32::try_from(w).ok(),u32::try_from(h).ok());
    // Zero sizes are valid: scripts create `new Texture2D(0, 0)` and load
    // an image into it.
    let count = width.zip(height).filter(|(w,h)| *w <= 16384 && *h <= 16384)
        .and_then(|(w,h)| usize::try_from(u64::from(w)*u64::from(h)*4).ok())
        .ok_or_else(|| host(format!("invalid Texture2D dimensions {w}x{h}")))?;
    let rgba = e.gfx()?.transparent(count)?;
    let mut f = Fields::default();
    f.0.push(("m_IsReadable".into(), managed::Value::Bool(true)));
    f.0.push(("m_Width".into(), managed::Value::Int(i64::from(w))));
    f.0.push(("m_Height".into(), managed::Value::Int(i64::from(h))));
    f.0.push(("m_TextureFormat".into(), managed::Value::Int(i64::from(format))));
    let id = new_asset(e, vm, wrapper.as_object()?, CLASS_TEXTURE_2D, "", f)?;
    let mut g = e.gfx()?;
    let revision = g.revision();
    g.textures.insert(id, Pixels { width: w as u32, height: h as u32, rgba, revision });
    Ok(id)
}

/// A built-in solid texture (white/black), created once.
fn solid_texture(e: &Engine, vm: &mut Runtime, white: bool) -> R<Value> {
    let existing = { let g = e.gfx()?; if white { g.white } else { g.black } };
    if let Some(id) = existing {
        return e.world()?.wrapper(id);
    }
    let ty = e.managed_type(vm, "UnityEngine.Texture2D")?;
    let obj = vm.new_object(&ty)?;
    let id = create_texture(e, vm, &Value::Object(obj), 4, 4, 4)?;
    {
        let mut g = e.gfx()?;
        if let Some(p) = g.textures.get_mut(&id) {
            let c = if white { [255, 255, 255, 255] } else { [0, 0, 0, 255] };
            for px in std::sync::Arc::make_mut(&mut p.rgba).chunks_mut(4) {
                px.copy_from_slice(&c);
            }
        }
        if white { g.white = Some(id) } else { g.black = Some(id) }
    }
    e.world()?.obj_mut(id)?.name = if white { "UnityWhite".into() } else { "UnityBlack".into() };
    e.world()?.wrapper(id)
}

pub(crate) struct SpriteInfo {
    pub rect: [f32; 4],
    pub texture_rect: [f32; 4],
    pub texture_offset: Vec2,
    pub border: Vec4,
    pub pivot: Vec2,
    pub ppu: f32,
    pub texture: Option<i32>,
}

impl SpriteInfo {
    /// Drawn rectangle (x0, y0, x1, y1) around the pivot, in units; a packed
    /// sprite covers only its trimmed texture rectangle.
    pub(crate) fn simple_rect(&self) -> [f32; 4] {
        let (x, y) = (-self.pivot.x * self.rect[2] / self.ppu, -self.pivot.y * self.rect[3] / self.ppu);
        if self.texture_rect[2] > 0.0 && self.texture_rect[3] > 0.0 {
            let (x, y) = (x + self.texture_offset.x / self.ppu, y + self.texture_offset.y / self.ppu);
            return [x, y, x + self.texture_rect[2] / self.ppu, y + self.texture_rect[3] / self.ppu];
        }
        [x, y, x + self.rect[2] / self.ppu, y + self.rect[3] / self.ppu]
    }
}

/// Borrow a TextAsset in place. Only the mutable managed byte[] needs
/// an independent copy. A Vec<Value> per byte dwarfs binary TextAssets.
pub(super) fn script_bytes<'a>(world: &'a world::World, this: &Value) -> R<&'a [u8]> {
    let Kind::Asset(asset) = &world.obj(world.id(this)?)?.kind else {
        return Err(host("not a TextAsset"));
    };
    Ok(match asset.fields.as_ref().and_then(|f| f.get("m_Script")) {
        Some(managed::Value::String(s)) => s.as_bytes(),
        Some(managed::Value::Bytes(b)) => b,
        _ => &[],
    })
}

pub(crate) fn sprite(e: &Engine, vm: &mut Runtime, id: i32) -> R<SpriteInfo> {
    let (f, _) = asset_fields(e, id)?;
    let fl = |path: &str, d: &[f32]| props::floats(props::field(&f, path), d.len()).unwrap_or_else(|| d.to_vec());
    let rect = fl("m_Rect", &[0.0, 0.0, 0.0, 0.0]);
    let render = sprite_data::read(e, vm, id)?;
    let tex_rect = render.rect.unwrap_or([rect[0], rect[1], rect[2], rect[3]]);
    let off = render.offset;
    let border = fl("m_Border", &[0.0; 4]);
    let pivot = fl("m_Pivot", &[0.5, 0.5]);
    let ppu = f.float("m_PixelsToUnits").unwrap_or(100.0) as f32;
    let color = props::resolve_pointer(e, vm, render.file, render.color)?;
    let texture = e.world()?.try_id(&color);
    Ok(SpriteInfo {
        rect: [rect[0], rect[1], rect[2], rect[3]],
        texture_rect: [tex_rect[0], tex_rect[1], tex_rect[2], tex_rect[3]],
        texture_offset: Vec2::new(off[0], off[1]),
        border: Vec4::new(border[0], border[1], border[2], border[3]),
        pivot: Vec2::new(pivot[0], pivot[1]),
        ppu,
        texture,

    })
}

pub(crate) fn sprite_uv(e: &Engine, s: &SpriteInfo, inner: bool) -> R<Vec4> {
    let (w, h) = match s.texture {
        Some(t) => texture_size(e, t)?,
        None => (1, 1),
    };
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let r = s.texture_rect;
    let mut uv = Vec4::new(r[0] / w, r[1] / h, (r[0] + r[2]) / w, (r[1] + r[3]) / h);
    if inner {
        let pad_l = s.texture_offset.x;
        let pad_b = s.texture_offset.y;
        uv += Vec4::new((s.border.x - pad_l).max(0.0) / w, (s.border.y - pad_b).max(0.0) / h, -(s.border.z).max(0.0) / w, -(s.border.w).max(0.0) / h);
    }
    Ok(uv)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    modern_material::install(vm, e);
    let stock_scalar55 = legacy_scalar55::install(vm, e);
    let stock_uv55 = stock_scalar55 && legacy_texture_uv55::install(vm, e);
    if stock_uv55 {
        legacy_texture55::install(vm, e);
    }
    legacy_globals55::install(vm, e);
    legacy_global_texture55::install(vm, e);
    volume::install(vm, e);
    volume::install_array(vm, e);
    volume::install_cube(vm, e);
    textures::install(vm, e);
    empty_texture::install(vm, e);
    pages::install(vm, e);
    const MA: &str = "UnityEngine.Material";
    let create = |e: &Engine, vm: &mut Runtime, this: &Value, source: Option<MaterialData>, shader: Option<i32>| -> R<Option<Value>> {
        let name = match shader {
            Some(s) => shader_name(e, s)?,
            None => String::new(),
        };
        let id = new_asset(e, vm, this.as_object()?, CLASS_MATERIAL, &name, Fields::default())?;
        let mut m = source.unwrap_or_else(|| MaterialData { render_queue: -1, ..MaterialData::default() });
        if shader.is_some() {
            m.shader = shader;
        }
        e.gfx()?.materials.insert(id, m.into());
        Ok(None)
    };
    on(vm, e, MA, &["Internal_CreateWithShader", "CreateWithShader"], 2, true, move |e, vm, a| {
        let shader = e.world()?.try_id(&a[1]);
        create(e, vm, &a[0], None, shader)
    });
    on(vm, e, MA, &["Internal_CreateWithMaterial", "CreateWithMaterial"], 2, true, move |e, vm, a| {
        let src = e.world()?.id(&a[1])?;
        let m = material(e, vm, src)?;
        let name = e.world()?.obj(src)?.name.clone();
        let data = if stock_scalar55 {
            legacy_scalar55::saved_copy(&m)
        } else {
            (*m).clone()
        };
        create(e, vm, &a[0], Some(data), m.shader)?;
        let id = e.world()?.id(&a[0])?;
        e.world()?.obj_mut(id)?.name = name;
        Ok(None)
    });
    on(vm, e, MA, &["Internal_CreateWithString", "CreateWithString"], 2, true, move |e, vm, a| create(e, vm, &a[0], None, None));
    on(vm, e, MA, &["Internal_CreateWithString", "CreateWithString"], 1, true, move |e, vm, a| create(e, vm, &a[0], None, None));
    on(vm, e, MA, &["get_shader"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let s = material(e, vm, id)?.shader;
        Ok(Some(e.world()?.wrapper_opt(s)))
    });
    on(vm, e, MA, &["set_shader"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let s = e.world()?.try_id(&a[1]);
        update_material(e, vm, id, |m| m.shader = s)?;
        Ok(None)
    });
    on(vm, e, MA, &["get_renderQueue"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let q = material(e, vm, id)?.render_queue;
        Ok(Some(Value::I32(if q < 0 { 3000 } else { q })))
    });
    on(vm, e, MA, &["set_renderQueue"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let q = a[1].as_i32()?;
        update_material(e, vm, id, |m| m.render_queue = q)?;
        Ok(None)
    });
    let pname = |e: &Engine, v: &Value| -> R<String> { Ok(e.gfx()?.property_name(v.as_i32()?)) };
    on(vm, e, MA, &["HasProperty"], 1, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let n = match &a[1] {
            Value::I32(_) => pname(e, &a[1])?,
            v => text(vm, v)?,
        };
        let m = material(e, vm, id)?;
        let transient_uv = stock_uv55 && legacy_texture_uv55::contains_named(&m, &n)
            && match &a[1] {
                Value::I32(key) => e.gfx()?.registered_property_name(*key).is_some(),
                _ => true,
            };
        let transient_value = stock_scalar55
            && (legacy_scalar55::contains_scalar(&m, &n)
                || legacy_material_lists55::contains_array(&m, &n));
        Ok(boolean(transient_uv || transient_value || declared_property(e, &m, &n)?.is_some()))
    });
    for (name, integer) in [("GetFloatImpl", false), ("GetIntImpl", true)] {
        on(vm, e, MA, &[name], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let n = pname(e, &a[1])?;
            let m = material(e, vm, id)?;
            if integer {
                let value = match m.integers.get(&n) {
                    Some(v) => *v,
                    None => declared_property(e, &m, &n)?.filter(|(ty, _)| *ty == 5)
                        .map_or(0, |(_, default)| default[0] as i32),
                };
                return Ok(Some(Value::I32(value)));
            }
            let value = match m.floats.get(&n) {
                Some(value) => *value,
                None => declared_property(e, &m, &n)?.filter(|(ty, _)| matches!(ty, 2 | 3))
                    .map_or(0., |(_, default)| default[0]),
            };
            Ok(Some(Value::F32(value)))
        });
    }
    on(vm, e, MA, &["SetFloatImpl", "SetIntImpl"], 2, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let n = pname(e, &a[1])?;
        let property = a[1].as_i32()?;
        match &a[2] {
            Value::I32(i) => modern_material::tracking::write(e, vm, id, property, |m| {
                m.integers.insert(n, *i);
            })?,
            v => {
                let value = f32_arg(v)?;
                modern_material::tracking::write(e, vm, id, property, |m| {
                    m.floats.insert(n, value);
                })?;
            }
        }
        Ok(None)
    });
    let get_color = move |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, out: &Value, vector: bool| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let n = pname(e, name)?;
        let m = material(e, vm, id)?;
        let c = match m.colors.get(&n) {
            Some(color) => *color,
            None => declared_property(e, &m, &n)?.filter(|(ty, _)| matches!(ty, 0 | 1))
                .map_or(Vec4::ZERO, |(_, default)| Vec4::from_array(default)),
        };
        if vector { e.layouts.put_vec4(vm, out, c)? } else { e.layouts.put_color(vm, out, c.to_array())? }
        Ok(None)
    };
    let set_color = move |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, v: &Value, vector: bool| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let n = pname(e, name)?;
        let c = if vector { e.layouts.vec4(vm, v)? } else { Vec4::from(e.layouts.color(vm, v)?) };
        update_material(e, vm, id, |m| {
            m.colors.insert(n, c);
        })?;
        Ok(None)
    };
    on(vm, e, MA, &["GetColorImpl_Injected"], 2, false, move |e, vm, a| get_color(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, MA, &["INTERNAL_CALL_GetColorImpl"], 3, true, move |e, vm, a| get_color(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, MA, &["GetVectorImpl_Injected"], 2, false, move |e, vm, a| get_color(e, vm, &a[0], &a[1], &a[2], true));
    on(vm, e, MA, &["INTERNAL_CALL_GetVectorImpl"], 3, true, move |e, vm, a| get_color(e, vm, &a[0], &a[1], &a[2], true));
    on(vm, e, MA, &["SetColorImpl_Injected"], 2, false, move |e, vm, a| set_color(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, MA, &["INTERNAL_CALL_SetColorImpl"], 3, true, move |e, vm, a| set_color(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, MA, &["SetVectorImpl_Injected"], 2, false, move |e, vm, a| set_color(e, vm, &a[0], &a[1], &a[2], true));
    on(vm, e, MA, &["INTERNAL_CALL_SetVectorImpl"], 3, true, move |e, vm, a| set_color(e, vm, &a[0], &a[1], &a[2], true));
    let set_matrix = move |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, v: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let n = pname(e, name)?;
        let m4 = e.layouts.mat4(vm, v)?;
        update_material(e, vm, id, |m| {
            m.matrices.insert(n, m4);
        })?;
        Ok(None)
    };
    on(vm, e, MA, &["SetMatrixImpl_Injected"], 2, false, move |e, vm, a| set_matrix(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, MA, &["INTERNAL_CALL_SetMatrixImpl"], 3, true, move |e, vm, a| set_matrix(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, MA, &["GetTextureImpl"], 1, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let n = pname(e, &a[1])?;
        let t = material(e, vm, id)?.textures.get(&n).and_then(|t| t.texture);
        Ok(Some(e.world()?.wrapper_opt(t)))
    });
    on(vm, e, MA, &["SetTextureImpl", "SetRenderTextureImpl"], 2, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let n = pname(e, &a[1])?;
        let t = e.world()?.try_id(&a[2]);
        update_material(e, vm, id, |m| {
            m.textures.entry(n).or_insert(TexEnv { texture: None, scale: Vec2::ONE, offset: Vec2::ZERO }).texture = t;
        })?;
        Ok(None)
    });
    on(vm, e, MA, &["SetRenderTextureImpl"], 3, false, move |e, vm, a| {
        color_element(a[3].as_i32()?)?;
        let id = e.world()?.id(&a[0])?;
        let n = pname(e, &a[1])?;
        let t = e.world()?.try_id(&a[2]);
        update_material(e, vm, id, |m| {
            m.textures.entry(n).or_insert(TexEnv { texture: None, scale: Vec2::ONE, offset: Vec2::ZERO }).texture = t;
        })?;
        Ok(None)
    });
    let scale_offset = move |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, out: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let n = pname(e, name)?;
        let t = material(e, vm, id)?.textures.get(&n).cloned().unwrap_or(TexEnv { texture: None, scale: Vec2::ONE, offset: Vec2::ZERO });
        e.layouts.put_vec4(vm, out, Vec4::new(t.scale.x, t.scale.y, t.offset.x, t.offset.y))?;
        Ok(None)
    };
    on(vm, e, MA, &["GetTextureScaleAndOffsetImpl_Injected"], 2, false, move |e, vm, a| scale_offset(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, MA, &["INTERNAL_CALL_GetTextureScaleAndOffsetImpl"], 3, true, move |e, vm, a| scale_offset(e, vm, &a[0], &a[1], &a[2]));
    for (names, scale) in [(&["SetTextureScaleImpl_Injected"][..], true), (&["SetTextureOffsetImpl_Injected"], false)] {
        on(vm, e, MA, names, 2, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let n = pname(e, &a[1])?;
            let v = e.layouts.vec2(vm, &a[2])?;
            update_material(e, vm, id, |m| {
                let t = m.textures.entry(n).or_insert(TexEnv { texture: None, scale: Vec2::ONE, offset: Vec2::ZERO });
                if scale { t.scale = v } else { t.offset = v }
            })?;
            Ok(None)
        });
    }
    for (names, scale) in [(&["INTERNAL_CALL_SetTextureScaleImpl"][..], true), (&["INTERNAL_CALL_SetTextureOffsetImpl"], false)] {
        on(vm, e, MA, names, 3, true, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let n = pname(e, &a[1])?;
            let v = e.layouts.vec2(vm, &a[2])?;
            update_material(e, vm, id, |m| {
                let t = m.textures.entry(n).or_insert(TexEnv { texture: None, scale: Vec2::ONE, offset: Vec2::ZERO });
                if scale { t.scale = v } else { t.offset = v }
            })?;
            Ok(None)
        });
    }
    for (name, enable) in [("EnableKeyword", true), ("DisableKeyword", false)] {
        on(vm, e, MA, &[name], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let k = text(vm, &a[1])?;
            update_material(e, vm, id, |m| {
                m.keywords.retain(|x| *x != k);
                if enable {
                    m.keywords.push(k);
                }
            })?;
            Ok(None)
        });
    }
    on(vm, e, MA, &["IsKeywordEnabled"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let k = text(vm, &a[1])?;
        Ok(boolean(material(e, vm, id)?.keywords.contains(&k)))
    });
    on(vm, e, MA, &["get_shaderKeywords", "GetShaderKeywords"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let k = material(e, vm, id)?.keywords.clone();
        Ok(Some(crate::player_bindings::string_array(vm, k.into_iter())?))
    });
    on(vm, e, MA, &["set_shaderKeywords", "SetShaderKeywords"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let mut ks = Vec::new();
        for v in crate::native::serial::array_items(vm, &a[1])? {
            if !v.is_null() {
                ks.push(text(vm, &v)?);
            }
        }
        update_material(e, vm, id, |m| m.keywords = ks)?;
        Ok(None)
    });
    on(vm, e, MA, &["CopyPropertiesFromMaterial"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let src = e.world()?.id(&a[1])?;
        let m = material(e, vm, src)?;
        update_material(e, vm, id, |d| {
            let shader = d.shader;
            *d = (*m).clone();
            d.shader = shader;
        })?;
        Ok(None)
    });
    on(vm, e, MA, &["get_passCount"], 0, false, |_, _, _| Ok(Some(Value::I32(1))));
    // Immediate draws (GL, UIR) sample the pass material's main texture.
    on(vm, e, MA, &["SetPass"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let texture = material(e, vm, id)?.textures.get("_MainTex").and_then(|t| t.texture);
        let mut g = e.gfx()?;
        g.gl.pass_texture = texture;
        g.gl.pass_material = Some(id);
        Ok(boolean(true))
    });
    on(vm, e, MA, &["get_enableInstancing"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(material(e, vm, id)?.instancing))
    });
    on(vm, e, MA, &["set_enableInstancing"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let on = bool_arg(&a[1])?;
        update_material(e, vm, id, |m| m.instancing = on)?;
        Ok(None)
    });
    on(vm, e, MA, &["get_doubleSidedGI"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(material(e, vm, id)?.double_sided_gi))
    });
    on(vm, e, MA, &["set_doubleSidedGI"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let on = bool_arg(&a[1])?;
        update_material(e, vm, id, |m| m.double_sided_gi = on)?;
        Ok(None)
    });
    on(vm, e, MA, &["set_globalIlluminationFlags"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let flags = managed::Value::Int(a[1].as_i32()?.into());
        props::update_fields(e, id, |f| props::set_field(f, "m_LightmapFlags", flags))?;
        Ok(None)
    });
    on(vm, e, MA, &["GetTagImpl", "GetTag"], 3, false, |_, _, a| Ok(Some(a[3].clone())));
    on(vm, e, MA, &["GetFirstPropertyNameIdByAttribute"], 1, false, |_, _, _| Ok(Some(Value::I32(-1))));
    on(vm, e, MA, &["SetBufferImpl"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = e.gfx()?.property_name(a[1].as_i32()?);
        let buffer = super::compute::binding_id(e, vm, &a[2])?;
        let mut g = e.gfx()?;
        if buffer == 0 { g.material_buffers.remove(&(id, name)); } else { g.material_buffers.insert((id, name), buffer); }
        Ok(None)
    });

    const SH: &str = "UnityEngine.Shader";
    on(vm, e, SH, &["Find"], 1, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let s = find_shader(e, vm, &name)?;
        if s.is_none() {
            e.warn(format!("Shader.Find(\"{name}\") found no shader"));
        }
        Ok(Some(e.world()?.wrapper_opt(s)))
    });
    on(vm, e, SH, &["PropertyToID"], 1, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        Ok(Some(Value::I32(e.gfx()?.property_id(&name))))
    });
    on(vm, e, SH, &["get_isSupported"], 0, false, |_, _, _| Ok(boolean(true)));
    on(vm, e, SH, &["get_renderQueue"], 0, false, |_, _, _| Ok(Some(Value::I32(2000))));
    on(vm, e, SH, &["get_maximumLOD", "get_globalMaximumLOD"], 0, false, |_, _, _| Ok(Some(Value::I32(i32::MAX))));
    on(vm, e, SH, &["set_maximumLOD"], 1, false, |_, _, _| Ok(None));
    on(vm, e, SH, &["set_globalMaximumLOD", "set_maximumLOD"], 1, true, |_, _, _| Ok(None));
    use super::shader_variants::keywords2019;
    let versioned_keyword = |e: &Engine, vm: &Runtime, value: &Value| {
        if keywords2019::active(e) { keywords2019::key(vm, value) } else { text(vm, value) }
    };
    on(vm, e, SH, &["EnableKeyword"], 1, true, move |e, vm, a| {
        let k = versioned_keyword(e, vm, &a[0])?;
        let mut g = e.gfx()?;
        if keywords2019::active(e) && !g.keyword_registry_2019.reserve(&k) {
            return Ok(None);
        }
        g.record_global_keyword(&k);
        if !g.global_keywords.contains(&k) {
            g.global_keywords.push(k);
        }
        Ok(None)
    });
    on(vm, e, SH, &["DisableKeyword"], 1, true, move |e, vm, a| {
        let k = versioned_keyword(e, vm, &a[0])?;
        let mut g = e.gfx()?;
        if keywords2019::active(e) && !g.keyword_registry_2019.reserve(&k) {
            return Ok(None);
        }
        g.record_global_keyword(&k);
        g.global_keywords.retain(|x| *x != k);
        Ok(None)
    });
    on(vm, e, SH, &["IsKeywordEnabled"], 1, true, move |e, vm, a| {
        let k = versioned_keyword(e, vm, &a[0])?;
        let mut g = e.gfx()?;
        if keywords2019::active(e) && !g.keyword_registry_2019.reserve(&k) {
            return Ok(boolean(false));
        }
        Ok(boolean(g.global_keywords.contains(&k)))
    });
    on(vm, e, SH, &["SetGlobalFloatImpl", "SetGlobalIntImpl"], 2, true, |e, _, a| {
        let mut g = e.gfx()?;
        let n = g.property_name(a[0].as_i32()?);
        match &a[1] {
            Value::I32(i) => { g.global_integers.insert(n, *i); }
            v => { g.global_floats.insert(n, f32_arg(v)?); }
        }
        g.shader_changes.property(a[0].as_i32()?);
        Ok(None)
    });
    let set_global_vec = |e: &Engine, vm: &mut Runtime, name: &Value, v: &Value, color: bool| -> R<Option<Value>> {
        let c = if color { Vec4::from(e.layouts.color(vm, v)?) } else { e.layouts.vec4(vm, v)? };
        let mut g = e.gfx()?;
        let n = g.property_name(name.as_i32()?);
        g.shader_changes.property(name.as_i32()?);
        g.global_vectors.insert(n, c);
        Ok(None)
    };
    on(vm, e, SH, &["SetGlobalVectorImpl_Injected", "INTERNAL_CALL_SetGlobalVectorImpl"], 2, true, move |e, vm, a| set_global_vec(e, vm, &a[0], &a[1], false));
    on(vm, e, SH, &["SetGlobalColorImpl_Injected", "INTERNAL_CALL_SetGlobalColorImpl"], 2, true, move |e, vm, a| set_global_vec(e, vm, &a[0], &a[1], true));
    let set_global_texture=|e:&Engine, _: &mut Runtime, a:&[Value]|->R<Option<Value>> {
        if let Some(element)=a.get(2) {color_element(element.as_i32()?)?;}
        let t = e.world()?.try_id(&a[1]);
        let mut g = e.gfx()?;
        let n = g.property_name(a[0].as_i32()?);
        g.shader_changes.property(a[0].as_i32()?);
        if let Some(t) = t {
            g.global_textures.insert(n, t);
        } else {
            g.global_textures.remove(&n);
        }
        Ok(None)
    };
    on(vm, e, SH, &["SetGlobalTextureImpl", "SetGlobalRenderTextureImpl"], 2, true, set_global_texture);
    on(vm, e, SH, &["SetGlobalRenderTextureImpl"], 3, true, set_global_texture);
    on(vm, e, SH, &["GetGlobalIntImpl"], 1, true, |e, _, a| {
        let g = e.gfx()?;
        Ok(Some(Value::I32(g.global_integers.get(&g.property_name(a[0].as_i32()?)).copied().unwrap_or(0))))
    });
    on(vm, e, SH, &["GetGlobalFloatImpl"], 1, true, |e, _, a| {
        let g = e.gfx()?;
        Ok(Some(Value::F32(g.global_floats.get(&g.property_name(a[0].as_i32()?)).copied().unwrap_or(0.0))))
    });
    on(vm, e, SH, &["WarmupAllShaders"], 0, true, |_, _, _| Ok(None));

    const TX: &str = "UnityEngine.Texture";
    table(vm, e, TX, &[
        ("filterMode", "m_TextureSettings.m_FilterMode", P::Int(1)),
        ("anisoLevel", "m_TextureSettings.m_Aniso", P::Int(1)),
        ("wrapModeU", "m_TextureSettings.m_WrapU", P::Int(0)),
        ("wrapModeV", "m_TextureSettings.m_WrapV", P::Int(0)),
        ("wrapModeW", "m_TextureSettings.m_WrapW", P::Int(0)),
        ("mipMapBias", "m_TextureSettings.m_MipBias", P::Float(0.0)),
    ]);
    on(vm, e, TX, &["get_wrapMode"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(props::get_num(e,id,"m_TextureSettings.m_WrapU",0.)? as i32)))
    });
    on(vm, e, TX, &["set_wrapMode"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let mode = a[1].as_i32()?;
        props::update_fields(e, id, |f| {
            for key in ["m_WrapU","m_WrapV","m_WrapW"] {
                props::set_field(f,&format!("m_TextureSettings.{key}"),managed::Value::Int(mode.into()));
            }
        })?;
        Ok(None)
    });
    on(vm, e, TX, &["Internal_GetWidth"], 1, true, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(Some(Value::I32(texture_size(e, id)?.0))) });
    on(vm, e, TX, &["Internal_GetHeight"], 1, true, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(Some(Value::I32(texture_size(e, id)?.1))) });
    on(vm, e, TX, &["GetDataWidth", "get_width"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(Some(Value::I32(texture_size(e, id)?.0))) });
    on(vm, e, TX, &["GetDataHeight", "get_height"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(Some(Value::I32(texture_size(e, id)?.1))) });
    let dimension = |e: &Engine, _: &mut Runtime, a: &[Value]| {
        let w = e.world()?;
        let obj = w.obj(w.id(&a[0])?)?;
        let dimension = match obj.class {
            volume::CLASS => 3, // Tex3D
            89 => 4,           // Cube
            187 => 5,          // Tex2DArray
            188 => 6,          // CubeArray
            _ => 2,
        };
        Ok(Some(Value::I32(dimension)))
    };
    on(vm, e, TX, &["Internal_GetDimension"], 1, true, dimension);
    on(vm, e, TX, &["GetDimension", "get_dimension"], 0, false, dimension);
    for owner in [TX, "UnityEngine.Texture2D"] {
        on(vm, e, owner, &["get_isReadable", "IsReadable"], 0, false, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(boolean(is_readable(e, id)?))
        });
    }
    on(vm, e, TX, &["get_mipmapCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(mips::count(e, id)?)))
    });
    on(vm, e, TX, &["get_updateCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(e.gfx()?.texture_updates.get(&id).copied().unwrap_or(0) as i32)))
    });
    on(vm, e, TX, &["IncrementUpdateCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        e.gfx()?.texture_updated(id);
        Ok(None)
    });
    on(vm, e, TX, &["INTERNAL_get_texelSize", "get_texelSize_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (w, h) = texture_size(e, id)?;
        e.layouts.put_vec2(vm, &a[1], Vec2::new(1.0 / w.max(1) as f32, 1.0 / h.max(1) as f32))?;
        Ok(None)
    });
    on(vm, e, TX, &["GetNativeTexturePtr"], 0, false, |e, _, a| pages::handle(e,&a[0]).map(Some));
    on(vm, e, TX, &["GetNativeTextureID"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, TX, &["get_masterTextureLimit", "get_anisotropicFiltering"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, TX, &["set_masterTextureLimit", "set_anisotropicFiltering"], 1, true, |_, _, _| Ok(None));
    on(vm, e, TX, &["SetGlobalAnisotropicFilteringLimits"], 2, true, |_, _, _| Ok(None));

    const T2: &str = "UnityEngine.Texture2D";
    // Only 2017 has this native signature. Later managed wrappers perform
    // validation before forwarding to their version of Internal_CreateImpl.
    let engine = e.clone();
    vm.bind(crysirror_dotnet::clr::runtime::MethodKey::new(T2, "Internal_Create",
        &[T2, "System.Int32", "System.Int32", "UnityEngine.TextureFormat", "System.Boolean", "System.Boolean", "System.IntPtr"], true),
        move |vm, a| {
            let (w,h) = (a[1].as_i32()?, a[2].as_i32()?);
            let id = create_texture(&engine,vm,&a[0],w,h,a[3].as_i32()?)?;
            set_transfer(&engine, id, !bool_arg(&a[5])?)?;
            mips::set_count(&engine,id,w,h,-1,bool_arg(&a[4])?)?;
        pages::attach(&engine,vm,id,&a[6])?;
            Ok(None)
        });
    // Through 4.1: no native texture, and before 3.5 no linear flag.
    for arity in [5, 6] {
        on(vm, e, T2, &["Internal_Create"], arity, true, |e, vm, a| {
            let (w, h) = (a[1].as_i32()?, a[2].as_i32()?);
            let id = create_texture(e, vm, &a[0], w, h, a[3].as_i32()?)?;
            set_transfer(e, id, !a.get(5).map(bool_arg).transpose()?.unwrap_or(false))?;
            mips::set_count(e, id, w, h, -1, bool_arg(&a[4])?)?;
            Ok(None)
        });
    }
    // 2018+: Internal_CreateImpl(mono, w, h, mipCount, format, flags, nativeTex).
    on(vm, e, T2, &["Internal_CreateImpl"], 7, true, |e, vm, a| {
        let id = create_texture(e, vm, &a[0], a[1].as_i32()?, a[2].as_i32()?, super::graphics_format::texture_id(a[4].as_i32()?)?)?;
        let format = a[4].as_i32()?;
        set_transfer(e, id, super::format_utility::traits(format)
            .ok_or_else(|| host("unknown graphics transfer format"))?.srgb)?;
        mips::set_count(e,id,a[1].as_i32()?,a[2].as_i32()?,a[3].as_i32()?,a[5].as_i32()? & 1 != 0)?;
        pages::attach(e,vm,id,&a[6])?;
        Ok(boolean(true))
    });
    on(vm, e, T2, &["Internal_CreateImpl"], 6, true, |e, vm, a| {
        let id = create_texture(e, vm, &a[0], a[1].as_i32()?, a[2].as_i32()?, super::graphics_format::texture_id(a[3].as_i32()?)?)?;
        let format = a[3].as_i32()?;
        set_transfer(e, id, super::format_utility::traits(format)
            .ok_or_else(|| host("unknown graphics transfer format"))?.srgb)?;
        mips::set_count(e,id,a[1].as_i32()?,a[2].as_i32()?,-1,a[4].as_i32()? & 1 != 0)?;
        pages::attach(e,vm,id,&a[5])?;
        Ok(boolean(true))
    });
    on(vm, e, T2, &["get_whiteTexture"], 0, true, |e, vm, _| solid_texture(e, vm, true).map(Some));
    on(vm, e, T2, &["get_blackTexture"], 0, true, |e, vm, _| solid_texture(e, vm, false).map(Some));
    on(vm, e, T2, &["get_format"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(asset_fields(e, id)?.0.int("m_TextureFormat").unwrap_or(4) as i32)))
    });
    on(vm, e, T2, &["get_mipmapCount"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(Some(Value::I32(mips::count(e,id)?))) });
    on(vm, e, T2, &["Apply", "ApplyImpl"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        require_readable(e, id)?;
        pages::flush(e,vm,id)?;
        mips::apply(e,id,bool_arg(&a[1])?)?;
        if bool_arg(&a[2])? {
            props::update_fields(e, id, |f| props::set_field(f, "m_IsReadable", managed::Value::Bool(false)))?;
        }
        Ok(None)
    });
    on(vm, e, T2, &["SetPixels", "SetPixelsImpl"], 6, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let colors = colors_in(e, vm, &a[5])?;
        write_block(e, id, a[6].as_i32()?, a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?, &colors)?;
        Ok(None)
    });
    on(vm, e, T2, &["SetPixelsImpl"], 7, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let colors = colors_in(e, vm, &a[5])?;
        write_block(e, id, a[6].as_i32()?, a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?, &colors)?;
        Ok(None)
    });
    on(vm, e, T2, &["SetAllPixels32"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (w, h) = mips::size(e, id, a[2].as_i32()?)?;
        let colors = colors_in(e, vm, &a[1])?;
        write_block(e, id, a[2].as_i32()?, 0, 0, w, h, &colors)?;
        Ok(None)
    });
    on(vm, e, T2, &["SetBlockOfPixels32"], 6, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let colors = colors_in(e, vm, &a[5])?;
        write_block(e, id, a[6].as_i32()?, a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?, &colors)?;
        Ok(None)
    });
    let set_pixel = |e: &Engine, vm: &mut Runtime, this: &Value, mip: i32, x: &Value, y: &Value, c: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let c = e.layouts.color(vm, c)?;
        let px = c.map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8);
        write_block(e, id, mip, x.as_i32()?, y.as_i32()?, 1, 1, &[px])?;
        Ok(None)
    };
    on(vm, e, T2, &["SetPixelImpl_Injected"], 4, false, move |e, vm, a| set_pixel(e, vm, &a[0], a[1].as_i32()?, &a[2], &a[3], &a[4]));
    on(vm, e, T2, &["INTERNAL_CALL_SetPixel"], 4, true, move |e, vm, a| set_pixel(e, vm, &a[0], 0, &a[1], &a[2], &a[3]));
    pixel_data::install_sampling(vm, e);
    on(vm, e, T2, &["GetPixels"], 5, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let c = read_block(e, id, a[5].as_i32()?, a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?)?;
        if let Some(colors)=float_plane::block(e,vm,id,a[5].as_i32()?,[a[1].as_i32()?,a[2].as_i32()?,a[3].as_i32()?,a[4].as_i32()?])? {return Ok(Some(colors));}
        color_array(e, vm, &c, false).map(Some)
    });
    on(vm, e, T2, &["GetPixels32"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let mip = a[1].as_i32()?;
        let (w, h) = mips::size(e,id,mip)?;
        let c = read_block(e,id,mip,0,0,w,h)?;
        color_array(e, vm, &c, true).map(Some)
    });
    for arity in [2,4] {
        on(vm,e,T2,&["Resize","ResizeImpl","Internal_ResizeWH","ResizeWithFormatImpl"],arity,false,|e,vm,a|{
            let id=e.world()?.id(&a[0])?;
            require_readable(e,id)?;
            let (w,h)=(a[1].as_i32()?,a[2].as_i32()?);
            if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) {return Ok(boolean(false));}
            let has_mips=match a.get(4) {Some(v)=>bool_arg(v)?,None=>mips::count(e,id)?>1};
            let format=a.get(3).map(Value::as_i32).transpose()?;
            let length=w as usize*h as usize*4;
            let rgba=e.gfx()?.transparent(length)?;
            e.gfx()?.pages.unmap(vm,id)?;
            {
                let mut g=e.gfx()?;
                let revision=g.revision();
                g.texture_edits.remove(&id);
                g.mip_chains.remove(&id);
                if g.offscreen_mips.as_ref().is_some_and(|(key,_)| *key==id) {g.offscreen_mips=None;}
                g.textures.insert(id,Pixels {width:w as u32,height:h as u32,rgba,revision});
            }
            props::update_fields(e,id,|f|{
                f.0.retain(|(name,_)|name!="image data" && name!="m_StreamData");
                props::set_field(f,"m_Width",managed::Value::Int(w.into()));
                props::set_field(f,"m_Height",managed::Value::Int(h.into()));
                if let Some(format)=format {props::set_field(f,"m_TextureFormat",managed::Value::Int(format.into()));}
            })?;
            mips::set_count(e,id,w,h,-1,has_mips)?;
            Ok(boolean(true))
        });
    }
    for (array, pointer, returns_bool) in [
        ("LoadRawTextureData_ImplArray","LoadRawTextureData_ImplPointer",false),
        ("LoadRawTextureDataImplArray","LoadRawTextureDataImpl",true),
    ] {
        let result = move |ok:bool| -> R<Option<Value>> {
            if returns_bool { Ok(boolean(ok)) } else if ok { Ok(None) } else {
                Err(crysirror_dotnet::clr::Error::Managed {type_name:"UnityEngine.UnityException".into(),message:"Insufficient raw texture data".into(),stack_trace:Vec::new()})
            }
        };
        on(vm,e,T2,&[array],1,false,move |e,vm,a| {
            let id=e.world()?.id(&a[0])?;
            require_readable(e,id)?;
            result(!a[1].is_null() && mips::stage_raw(e,id,vm.byte_array(a[1].as_object()?)?)?)
        });
        on(vm,e,T2,&[pointer],2,false,move |e,vm,a| {
            let id=e.world()?.id(&a[0])?;
            require_readable(e,id)?;
            let len=usize::try_from(a[2].as_i32()?).map_err(|_|host("negative raw texture length"))?;
            result(mips::stage_raw(e,id,vm.read_native(a[1].as_native_int()? as usize,len)?)?)
        });
    }
    on(vm, e, T2, &["Compress", "INTERNAL_CALL_Compress"], 1, false, |_, _, _| Ok(None));
    // ReadPixels copies from the active RenderTexture (Unity coordinates,
    // origin bottom-left) into the CPU copy; Apply uploads it.
    fn read_pixels(e: &Engine, vm: &mut Runtime, this: &Value, rect: &Value, dx: &Value, dy: &Value) -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let r = e.layouts.rect(vm, rect)?;
        let (dx, dy) = (dx.as_i32()?, dy.as_i32()?);
        let source = e.gfx()?.active_render_texture;
        // Without an active RenderTexture: the latest presented frame.
        let src = match source {
            Some(source) => {
                let Some(src) = e.gfx()?.textures.get(&source).cloned() else { return Ok(None) };
                src
            }
            None => {
                let mut c = e.captures.lock().map_err(|_| host("capture lock"))?;
                let Some((size, rgba)) = c.frame() else {
                    if c.first_miss() {
                        e.warn("Texture2D.ReadPixels from the back buffer: no frame has been presented yet; the texture is unchanged");
                    }
                    return Ok(None);
                };
                Pixels { width: size[0], height: size[1], rgba: rgba.to_vec().into(), revision: 0 }
            }
        };
        let (sw, sh) = (src.width as i32, src.height as i32);
        let (x0, y0, bw, bh) = (r[0].round() as i32, r[1].round() as i32, r[2].round() as i32, r[3].round() as i32);
        let mut colors = Vec::with_capacity((bw.max(0) * bh.max(0)) as usize);
        for j in 0..bh {
            for i in 0..bw {
                let (sx, sy) = (x0 + i, y0 + j);
                colors.push(if sx < 0 || sy < 0 || sx >= sw || sy >= sh {
                    [0, 0, 0, 0]
                } else {
                    let at = (((sh - 1 - sy) * sw + sx) * 4) as usize;
                    [src.rgba[at], src.rgba[at + 1], src.rgba[at + 2], src.rgba[at + 3]]
                });
            }
        }
        write_block(e, id, 0, dx, dy, bw, bh, &colors)?;
        Ok(None)
    }
    on(vm, e, T2, &["ReadPixels", "ReadPixelsImpl_Injected"], 4, false, |e, vm, a| read_pixels(e, vm, &a[0], &a[1], &a[2], &a[3]));
    on(vm, e, T2, &["INTERNAL_CALL_ReadPixels"], 5, true, |e, vm, a| read_pixels(e, vm, &a[0], &a[1], &a[2], &a[3]));

    const IC: &str = "UnityEngine.ImageConversion";
    for arity in [2, 3] {
        on(vm, e, IC, &["LoadImage"], arity, true, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let bytes = vm.byte_array(a[1].as_object()?)?;
            let readable = !a.get(2).map(bool_arg).transpose()?.unwrap_or(false);
            Ok(boolean(load_image_into(e, id, &bytes, readable)?))
        });
    }
    on(vm, e, IC, &["EncodeToPNG"], 1, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let p = cpu_pixels(e, id)?;
        let format = props::get_num(e, id, "m_TextureFormat", 4.)? as i32;
        let surface = crysirror_image::ImageSurface { width: p.width, height: p.height, rgba: p.rgba.to_vec() };
        let png = textures::encode_png_surface(&surface, format)?;
        Ok(Some(Value::Object(vm.new_byte_array(png)?)))
    });

    const SP: &str = "UnityEngine.Sprite";
    let rect_out = |e: &Engine, vm: &mut Runtime, this: &Value, out: &Value, which: u8| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let s = sprite(e, vm, id)?;
        e.layouts.put_rect(vm, out, if which == 0 { s.rect } else { s.texture_rect })?;
        Ok(None)
    };
    on(vm, e, SP, &["INTERNAL_get_rect", "get_rect_Injected"], 1, false, move |e, vm, a| rect_out(e, vm, &a[0], &a[1], 0));
    on(vm, e, SP, &["INTERNAL_get_textureRect", "get_textureRect_Injected", "GetTextureRect_Injected"], 1, false, move |e, vm, a| rect_out(e, vm, &a[0], &a[1], 1));
    on(vm, e, SP, &["INTERNAL_get_border", "get_border_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let s = sprite(e, vm, id)?;
        e.layouts.put_vec4(vm, &a[1], s.border)?;
        Ok(None)
    });
    let pivot = |e: &Engine, vm: &mut Runtime, sprite_v: &Value, out: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(sprite_v)?;
        let s = sprite(e, vm, id)?;
        e.layouts.put_vec2(vm, out, Vec2::new(s.pivot.x * s.rect[2], s.pivot.y * s.rect[3]))?;
        Ok(None)
    };
    on(vm, e, SP, &["get_pivot_Injected"], 1, false, move |e, vm, a| pivot(e, vm, &a[0], &a[1]));
    on(vm, e, SP, &["Internal_GetPivot"], 2, true, move |e, vm, a| pivot(e, vm, &a[0], &a[1]));
    let offset = |e: &Engine, vm: &mut Runtime, sprite_v: &Value, out: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(sprite_v)?;
        let s = sprite(e, vm, id)?;
        e.layouts.put_vec2(vm, out, s.texture_offset)?;
        Ok(None)
    };
    on(vm, e, SP, &["get_textureRectOffset_Injected", "GetTextureRectOffset_Injected"], 1, false, move |e, vm, a| offset(e, vm, &a[0], &a[1]));
    on(vm, e, SP, &["Internal_GetTextureRectOffset"], 2, true, move |e, vm, a| offset(e, vm, &a[0], &a[1]));
    on(vm, e, SP, &["get_pixelsPerUnit"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::F32(sprite(e, vm, id)?.ppu)))
    });
    on(vm, e, SP, &["get_texture", "GetTexture"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let t = sprite(e, vm, id)?.texture;
        Ok(Some(e.world()?.wrapper_opt(t)))
    });
    sprite_data::install(vm, e);
    sprite_shapes::install(vm, e);
    on(vm, e, SP, &["INTERNAL_get_bounds", "get_bounds_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let s = sprite(e, vm, id)?;
        let size = glam::Vec3::new(s.rect[2] / s.ppu, s.rect[3] / s.ppu, 0.2);
        let center = glam::Vec3::new((0.5 - s.pivot.x) * size.x, (0.5 - s.pivot.y) * size.y, 0.0);
        let layout = e.layouts.get(vm, "UnityEngine.Bounds")?;
        let mut b = crysirror_dotnet::clr::value::StructValue::new(layout.ty.clone());
        let c = e.layouts.new_vec3(vm, center)?;
        let x = e.layouts.new_vec3(vm, size * 0.5)?;
        for (f, v) in layout.fields.iter().zip([c, x]) {
            b.fields.insert(f.clone(), v);
        }
        crate::native::math::put(vm, &a[1], Value::Struct(Box::new(b)))?;
        Ok(None)
    });
    // SpriteRenderer bounds in its local space: the sprite's own bounds
    // (Simple), or the renderer's `size` around the sprite pivot (Sliced 1,
    // Tiled 2). 2019.4 passes the draw mode; 2017.4 reads the renderer's.
    fn renderer_sprite_bounds(e: &Engine, vm: &mut Runtime, renderer: &Value, mode: Option<i32>, out: &Value) -> R<Option<Value>> {
        let rid = e.world()?.id(renderer)?;
        let mode = match mode { Some(m) => m, None => props::get_num(e, rid, "m_DrawMode", 0.)? as i32 };
        let (center, extents) = match props::object_id(e, vm, rid, "m_Sprite")? {
            Some(sid) => {
                let s = sprite(e, vm, sid)?;
                let size = if mode == 0 {
                    glam::Vec2::new(s.rect[2] / s.ppu, s.rect[3] / s.ppu)
                } else {
                    let v = props::get_floats(e, rid, "m_Size", &[1., 1.])?;
                    glam::Vec2::new(v[0], v[1])
                };
                (glam::Vec3::new((0.5 - s.pivot.x) * size.x, (0.5 - s.pivot.y) * size.y, 0.), glam::Vec3::new(size.x * 0.5, size.y * 0.5, 0.1))
            }
            None => (glam::Vec3::ZERO, glam::Vec3::ZERO),
        };
        let b = super::mesh::bounds_value(e, vm, center, extents)?;
        crate::native::math::put(vm, out, b)?;
        Ok(None)
    }
    on(vm, e, "UnityEngine.SpriteRenderer", &["Internal_GetSpriteBounds_Injected"], 2, false, |e, vm, a| renderer_sprite_bounds(e, vm, &a[0], Some(a[1].as_i32()?), &a[2]));
    on(vm, e, "UnityEngine.SpriteRenderer", &["INTERNAL_CALL_GetSpriteBounds"], 2, true, |e, vm, a| renderer_sprite_bounds(e, vm, &a[0], None, &a[1]));
    // OverrideGeometry: vertices in the sprite rect's pixel space (inside
    // the rect, as the player checks) and triangles replace the quad.
    on(vm, e, SP, &["OverrideGeometry"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let s = sprite(e, vm, id)?;
        let verts = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let tris = if a[2].is_null() { Vec::new() } else { vm.array_values(&a[2])? };
        let mut flat = Vec::with_capacity(verts.len() * 2);
        for v in &verts {
            let p = e.layouts.vec2(vm, v)?;
            if !(0.0..=s.rect[2]).contains(&p.x) || !(0.0..=s.rect[3]).contains(&p.y) {
                return Err(host("Sprite.OverrideGeometry: a vertex lies outside the sprite rect"));
            }
            flat.extend([p.x, p.y]);
        }
        let indices: Vec<i64> = tris.iter().map(|t| t.as_i32().map(|i| i64::from(i as u16))).collect::<R<_>>()?;
        if indices.len() % 3 != 0 || indices.iter().any(|&i| i as usize >= verts.len()) {
            return Err(host("Sprite.OverrideGeometry: invalid triangle list"));
        }
        e.gfx()?.sprites.invalidate(vm, id)?;
        props::update_fields(e, id, |f| {
            props::set_field(f, "crysirror:geometry", managed::Value::Floats(flat));
            props::set_field(f, "crysirror:triangles", managed::Value::Array(indices.into_iter().map(managed::Value::Int).collect()));
        })?;
        Ok(None)
    });
    let quad = |e: &Engine, vm: &mut Runtime, this: &Value, what: u8| -> R<Option<Value>> {
        if let Some(v) = super::sprite_data::managed(e, vm, this, what)? { return Ok(Some(v)); }
        raw_quad(e, vm, this, what)
    };
    on(vm, e, SP, &["get_vertices", "GetVertices"], 0, false, move |e, vm, a| quad(e, vm, &a[0], 0));
    on(vm, e, SP, &["get_uv", "GetUV"], 0, false, move |e, vm, a| quad(e, vm, &a[0], 1));
    on(vm, e, SP, &["get_triangles", "GetTriangles"], 0, false, move |e, vm, a| quad(e, vm, &a[0], 2));
    let create_sprite = |e: &Engine, vm: &mut Runtime, texture: &Value, rect: &Value, pivot: &Value, ppu: f32, border: Option<&Value>, shape: bool| -> R<Option<Value>> {
        let tex = e.world()?.try_id(texture);
        let r = e.layouts.rect(vm, rect)?;
        let p = e.layouts.vec2(vm, pivot)?;
        let b = match border {
            Some(v) => e.layouts.vec4(vm, v)?.to_array().to_vec(),
            None => vec![0.0; 4],
        };
        let mut f = Fields::default();
        f.0.push(("m_Rect".into(), managed::Value::Floats(r.to_vec())));
        f.0.push(("m_Pivot".into(), managed::Value::Floats(vec![p.x, p.y])));
        f.0.push(("m_Border".into(), managed::Value::Floats(b)));
        f.0.push(("m_PixelsToUnits".into(), managed::Value::Float(f64::from(ppu))));
        let mut rd = Fields::default();
        rd.0.push(("textureRect".into(), managed::Value::Floats(r.to_vec())));
        rd.0.push(("textureRectOffset".into(), managed::Value::Floats(vec![0.0, 0.0])));
        rd.0.push((
            "texture".into(),
            managed::Value::PPtr(crate::PPtr { file_id: props::INSTANCE_FILE, path_id: tex.map_or(0, i64::from) }),
        ));
        f.0.push(("m_RD".into(), managed::Value::Struct(rd)));
        if shape {
            sprite_shapes::request_fallback(&mut f);
        }
        let ty = e.managed_type(vm, "UnityEngine.Sprite")?;
        let obj = vm.new_object(&ty)?;
        let id = new_asset(e, vm, obj, CLASS_SPRITE, "", f)?;
        let _ = id;
        Ok(Some(Value::Object(obj)))
    };
    // 2017.4: INTERNAL_CALL_Create(texture, ref rect, ref pivot, ppu, extrude, meshType, ref border, generateFallbackPhysicsShape)
    on(vm, e, SP, &["INTERNAL_CALL_Create"], 8, true, move |e, vm, a| create_sprite(e, vm, &a[0], &a[1], &a[2], f32_arg(&a[3])?, Some(&a[6]), bool_arg(&a[7])?));
    on(vm, e, SP, &["CreateSprite_Injected"], 8, true, move |e, vm, a| create_sprite(e, vm, &a[0], &a[1], &a[2], f32_arg(&a[3])?, Some(&a[6]), bool_arg(&a[7])?));
    // Since 2022.1 the last operand is the array of secondary textures.
    on(vm, e, SP, &["CreateSprite_Injected", "CreateSpriteInternal_Injected"], 9, true, move |e, vm, a| {
        let made = create_sprite(e, vm, &a[0], &a[1], &a[2], f32_arg(&a[3])?, Some(&a[6]), bool_arg(&a[7])?)?;
        if let Some(sprite) = made.as_ref().filter(|_| !a[8].is_null()) {
            let mut rows = Vec::new();
            for row in vm.array_values(&a[8])? {
                let (name, texture) = (super::extras::get_field(vm, &row, "name")?, super::extras::get_field(vm, &row, "texture")?);
                let name = if name.is_null() { String::new() } else { text(vm, &name)? };
                let id = e.world()?.try_id(&texture).map_or(0, i64::from);
                rows.push(managed::Value::Struct(Fields(vec![
                    ("texture".into(), managed::Value::PPtr(crate::PPtr { file_id: props::INSTANCE_FILE, path_id: id })),
                    ("name".into(), managed::Value::String(name)),
                ])));
            }
            let id = e.world()?.id(sprite)?;
            props::update_fields(e, id, |f| props::set_field(f, "m_RD.secondaryTextures", managed::Value::Array(rows)))?;
        }
        Ok(made)
    });
    secondary_textures(vm, e);
    on(vm, e, SP, &["CreateSprite_Injected", "CreateSpriteWithoutTextureScripting_Injected"], 7, true, move |e, vm, a| create_sprite(e, vm, &a[0], &a[1], &a[2], f32_arg(&a[3])?, None, false));
    sprite_create::install(vm, e, move |e, vm, a| {
        create_sprite(e, vm, &a[3], &a[0], &a[1], f32_arg(&a[2])?, None, false)
    });

    const DU: &str = "UnityEngine.Sprites.DataUtility";
    // 2017: static DataUtility calls; 2018+: Sprite instance calls.
    for (owner, names, which) in [
        (DU, &["INTERNAL_CALL_GetInnerUV", "GetInnerUV_Injected"][..], 0u8),
        (DU, &["INTERNAL_CALL_GetOuterUV", "GetOuterUV_Injected"], 1),
        (DU, &["INTERNAL_CALL_GetPadding", "GetPadding_Injected"], 2),
        (SP, &["GetInnerUVs_Injected"], 0),
        (SP, &["GetOuterUVs_Injected"], 1),
        (SP, &["GetPadding_Injected"], 2),
    ] {
        on(vm, e, owner, names, if owner == DU { 2 } else { 1 }, owner == DU, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let s = sprite(e, vm, id)?;
            let v = match which {
                0 => sprite_uv(e, &s, true)?,
                1 => sprite_uv(e, &s, false)?,
                _ => Vec4::new(
                    s.texture_offset.x,
                    s.texture_offset.y,
                    s.rect[2] - s.texture_rect[2] - s.texture_offset.x,
                    s.rect[3] - s.texture_rect[3] - s.texture_offset.y,
                ),
            };
            e.layouts.put_vec4(vm, &a[1], v)?;
            Ok(None)
        });
    }
    on(vm, e, DU, &["Internal_GetMinSize", "GetMinSize_Injected"], 2, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let s = sprite(e, vm, id)?;
        e.layouts.put_vec2(vm, &a[1], Vec2::new(s.border.x + s.border.z, s.border.y + s.border.w))?;
        Ok(None)
    });

    const TA: &str = "UnityEngine.TextAsset";
    on(vm, e, TA, &["get_bytes", "GetPreviewBytes"], 0, false, |e, vm, a| {
        let b = script_bytes(&*e.world()?, &a[0])?.to_vec();
        Ok(Some(Value::Object(vm.new_byte_array(b)?)))
    });
    on(vm, e, TA, &["get_text"], 0, false, |e, vm, a| {
        let w = e.world()?;
        let b = script_bytes(&w, &a[0])?;
        let b = b.strip_prefix(&[0xef, 0xbb, 0xbf][..]).unwrap_or(b);
        e.string(vm, &String::from_utf8_lossy(b))
    });
    on(vm, e, TA, &["get_dataSize"], 0, false, |e, _, a| Ok(Some(Value::I64(script_bytes(&*e.world()?, &a[0])?.len() as i64))));
    on(vm, e, TA, &["Internal_CreateInstance"], 2, true, |e, vm, a| {
        let t = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        let mut f = Fields::default();
        f.0.push(("m_Script".into(), managed::Value::String(t)));
        new_asset(e, vm, a[0].as_object()?, 49, "", f)?;
        Ok(None)
    });
    // Presentation-only operations of off-screen rendering paths.
    const GR: &str = "UnityEngine.Graphics";
    for (name, arity) in [
        ("Blit", 2), ("Blit", 3), ("Blit2", 2), ("Blit3", 3), ("Blit4_Injected", 4), ("Blit5_Injected", 4),
        ("INTERNAL_CALL_Blit", 2), ("INTERNAL_CALL_Internal_BlitMaterial", 5), ("Internal_BlitMaterial5", 5), ("Internal_BlitMaterial6", 6),
        ("Internal_BlitMultiTap", 4), ("Internal_BlitMultiTap4", 4), ("Internal_BlitMultiTap5", 5), ("ClearRandomWriteTargets", 0),
        ("Internal_SetNullRT", 0), ("ExecuteCommandBuffer", 1),
    ] {
        on(vm, e, GR, &[name], arity, true, |_, _, _| Ok(None));
    }
    const RT: &str = "UnityEngine.RenderTexture";
    on(vm, e, RT, &["get_active", "GetActive"], 0, true, |_, _, _| Ok(Some(Value::Null)));
    on(vm, e, RT, &["set_active", "SetActive"], 1, true, |_, _, _| Ok(None));
    let _ = (bool_arg, ObjectData::String(Vec::new()));
    // Registered last: refines the fixed pass/tag/global answers above.
    introspection::install(vm, e);
}

/// Decodes a PNG/JPEG file into texture `id` (`ImageConversion.LoadImage`):
/// false for other formats or a compressed target.
pub(crate) fn load_image_into(e: &Engine, id: i32, bytes: &[u8], readable: bool) -> R<bool> {
    // All three Windows players request RGB24 for JPEG and ARGB32 for PNG.
    let format = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        5
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        3
    } else {
        return Ok(false);
    };
    let previous_format = props::get_num(e, id, "m_TextureFormat", 4.)? as i32;
    if matches!(previous_format, 10 | 12) {
        // The host currently has a BC decoder but no runtime DXT compressor.
        return Ok(false);
    }
    let Ok(img) = crysirror_image::decode_standard(&bytes) else { return Ok(false) };
    let has_mips=mips::count(e,id)?>1;
    let mut g = e.gfx()?;
    let revision = g.revision();
    g.texture_updated(id);
    g.texture_edits.remove(&id);
    g.mip_chains.remove(&id);
    g.textures.insert(id, Pixels { width: img.width, height: img.height, rgba: img.rgba.into(), revision });
    drop(g);
    props::update_fields(e, id, |f| {
        f.0.retain(|(n,_)|n!="image data" && n!="m_StreamData");
        props::set_field(f, "m_IsReadable", managed::Value::Bool(readable));
        props::set_field(f, "m_TextureFormat", managed::Value::Int(format));
        props::set_field(f, "m_Width", managed::Value::Int(i64::from(img.width)));
        props::set_field(f, "m_Height", managed::Value::Int(i64::from(img.height)));
    })?;
    mips::set_count(e,id,img.width as i32,img.height as i32,-1,has_mips)?;
    if has_mips {
        let mut g=e.gfx()?;
        let base=g.textures.get(&id).cloned();
        g.mip_chains.entry(id).or_default().base=base;
    }
    Ok(true)
}

/// A new Texture2D holding a decoded PNG/JPEG file, or null.
pub(crate) fn texture_from_image(e: &Engine, vm: &mut Runtime, bytes: &[u8], readable: bool) -> R<Value> {
    let ty = e.managed_type(vm, if e.unity_version.starts_with("1.2.") {
        "UnityEngine.FileTexture"
    } else {
        "UnityEngine.Texture2D"
    })?;
    let obj = vm.new_object(&ty)?;
    let _root = vm.root(obj)?;
    let mut f = Fields::default();
    for (k, v) in [("m_Width", 2), ("m_Height", 2), ("m_TextureFormat", 4), ("m_MipCount", 1)] {
        props::set_field(&mut f, k, managed::Value::Int(v));
    }
    props::set_field(&mut f, "m_IsReadable", managed::Value::Bool(true));
    let id = new_asset(e, vm, obj, 28, "", f)?;
    Ok(if load_image_into(e, id, bytes, readable)? { Value::Object(obj) } else { Value::Null })
}

pub(super) fn raw_quad(e: &Engine, vm: &mut Runtime, this: &Value, what: u8) -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let s = sprite(e, vm, id)?;
        let (custom, tris) = props::with_fields(e, id, |f, _| {
            let v = props::floats(props::field(f, "crysirror:geometry"), 0).map(|v| v.chunks_exact(2).map(|c| Vec2::new(c[0], c[1])).collect::<Vec<_>>());
            let t = match props::field(f, "crysirror:triangles") { Some(managed::Value::Array(t)) => t.iter().filter_map(|i| props::num(Some(i)).map(|n| n as i32)).collect::<Vec<_>>(), _ => Vec::new() };
            (v, t)
        })?;
        if let Some(custom) = custom {
            let values = match what {
                2 => {
                    let ty = vm.builtin("System.UInt16");
                    return Ok(Some(Value::Object(vm.new_array(ty, tris.into_iter().map(Value::I32).collect())?)));
                }
                0 => custom.iter().map(|p| e.layouts.new_vec2(vm, Vec2::new(p.x - s.pivot.x * s.rect[2], p.y - s.pivot.y * s.rect[3]) / s.ppu)).collect::<R<Vec<_>>>()?,
                _ => {
                    let uv = sprite_uv(e, &s, false)?;
                    custom.iter().map(|p| e.layouts.new_vec2(vm, Vec2::new(uv.x + (uv.z - uv.x) * p.x / s.rect[2].max(1e-6), uv.y + (uv.w - uv.y) * p.y / s.rect[3].max(1e-6)))).collect::<R<Vec<_>>>()?
                }
            };
            let ty = e.layouts.get(vm, "UnityEngine.Vector2")?.ty;
            return Ok(Some(Value::Object(vm.new_array(ty, values)?)));
        }
        if what == 2 {
            let ty = vm.builtin("System.UInt16");
            let v = [0, 1, 2, 2, 3, 0].into_iter().map(Value::I32).collect();
            return Ok(Some(Value::Object(vm.new_array(ty, v)?)));
        }
        let pts: Vec<Vec2> = if what == 0 {
            let (w, h) = (s.rect[2] / s.ppu, s.rect[3] / s.ppu);
            let o = Vec2::new(-s.pivot.x * w, -s.pivot.y * h);
            vec![o, o + Vec2::new(0.0, h), o + Vec2::new(w, h), o + Vec2::new(w, 0.0)]
        } else {
            let uv = sprite_uv(e, &s, false)?;
            vec![Vec2::new(uv.x, uv.y), Vec2::new(uv.x, uv.w), Vec2::new(uv.z, uv.w), Vec2::new(uv.z, uv.y)]
        };
        let mut values = Vec::new();
        for p in pts {
            values.push(e.layouts.new_vec2(vm, p)?);
        }
        let ty = e.layouts.get(vm, "UnityEngine.Vector2")?.ty;
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    }
