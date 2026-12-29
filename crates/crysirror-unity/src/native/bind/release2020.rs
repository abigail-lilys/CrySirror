// SPDX-License-Identifier: MPL-2.0
//! Engine calls which 2020.1 to 2022.3 added to classes whose older calls
//! live elsewhere: Renderer bounds, Material and Shader queries, device
//! limits, GameObject component indices, texture mip layout and format
//! traits of TextureFormat values.
use super::{Engine, R, Shared, core, format_utility, graphics_format, material, mesh, on, props, renderer};
use crate::managed::Value as Field;
use crate::native::{
    host,
    math::{bool_arg, boolean, put},
    text,
};
use crysirror_dotnet::clr::{Runtime, Value, metadata::TypeSig};

const RENDERER: &str = "UnityEngine.Renderer";
const MATERIAL: &str = "UnityEngine.Material";
const BLOCK: &str = "UnityEngine.MaterialPropertyBlock";
const SHADER: &str = "UnityEngine.Shader";
const INFO: &str = "UnityEngine.SystemInfo";
const OBJECT: &str = "UnityEngine.GameObject";
const TEXTURE: &str = "UnityEngine.Texture";
const TEXTURE_2D: &str = "UnityEngine.Texture2D";
const FORMAT: &str = "UnityEngine.Experimental.Rendering.GraphicsFormatUtility";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if super::generated_wrappers::release(&e.unity_version) < 2019 {
        return;
    }
    renderers(vm, e);
    materials(vm, e);
    shaders(vm, e);
    device(vm, e);
    objects(vm, e);
    textures(vm, e);
    formats(vm, e);
}

fn renderers(vm: &mut Runtime, e: &Shared) {
    on(vm, e, RENDERER, &["get_localBounds_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (center, extents) = renderer::local_bounds(e, vm, id)?;
        let v = mesh::bounds_value(e, vm, center, extents)?;
        put(vm, &a[1], v)?;
        Ok(None)
    });
    for (name, world) in [("set_bounds_Injected", true), ("set_localBounds_Injected", false)] {
        on(vm, e, RENDERER, &[name], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let v = crate::native::math::deref(vm, &a[1])?;
            let bounds = mesh::read_bounds(e, vm, &v)?;
            renderer::override_bounds(e, id, world, Some(bounds))?;
            Ok(None)
        });
    }
    for (name, world) in [("ResetBounds", true), ("ResetLocalBounds", false)] {
        on(vm, e, RENDERER, &[name], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            renderer::override_bounds(e, id, world, None)?;
            Ok(None)
        });
    }
    on(vm, e, RENDERER, &["GetIsStaticShadowCaster"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(props::get_num(e, id, "m_StaticShadowCaster", 0.0)? != 0.0))
    });
    on(vm, e, RENDERER, &["SetIsStaticShadowCaster"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let value = i64::from(bool_arg(&a[1])?);
        props::update_fields(e, id, |f| props::set_field(f, "m_StaticShadowCaster", Field::Int(value)))?;
        Ok(None)
    });
    // The list form passes its backing array and the used length.
    if let Some(set) = super::generated_wrappers::shared(vm, e, RENDERER, "SetMaterialArray", 1, false) {
        on(vm, e, RENDERER, &["SetMaterialArray"], 2, false, move |e, vm, a| {
            let mut items = vm.array_values(&a[1])?;
            items.truncate(usize::try_from(a[2].as_i32()?).map_err(|_| host("negative material count"))?);
            let ty = e.managed_type(vm, MATERIAL)?;
            let array = Value::Object(vm.new_array(ty, items)?);
            set(vm, &[a[0].clone(), array])
        });
    }
}

