// SPDX-License-Identifier: MPL-2.0
//! Canonical engine shader sources and assembly, independent of graphics devices.
pub mod glsl_filter;
pub mod glsl_program;
pub mod kzgpu;
pub mod native;
pub mod wgsl {include!(concat!(env!("OUT_DIR"),"/wgsl.rs"));}
#[derive(Clone)]
pub struct Module {pub name:String,pub source:String,pub files:Vec<String>,pub hardware_rt:bool}
fn assembled(name:&str,parts:&[&str])->Module {
 Module {name:name.into(),source:parts.iter().map(|name|file(name)).collect::<Vec<_>>().join("\n"),files:parts.iter().map(|s|s.to_string()).collect(),hardware_rt:false}
}
pub fn file(name:&str)->&'static str {wgsl::FILES.iter().find(|(n,_)|*n==name).unwrap_or_else(||panic!("unknown shader {name}")).1}
pub fn surface_common(hook:&str)->String {format!("{}\n{}\n{}\n{hook}\n{}",wgsl::PBR_COMMON,wgsl::MATERIAL,wgsl::SURFACE_ABI,wgsl::SURFACE_SAMPLE)}
pub fn material_modules(hook:&str)->[String;3] {
 let common=surface_common(hook);
 [format!("{common}\n{}",wgsl::PBR),format!("{common}\n{}",wgsl::PREPASS),format!("{}\n{}\n{hook}\n{}\n{}",wgsl::MATERIAL.replace("@group(1)","@group(2)"),wgsl::SURFACE_ABI,wgsl::SURFACE_SAMPLE,wgsl::SHADOW)]
}
/// The screen-space sun shadow mask program over the PBR color module's
/// group 0 (`fs_shadow_mask`, rows bottom first).
pub fn sun_shadow_mask()->String {format!("{}\n{}\n{}",surface_common(wgsl::SURFACE_PRESETS),wgsl::PBR,wgsl::SUN_SHADOW_MASK)}
/// Opt-in for a transparent programmable surface to read the same frame's
/// directional shadow maps at its actual 3D position. The normal opaque
/// screen mask is for the receiver behind the glass/particle, not this one.
pub const PROGRAM_SURFACE_SUN:&str="// crysirror programmable ABI: surface sun v1";
pub fn program_surface_sun()->String {
    fn span<'a>(s:&'a str,from:&str,to:&str)->&'a str{
        let start=s.find(from).expect("shared sun shader source start");
        let end=s[start..].find(to).expect("shared sun shader source end");
        &s[start..start+end]
    }
    let p=wgsl::PBR;
    let parts=[
        span(wgsl::PBR_COMMON,"const CASCADES:","@group(0) @binding(3)"),
        span(p,"struct ShadowData {","// Packed 64x64 R8"),
        span(p,"@group(0) @binding(13)","// PCF visibility from the local shadow atlas"),
        span(p,"fn cascade_shadow(","// Diffuse irradiance from the GI volume"),
        span(p,"fn sun_shadow(","// Box-projected reflection captures")
    ];
    // The optional RT screen hit also describes opaque surfaces. Never use
    // it as the receiver of a transparent fragment with a different depth.
    let source=parts.join("\n").replace("@group(0)","@group(2)")
        .replace("if frame.rt_shadow.x>0.5 {return textureLoad(ao_texture,vec2<i32>(pixel),0).g;}","");
    format!("{PROGRAM_SURFACE_SUN}\n{source}\nfn surface_sun_visibility(pos:vec3<f32>,normal:vec3<f32>)->f32{{if frame.sun_color.w<=0.{{return 1.;}}let n=max(dot(normalize(normal),normalize(-frame.sun_dir.xyz)),0.);return mix(1.,sun_shadow(pos,n,vec2<f32>(0.)),frame.sun_color.w);}}\n")
}
pub fn modules()->Vec<Module> {
 let mut result=Vec::new();
 result.push(assembled("quad_v2",&["quad_v2.wgsl"]));
 for name in ["quad","mesh","present","puppet","wipe","ordered_dither","composite","vfx_render","raytrace","ray_lite","gi_project","vsm_mark","lod_select","vfx_compute","vfx_cull","vfx_sort","rt_geometry","rt_denoise"] {result.push(assembled(name,&[&format!("{name}.wgsl")]));}
 for name in ["ssao","taa","ssr","brdf","prefilter","tonemap","smaa","dof","bloom","copy_hdr","exposure","probe"] {result.push(assembled(name,&["fullscreen.wgsl",&format!("{name}.wgsl")]));}
 for name in ["lines","vfx_composite","vfx_heat_displacement","vfx_heat_source"] {
  result.push(assembled(name,&[&format!("{name}.wgsl")]));
 }
 // Standalone shader libraries are validated even when they have no entry
 // point. Spatial bloom shares the unpack routine with the bright pass.
 result.push(assembled("nd_spatial_bloom",&["nd_brightpass.wgsl","nd_spatial_bloom.wgsl"]));
 result.push(assembled("nd_post",&["nd_brightpass.wgsl","nd_bloom_upsample.wgsl","nd_post_merge.wgsl"]));
 result.push(assembled("nd_motion_vectors",&["nd_motion_vectors.wgsl"]));
 result.push(assembled("fog_pattern",&["fullscreen.wgsl","fog_pattern.wgsl"]));
 result.push(assembled("particle",&["pbr_common.wgsl","particle.wgsl"]));
 let sources=material_modules(wgsl::SURFACE_PRESETS);
 for (name,source) in ["pbr","prepass","shadow"].into_iter().zip(sources) {
  result.push(Module {name:name.into(),source,files:vec!["pbr_common.wgsl","material.wgsl","surface_abi.wgsl","surface_presets.wgsl","surface_sample.wgsl"].into_iter().map(str::to_owned).chain(std::iter::once(format!("{name}.wgsl"))).collect(),hardware_rt:false});
 }
 result.push(Module {name:"sun_shadow_mask".into(),source:sun_shadow_mask(),files:vec!["pbr_common.wgsl","material.wgsl","surface_abi.wgsl","surface_presets.wgsl","surface_sample.wgsl","pbr.wgsl","sun_shadow_mask.wgsl"].into_iter().map(str::to_owned).collect(),hardware_rt:false});
 result.push(Module {name:"sky".into(),source:format!("{}\n{}",surface_common(wgsl::SURFACE_PRESETS),wgsl::SKY),files:vec!["pbr_common.wgsl".into(),"material.wgsl".into(),"surface_abi.wgsl".into(),"surface_presets.wgsl".into(),"surface_sample.wgsl".into(),"sky.wgsl".into()],hardware_rt:false});
 result.push(Module {name:"rt_alpha_bake".into(),source:format!("{}\n{}\n{}\n{}\n{}",wgsl::MATERIAL.replace("@group(1)","@group(0)"),wgsl::SURFACE_ABI,wgsl::SURFACE_PRESETS,wgsl::SURFACE_SAMPLE,wgsl::RT_ALPHA_BAKE),files:vec!["material.wgsl","surface_abi.wgsl","surface_presets.wgsl","surface_sample.wgsl","rt_alpha_bake.wgsl"].into_iter().map(str::to_owned).collect(),hardware_rt:false});
 for format in ["rgba8unorm","rgba16float"] {result.push(Module {name:format!("composite_filter_{format}"),source:wgsl::COMPOSITE_FILTER.replace("__OUTPUT_FORMAT__",format),files:vec!["composite_filter.wgsl".into()],hardware_rt:false});}
 for (name,parts) in [("hardware_rt",vec!["hardware_rt.wgsl"]),("rt_shadow",vec!["rt_common.wgsl","rt_pbr_shadow.wgsl"]),("rt_reflect",vec!["rt_common.wgsl","rt_lighting.wgsl","rt_reflect.wgsl"]),("rt_gi",vec!["rt_common.wgsl","rt_lighting.wgsl","rt_gi.wgsl"])] {let mut m=assembled(name,&parts);m.hardware_rt=true;result.push(m);}
 result
}
