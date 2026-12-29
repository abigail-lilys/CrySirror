// SPDX-License-Identifier: MPL-2.0
//! CustomRenderTexture: a RenderTexture (class 86) with serialized-style
//! update/initialization state. `Initialize` with the texture-and-colour
//! source fills the pixels with the initialization texture tinted by the
//! colour (or the colour alone); material initialization and `Update`
//! passes are shader programs, which are not executed — the contents are
//! kept and the shader is reported once, as for `Graphics.Blit`. Update
//! zones are kept for scripts.
use super::{on, props};
use crate::native::{Engine, R, Shared, host};
use crysirror_dotnet::clr::{Runtime, Value};
use props::P;
use std::collections::HashMap;
use std::sync::Mutex;

const CRT: &str = "UnityEngine.CustomRenderTexture";

/// Update zones by texture (plain value structs).
static ZONES: Mutex<Option<HashMap<i32, Vec<Value>>>> = Mutex::new(None);

fn zones<T>(f: impl FnOnce(&mut HashMap<i32, Vec<Value>>) -> T) -> R<T> {
    let mut g = ZONES.lock().map_err(|_| host("CustomRenderTexture zones lock"))?;
    Ok(f(g.get_or_insert_with(HashMap::new)))
}

fn register(e: &Engine, vm: &mut Runtime, this: &Value) -> R<i32> {
    if let Some(id) = e.world()?.try_id(this) {
        return Ok(id);
    }
    let mut fields = super::rendertexture::defaults(256, 256);
    fields.0.extend([
        ("m_InitColor".into(), crate::managed::Value::Floats(vec![1.0; 4])),
        ("m_CubemapFaceMask".into(), crate::managed::Value::Int(i64::from(u32::MAX as i32))),
    ]);
    super::material::new_asset(e, vm, this.as_object()?, super::rendertexture::CLASS_CUSTOM_RENDER_TEXTURE, "", fields)
}

/// `Initialize`: texture-and-colour fills the target; a material source is
/// a shader pass (reported).
fn initialize(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    super::rendertexture::ensure_pixels(e, id)?;
    let source = props::get_num(e, id, "m_InitSource", 0.0)? as i32;
    let color = props::get_floats(e, id, "m_InitColor", &[1.0; 4])?;
    let color = [color[0], color[1], color[2], color[3]];
    if source == 1 {
        let material = props::object_id(e, vm, id, "m_InitMaterial")?;
        super::graphics::note_shader(e, material);
        return Ok(());
    }
    match props::object_id(e, vm, id, "m_InitTexture")? {
        Some(texture) => {
            super::graphics::blit(e, Some(texture), Some(id), glam::Vec2::ONE, glam::Vec2::ZERO)?;
            let mut g = e.gfx()?;
            let revision = g.revision();
            if let Some(p) = g.textures.get_mut(&id) {
                for texel in std::sync::Arc::make_mut(&mut p.rgba).chunks_exact_mut(4) {
                    for (c, k) in texel.iter_mut().zip(color) {
                        *c = (f32::from(*c) * k.clamp(0.0, 1.0)).round() as u8;
                    }
                }
                p.revision = revision;
            }
        }
        None => super::rendertexture::clear_color(e, id, color)?,
    }
    Ok(())
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, CRT, &["Internal_CreateCustomRenderTexture"], 1, true, |e, vm, a| {
        register(e, vm, &a[0])?;
        Ok(None)
    });
    // 2017.4: (rt, readWrite).
    on(vm, e, CRT, &["Internal_CreateCustomRenderTexture"], 2, true, |e, vm, a| {
        register(e, vm, &a[0])?;
        Ok(None)
    });
    props::table(vm, e, CRT, &[
        ("material", "m_Material", P::Object),
        ("initializationMaterial", "m_InitMaterial", P::Object),
        ("initializationTexture", "m_InitTexture", P::Object),
        ("initializationSource", "m_InitSource", P::Int(0)),
        ("initializationColor", "m_InitColor", P::Color([1.0; 4])),
        ("updateMode", "m_UpdateMode", P::Int(0)),
        ("initializationMode", "m_InitializationMode", P::Int(0)),
        ("updateZoneSpace", "m_UpdateZoneSpace", P::Int(0)),
        ("shaderPass", "m_ShaderPass", P::Int(0)),
        ("cubemapFaceMask", "m_CubemapFaceMask", P::Int(-1)),
        ("updatePeriod", "m_UpdatePeriod", P::Float(0.0)),
        ("doubleBuffered", "m_DoubleBuffered", P::Bool(false)),
        ("wrapUpdateZones", "m_WrapUpdateZones", P::Bool(false)),
    ]);
    on(vm, e, CRT, &["Initialize", "TriggerInitialization"], 0, false, |e, vm, a| {
        let id = register(e, vm, &a[0])?;
        initialize(e, vm, id)?;
        Ok(None)
    });
    on(vm, e, CRT, &["Update", "TriggerUpdate"], 1, false, |e, vm, a| {
        let id = register(e, vm, &a[0])?;
        super::rendertexture::ensure_pixels(e, id)?;
        if a[1].as_i32()? > 0 {
            let material = props::object_id(e, vm, id, "m_Material")?;
            super::graphics::note_shader(e, material);
        }
        Ok(None)
    });
    // Updates never run, so both halves of a double buffer stay the same.
    on(vm, e, CRT, &["EnsureDoubleBufferConsistency"], 0, false, |_, _, _| Ok(None));
    on(vm, e, CRT, &["GetDoubleBufferRenderTexture"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let doubled = props::get_num(e, id, "m_DoubleBuffered", 0.0)? != 0.0;
        Ok(Some(if doubled { a[0].clone() } else { Value::Null }))
    });
    on(vm, e, "UnityEngine.CustomRenderTextureManager", &["GetAllCustomRenderTextures"], 1, true, |e, vm, a| {
        let all = {
            let w = e.world()?;
            let class = super::rendertexture::CLASS_CUSTOM_RENDER_TEXTURE;
            let mut ids: Vec<i32> = w.objects.iter().filter(|(_, o)| o.class == class).map(|(id, _)| *id).collect();
            ids.sort_unstable();
            ids.into_iter().map(|id| w.wrapper(id)).collect::<R<Vec<_>>>()?
        };
        vm.list_assign(a[0].as_object()?, all)?;
        Ok(None)
    });
    on(vm, e, CRT, &["ClearUpdateZones"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        zones(|z| z.remove(&id))?;
        Ok(None)
    });
    on(vm, e, CRT, &["SetUpdateZonesInternal"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        zones(|z| z.insert(id, items))?;
        Ok(None)
    });
    on(vm, e, CRT, &["GetUpdateZonesInternal"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let items = zones(|z| z.get(&id).cloned().unwrap_or_default())?;
        vm.list_assign(a[1].as_object()?, items)?;
        Ok(None)
    });
}