fn materials(vm: &mut Runtime, e: &Shared) {
    on(vm, e, MATERIAL, &["CopyMatchingPropertiesFromMaterial"], 1, false, |e, vm, a| {
        let (to, from) = { let w = e.world()?; (w.id(&a[0])?, w.id(&a[1])?) };
        let source = material::material(e, vm, from)?;
        let target = material::material(e, vm, to)?;
        let mut names = Vec::new();
        for name in source.floats.keys().chain(source.colors.keys()).chain(source.textures.keys()) {
            if material::declared_property(e, &target, name)?.is_some() {
                names.push(name.clone());
            }
        }
        drop(target);
        material::update_material(e, vm, to, |m| {
            for name in names {
                if let Some(v) = source.floats.get(&name) {
                    m.floats.insert(name.clone(), *v);
                }
                if let Some(v) = source.colors.get(&name) {
                    m.colors.insert(name.clone(), *v);
                }
                if let Some(v) = source.textures.get(&name) {
                    m.textures.insert(name, v.clone());
                }
            }
            m.keywords = source.keywords.clone();
        })?;
        Ok(None)
    });
    on(vm, e, MATERIAL, &["HasMatrixImpl"], 1, false, |e, vm, a| {
        let name = e.gfx()?.property_name(a[1].as_i32()?);
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(material::material(e, vm, id)?.matrices.contains_key(&name)))
    });
    // MaterialPropertyType: Float 0, Int 1, Vector 2, Matrix 3, Texture 4.
    on(vm, e, MATERIAL, &["GetPropertyNamesImpl"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = material::material(e, vm, id)?;
        let mut names: Vec<String> = match a[1].as_i32()? {
            kind @ (0 | 1) => {
                let mut out = Vec::new();
                for name in m.floats.keys() {
                    let integer = material::declared_property(e, &m, name)?.is_some_and(|(ty, _)| ty == 5);
                    if integer == (kind == 1) {
                        out.push(name.clone());
                    }
                }
                out
            }
            2 => m.colors.keys().cloned().collect(),
            3 => m.matrices.keys().cloned().collect(),
            4 => m.textures.keys().cloned().collect(),
            kind => return Err(host(format!("Material property names of type {kind} are not tracked"))),
        };
        names.sort_unstable();
        Ok(Some(crate::player_bindings::string_array(vm, names.into_iter())?))
    });
    // GraphicsBuffer operands carry the same native pointer as ComputeBuffer.
    for (owner, is_static) in [(MATERIAL, false), (BLOCK, false), (SHADER, true)] {
        let prefix = if is_static { "SetGlobal" } else { "Set" };
        for (new, known, arity) in [
            (format!("{prefix}GraphicsBufferImpl"), format!("{prefix}BufferImpl"), 2),
            (format!("{prefix}ConstantGraphicsBufferImpl"), format!("{prefix}ConstantBufferImpl"), 4),
        ] {
            if let Some(set) = super::generated_wrappers::shared(vm, e, owner, &known, arity, is_static) {
                on(vm, e, owner, &[&new], arity, is_static, move |_, vm, a| set(vm, a));
            }
        }
    }
    on(vm, e, BLOCK, &["SetIntImpl"], 2, false, |e, vm, a| {
        let name = e.gfx()?.property_name(a[1].as_i32()?);
        let value = a[2].as_i32()? as f32;
        let (p, mut data) = renderer::block(e, vm, &a[0])?;
        data.floats.insert(name, value);
        renderer::store_block(e, p, data)?;
        Ok(None)
    });
    on(vm, e, BLOCK, &["GetIntImpl"], 1, false, |e, vm, a| {
        let name = e.gfx()?.property_name(a[1].as_i32()?);
        let (_, data) = renderer::block(e, vm, &a[0])?;
        Ok(Some(Value::I32(data.floats.get(&name).copied().unwrap_or(0.0) as i32)))
    });
    on(vm, e, BLOCK, &["HasIntImpl"], 1, false, |e, vm, a| {
        let name = e.gfx()?.property_name(a[1].as_i32()?);
        let (_, data) = renderer::block(e, vm, &a[0])?;
        Ok(boolean(data.floats.contains_key(&name)))
    });
    on(vm, e, BLOCK, &["HasBufferImpl"], 1, false, |e, vm, a| {
        let (_, data) = renderer::block(e, vm, &a[0])?;
        Ok(boolean(data.compute_buffers.get(&a[1].as_i32()?).is_some_and(|b| *b != 0)))
    });
}

fn shaders(vm: &mut Runtime, e: &Shared) {
    fn info(e: &Engine, v: &Value) -> R<std::sync::Arc<crate::shader::ShaderInfo>> {
        let id = e.world()?.id(v)?;
        material::shader_info(e, id)
    }
    fn sub_shader<'a>(s: &'a crate::shader::ShaderInfo, index: &Value) -> R<&'a crate::shader::SubShader> {
        let i = index.as_i32()?;
        usize::try_from(i).ok().and_then(|i| s.sub_shaders.get(i)).ok_or_else(|| host(format!("sub-shader index {i} out of range")))
    }
    on(vm, e, SHADER, &["get_subshaderCount"], 0, false, |e, _, a| Ok(Some(Value::I32(info(e, &a[0])?.sub_shaders.len() as i32))));
    on(vm, e, SHADER, &["GetPassCountInSubshader"], 1, false, |e, _, a| {
        let s = info(e, &a[0])?;
        Ok(Some(Value::I32(sub_shader(&s, &a[1])?.passes.len() as i32)))
    });
    // Serialized tag keys are upper-case.
    on(vm, e, SHADER, &["Internal_FindSubshaderTagValue"], 2, false, |e, _, a| {
        let s = info(e, &a[0])?;
        let tag = material::render_type_tag(a[2].as_i32()?)?.to_ascii_uppercase();
        let value = sub_shader(&s, &a[1])?.tags.get(&tag).cloned();
        Ok(Some(Value::I32(value.map_or(Ok(0), |v| material::tag_id(&v))?)))
    });
    on(vm, e, SHADER, &["Internal_FindPassTagValueInSubShader"], 3, false, |e, _, a| {
        let s = info(e, &a[0])?;
        let tag = material::render_type_tag(a[3].as_i32()?)?.to_ascii_uppercase();
        let i = a[2].as_i32()?;
        let pass = usize::try_from(i).ok().and_then(|i| sub_shader(&s, &a[1]).map(|s| s.passes.get(i)).transpose()).transpose()?.ok_or_else(|| host(format!("shader pass index {i} out of range")))?;
        let value = pass.tags.get(&tag).or_else(|| pass.state.tags.get(&tag)).cloned();
        Ok(Some(Value::I32(value.map_or(Ok(0), |v| material::tag_id(&v))?)))
    });
    on(vm, e, SHADER, &["GetPropertyDefaultIntValue"], 2, true, |e, _, a| {
        let s = info(e, &a[0])?;
        let i = a[1].as_i32()?;
        let p = usize::try_from(i).ok().and_then(|i| s.properties.get(i)).ok_or_else(|| host(format!("shader property index {i} out of range")))?;
        Ok(Some(Value::I32(p.default[0] as i32)))
    });
    on(vm, e, SHADER, &["FindTextureStackImpl"], 4, true, |e, vm, a| {
        let shader = info(e, &a[0])?;
        let found = shader.texture_stack(a[1].as_i32()?);
        let (name, layer) = found.unwrap_or(("", 0));
        let output = Value::Object(vm.string(name)?);
        put(vm, &a[2], output)?;
        put(vm, &a[3], Value::I32(layer))?;
        Ok(boolean(found.is_some()))
    });
    // Streamed shader chunks: this player always keeps whole programs.
    on(vm, e, SHADER, &["get_maximumChunksOverride"], 0, true, |e, _, _| Ok(Some(Value::I32(e.gfx()?.shader_chunks_override))));
    on(vm, e, SHADER, &["set_maximumChunksOverride"], 1, true, |e, _, a| {
        e.gfx()?.shader_chunks_override = a[0].as_i32()?;
        Ok(None)
    });
}

fn device(vm: &mut Runtime, e: &Shared) {
    for (name, value) in [
        ("GetMaxAnisotropyLevel", 16),
        ("GetMaxTexture3DSize", 2048),
        ("GetMaxTextureArraySlices", 2048),
        ("MaxConstantBufferSize", 65536),
        // No compute kernels run.
        ("GetComputeSubGroupSize", 0),
    ] {
        on(vm, e, INFO, &[name], 0, true, move |_, _, _| Ok(Some(Value::I32(value))));
    }
    on(vm, e, INFO, &["MaxGraphicsBufferSize"], 0, true, |_, _, _| Ok(Some(Value::I64(i64::from(i32::MAX)))));
    for (name, value) in [
        ("SupportsAnisotropicFilter", true),
        ("SupportsIndirectArgumentsBuffer", true),
        ("SupportsCompressed3DTextures", false),
        ("SupportsMultisampled2DArrayTextures", false),
        ("SupportsStoreAndResolveAction", false),
    ] {
        on(vm, e, INFO, &[name], 0, true, move |_, _, _| Ok(boolean(value)));
    }
    on(vm, e, INFO, &["SupportsRandomWriteOnRenderTextureFormatNative"], 1, true, |_, _, _| Ok(boolean(false)));
    // Offscreen targets hold one sample per pixel.
    on(vm, e, INFO, &["GetRenderTextureSupportedMSAASampleCount_Injected"], 1, true, |_, _, _| Ok(Some(Value::I32(1))));
}

fn objects(vm: &mut Runtime, e: &Shared) {
    fn components(e: &Engine, v: &Value) -> R<Vec<i32>> {
        let w = e.world()?;
        Ok(w.go(w.id(v)?)?.components.clone())
    }
    on(vm, e, OBJECT, &["GetComponentCount"], 0, false, |e, _, a| Ok(Some(Value::I32(components(e, &a[0])?.len() as i32))));
    on(vm, e, OBJECT, &["QueryComponentAtIndex"], 1, false, |e, _, a| {
        let all = components(e, &a[0])?;
        let found = usize::try_from(a[1].as_i32()?).ok().and_then(|i| all.get(i)).copied();
        Ok(Some(e.world()?.wrapper_opt(found)))
    });
    on(vm, e, OBJECT, &["GetComponentIndex"], 1, false, |e, _, a| {
        let all = components(e, &a[0])?;
        let id = e.world()?.id(&a[1])?;
        Ok(Some(Value::I32(all.iter().position(|c| *c == id).map_or(-1, |i| i as i32))))
    });
    on(vm, e, OBJECT, &["GetComponentByNameWithCase"], 2, false, |e, vm, a| {
        let name = text(vm, &a[1])?;
        let exact = bool_arg(&a[2])?;
        let same = |n: &str| if exact { n == name } else { n.eq_ignore_ascii_case(&name) };
        for id in components(e, &a[0])? {
            let ty = e.world()?.obj(id)?.ty.clone();
            let full = vm.type_name(&ty)?;
            if same(&full) || full.rsplit('.').next().is_some_and(same) {
                return Ok(Some(e.world()?.wrapper_opt(Some(id))));
            }
        }
        Ok(Some(Value::Null))
    });
    on(vm, e, OBJECT, &["GetScene_Injected"], 2, true, |e, vm, a| {
        let id = a[0].as_i32()?;
        let scene = e.world()?.go(id).map(|g| g.scene)?;
        let v = core::scene_value(e, vm, scene)?;
        put(vm, &a[1], v)?;
        Ok(None)
    });
    on(vm, e, OBJECT, &["SetGameObjectsActive"], 3, true, |e, vm, a| {
        let count = usize::try_from(a[1].as_i32()?).ok().filter(|n| *n <= crate::MAX_OBJECTS).ok_or_else(|| host("GameObject count out of range"))?;
        let active = bool_arg(&a[2])?;
        if count == 0 {
            return Ok(None);
        }
        let ids = vm.read_native(a[0].as_native_int()? as usize, count * 4)?;
        for id in ids.chunks_exact(4) {
            core::set_active(e, vm, i32::from_le_bytes([id[0], id[1], id[2], id[3]]), active)?;
        }
        Ok(None)
    });
}

fn textures(vm: &mut Runtime, e: &Shared) {
    fn field(e: &Engine, id: i32, name: &str) -> R<Option<i64>> {
        Ok(material::asset_fields(e, id)?.0.int(name))
    }
    on(vm, e, TEXTURE_2D, &["get_ignoreMipmapLimit"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(field(e, id, "m_IgnoreMipmapLimit")?.or(field(e, id, "m_IgnoreMasterTextureLimit")?).unwrap_or(0) != 0))
    });
    on(vm, e, TEXTURE_2D, &["set_ignoreMipmapLimit"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let value = i64::from(bool_arg(&a[1])?);
        props::update_fields(e, id, |f| props::set_field(f, "m_IgnoreMipmapLimit", Field::Int(value)))?;
        Ok(None)
    });
    on(vm, e, TEXTURE_2D, &["get_mipmapLimitGroup"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = material::asset_fields(e, id)?.0.string("m_MipmapLimitGroupName").unwrap_or("").to_owned();
        e.string(vm, &name)
    });
    // Every mip is resident, and none belongs to a virtual texture.
    on(vm, e, TEXTURE_2D, &["get_activeMipmapLimit"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, TEXTURE_2D, &["get_vtOnly"], 0, false, |_, _, _| Ok(boolean(false)));
    // TextureColorSpace: Linear 0, sRGB 1.
    on(vm, e, TEXTURE, &["Internal_GetStoredColorSpace"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(i32::from(field(e, id, "m_ColorSpace")?.unwrap_or(1) != 0))))
    });
    // The result widened from Int32 to UInt64 within the 2020.3 and 2021 lines.
    for name in ["GetPixelDataSize", "GetPixelDataOffset"] {
        let Some(wide) = wide_result(vm, TEXTURE, name, 2) else { continue };
        on(vm, e, TEXTURE, &[name], 2, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            index(&a[2])?;
            let mip = index(&a[1])?;
            let format = format_utility::texture_format_of(e, id)?;
            let (width, height) = material::texture_size(e, id)?;
            let f = material::asset_fields(e, id)?.0;
            let volume = f.int("m_TextureDimension") == Some(3) || e.world()?.obj(id)?.class == material::volume::CLASS;
            let depth = f.int("m_Depth").filter(|_| volume).unwrap_or(1);
            let level = |mip: u32| format_utility::mip_size(format, (width as u32 >> mip).max(1), (height as u32 >> mip).max(1), (depth as u32 >> mip).max(1));
            let mips = f.int("m_MipCount").unwrap_or(1).clamp(1, 32) as u32;
            // The offset at the mip count is the length of a whole chain,
            // which the callers multiply by their element.
            if mip > mips || (mip == mips && name == "GetPixelDataSize") {
                return Err(host(format!("mip level {mip} out of range")));
            }
            let size = if name == "GetPixelDataSize" {
                level(mip)?
            } else {
                (0..mip).try_fold(0u64, |n, m| level(m).map(|s| n + s))?
            };
            Ok(Some(if wide { Value::I64(size as i64) } else { Value::I32(i32::try_from(size).map_err(|_| host("texture data exceeds Int32"))?) }))
        });
    }
}

fn index(v: &Value) -> R<u32> {
    u32::try_from(v.as_i32()?).map_err(|_| host("negative texture level or element"))
}

/// Whether a native method returns 64 bits; `None` when it does not exist.
fn wide_result(vm: &Runtime, ty: &str, name: &str, arity: usize) -> Option<bool> {
    vm.assemblies().find_map(|(id, asm)| {
        let method = vm.find_method(id, ty, name, arity).ok()?;
        let ret = &asm.method(method.token).ok()?.signature.return_type;
        Some(matches!(ret, TypeSig::U8 | TypeSig::I8))
    })
}

fn formats(vm: &mut Runtime, e: &Shared) {
    let of = |a: &[Value]| -> R<format_utility::Traits> { format_utility::need(graphics_format::graphics(a[0].as_i32()?, false)?) };
    on(vm, e, FORMAT, &["HasAlphaChannel_Native_TextureFormat"], 1, true, move |_, _, a| Ok(boolean(of(a)?.alpha > 0)));
    on(vm, e, FORMAT, &["IsAlphaOnlyFormat_Native_TextureFormat"], 1, true, |_, _, a| Ok(boolean(a[0].as_i32()? == 1)));
    on(vm, e, FORMAT, &["IsCompressedFormat_Native_TextureFormat"], 1, true, move |_, _, a| Ok(boolean(crunch(a[0].as_i32()?) || of(a)?.compressed.is_some())));
    on(vm, e, FORMAT, &["IsHDRFormat_Native_TextureFormat"], 1, true, move |_, _, a| Ok(boolean(!crunch(a[0].as_i32()?) && of(a)?.float)));
    on(vm, e, FORMAT, &["IsCrunchFormat"], 1, true, |_, _, a| Ok(boolean(crunch(a[0].as_i32()?))));
    on(vm, e, FORMAT, &["IsHDRFormat"], 1, true, |_, _, a| Ok(boolean(format_utility::need(a[0].as_i32()?)?.float)));
    on(vm, e, FORMAT, &["IsDepthStencilFormat"], 1, true, |_, _, a| Ok(boolean(format_utility::depth_stencil_bits(a[0].as_i32()?) != (0, 0))));
    on(vm, e, FORMAT, &["GetDepthBits"], 1, true, |_, _, a| Ok(Some(Value::I32(format_utility::depth_stencil_bits(a[0].as_i32()?).0))));
    on(vm, e, FORMAT, &["GetDepthStencilFormatFromBitsLegacy_Native"], 1, true, |_, _, a| Ok(Some(Value::I32(super::rendertexture::legacy_depth_format(a[0].as_i32()?)))));
    // Textures are decoded on the CPU, whole or by region.
    on(vm, e, FORMAT, &["CanDecompressFormat"], 2, true, |_, _, a| Ok(boolean(format_utility::need(a[0].as_i32()?)?.compressed.is_some())));
    for (name, arity) in [("ComputeMipChainSize_Native_2D", 4usize), ("ComputeMipChainSize_Native_3D", 5)] {
        on(vm, e, FORMAT, &[name], arity, true, move |_, _, a| {
            let size = |i: usize| -> R<u32> { Ok(a[i].as_i32()?.max(1) as u32) };
            let depth = if arity == 5 { size(2)? } else { 1 };
            let (width, height, format) = (size(0)?, size(1)?, a[arity - 2].as_i32()?);
            let full = 32 - width.max(height).max(depth).leading_zeros();
            let mips = u32::try_from(a[arity - 1].as_i32()?).map_or(full, |n| n.min(full));
            let total = (0..mips).try_fold(0u64, |n, m| format_utility::mip_size(format, (width >> m).max(1), (height >> m).max(1), (depth >> m).max(1)).map(|s| n + s))?;
            Ok(Some(Value::I32(u32::try_from(total).map_err(|_| host("mip chain exceeds UInt32"))? as i32)))
        });
    }
}

/// DXT1Crunched, DXT5Crunched, ETC_RGB4Crunched and ETC2_RGBA8Crunched.
fn crunch(format: i32) -> bool {
    matches!(format, 28 | 29 | 64 | 65)
}
