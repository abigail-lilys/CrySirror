// SPDX-License-Identifier: MPL-2.0
//! BCAS20097 primary type-6 WaterMgr unit. This is a weather job, not a
//! PartSpawner. Script enable and the selected area's enable are separate.
use crate::dc::{Dc,sid};
use anyhow::{Context,Result,ensure};
use glam::Vec3;

#[derive(Clone,Copy,Debug,PartialEq)]
pub(crate) struct Profile {
    pub enabled:bool, pub material_index:u32, pub kind:u32,
    pub cells:u32,pub quads_per_cell:u32,pub min_distance:f32,
    pub quad:[f32;2],pub size:f32,pub spacing:f32,pub direction:Vec3,
    pub speed:f32,pub period:f32,pub direction_scale:f32,pub curve_scale:f32,
    pub turbulence:f32,pub random_scale:f32,pub texture_slots:u32,pub motion_enabled:u32,pub motion:[f32;5],
}
impl Profile {
    /// WaterMgr 0x84fcb8 checks both the unit enable and the resolved
    /// render setting +0x6a0 before building the primary job at 0x85caf8.
    pub fn read(dc:&Dc,name:u32)->Result<Option<Self>> {
        let Some(at)=dc.symbols.get(&name).copied() else{return Ok(None)};
        if dc.mem.type_of(at)?!=sid("render-settings-2"){return Ok(None)}
        let a=at+0x6a0; let u=|d|dc.mem.u32(a+d);let f=|d|dc.mem.f32(a+d);
        let p=Self{enabled:u(0)?!=0,kind:u(8)?,material_index:u(12)?,
            cells:u(28)?.clamp(1,20),quads_per_cell:u(32)?.max(1),
            min_distance:f(36)?,quad:[f(40)?,f(44)?],size:f(48)?,spacing:f(52)?,
            direction:Vec3::new(f(56)?,f(60)?,f(64)?),speed:f(68)?,
            period:f(72)?,direction_scale:f(76)?,curve_scale:f(80)?,turbulence:f(84)?,
            random_scale:f(88)?,texture_slots:u(92)?,motion_enabled:u(96)?,motion:[f(100)?,f(104)?,f(108)?,f(112)?,f(116)?]};
        ensure!(p.quads_per_cell<=4096 && p.quad.iter().all(|x|x.is_finite()&&*x>=0.)
            && p.direction.is_finite()&&p.spacing.is_finite()&&p.size.is_finite(),"invalid original precipitation packet");
        Ok(Some(p))
    }
}

pub(crate) fn materials(rain:&[u8])->Result<Vec<u32>> {
    let mut dc=Dc::default();dc.load(sid("rain-snow"),rain)?;
    let base=*dc.symbols.get(&0xaa5e869b).context("rain-snow material table")?;
    let n=dc.mem.u32(base)?;let rows=dc.mem.u32(base+4)?;
    ensure!(n<=256,"too many precipitation materials");
    (0..n).map(|i|{
        let r=rows+8*i;let name=dc.mem.cstr(dc.mem.u32(r)?)?;
        let id=dc.mem.u32(r+4)?;ensure!(sid(&name)==id,"precipitation material id mismatch");Ok(id)
    }).collect()
}

impl Profile {
    pub fn camera_matrices(packet:&mut [u8;1008],view:glam::Mat4,previous_view:glam::Mat4){
        // The snow kernel at 0x41b0..0x42c8 takes a difference of positions
        // in previous/current camera space without a perspective divide.
        // 0x444c..0x4490 transforms the stretched point back to world and
        // subtracts the original position. For zero motion the two maps
        // must be inverses. Projection belongs only to the cull/RSX camera.
        for (o,m) in [(128,view.inverse()),(192,previous_view),(256,view)] {
            for(i,x) in m.to_cols_array().into_iter().enumerate(){packet[o+4*i..o+4*i+4].copy_from_slice(&x.to_be_bytes());}
        }
    }
    pub fn packet(&self,eye:Vec3,prior:Vec3,forward:Vec3,right:Vec3,time:f32,previous:f32)->[u8;1008]{
        // PPU 0x85bdf0 writes three affine transforms separately from the
        // camera's culling planes. Fill them with camera_matrices before drawing.
        let mut p=[0u8;1008];
        for (i,x) in [(4,self.kind),(32,self.cells),(92,self.motion_enabled),(976,self.quads_per_cell)]{p[i..i+4].copy_from_slice(&x.to_be_bytes());}
        let mut put=|i:usize,x:f32|p[i..i+4].copy_from_slice(&x.to_be_bytes());
        for (i,x)in [(8,time),(12,previous),(16,time-previous),(20,self.turbulence),(24,self.quad[0]),(28,self.quad[1]),(36,self.min_distance),(40,self.texture_slots as f32),(44,self.spacing),(48,self.size),(52,self.random_scale),(80,self.speed),(84,self.period),(88,self.direction_scale),(96,self.motion[1]),(100,self.motion[0]),(104,self.motion[2]),(108,1.),(112,10.),(116,10.),(120,self.curve_scale),(324,self.motion[3]),(328,self.motion[4])]{put(i,x);}
        for(i,v)in [(56,self.direction),(68,self.direction),(928,eye),(940,prior),(952,forward),(964,right)]{for(k,x)in v.to_array().into_iter().enumerate(){put(i+4*k,x);}}
        for o in [128,192,256]{for i in 0..4{put(o+i*20,1.);}}
        p
    }
}

#[cfg(test)]
mod tests {
 use super::*;
 #[test]
 #[ignore="requires installed BCAS20097 01.00 EBOOT.elf"]
 fn original_spu_weather_geometry_is_deterministic_and_moves()->Result<()>{
    use crysirror_core::service::MemoryAssetReader;
    let root=std::path::PathBuf::from(std::env::var_os("UNCHARTED2_ROOT").context("UNCHARTED2_ROOT")?);
    let eb=std::fs::read(root.join("PS3_GAME/USRDIR/EBOOT.elf"))?;
    let job=&eb[0xc5e600..0xc5e600+0x6bf0];
    let reader=MemoryAssetReader(eb.clone().into());let points=crate::water::RainCurve::from_elf(&reader)?.job_points();
    let s=Profile{enabled:true,material_index:7,kind:1,cells:4,quads_per_cell:11,min_distance:0.,quad:[0.04,0.02],size:3.,spacing:3.,direction:Vec3::new(0.3,-2.,0.5),speed:13.0000095,period:0.1,direction_scale:0.,curve_scale:1.,turbulence:0.5,random_scale:72.,texture_slots:32,motion_enabled:1,motion:[1.;5]};
    let e=Vec3::new(4.,2.,7.);
    let view=glam::Mat4::look_to_rh(e,-Vec3::Z,Vec3::Y);
    let vp=glam::Mat4::perspective_rh(60f32.to_radians(),16./9.,0.05,2000.)*view;
    let packet=|s:Profile,t|{let mut p=s.packet(e,e,-Vec3::Z,Vec3::X,t,t-1./60.);
        Profile::camera_matrices(&mut p,view,view);p};
    let run=|t|super::super::precip_spu::geometry(job,&points,&packet(s,t),vp);
    let a=run(0.4)?;assert!(!a.is_empty());assert_eq!(a,run(0.4)?);assert_ne!(a,run(0.5)?);
    println!("original rain job emitted {} quads, first {:02x?}",a.len(),a[0]);
    let snow=Profile{kind:0,material_index:0,texture_slots:8,quads_per_cell:1,..s};
    let b=super::super::precip_spu::geometry(job,&points,&packet(snow,0.4),vp)?;
    assert!(!b.is_empty());println!("original snow job emitted {} quads",b.len());Ok(())
 }
}

pub(crate) mod draw {
    use super::*;
    use crysirror_core::service::AssetReader;
    use crysirror_scene::program::*;
    pub const BATCH:usize=512;
    pub struct Material {pub path:String,pub sparkle:Option<String>,pub sparkle_scale:f32,pub sparkle_strength:f32,pub color:[f32;4],pub shadow:[f32;4],pub alpha:f32,pub exponent:f32}
    pub fn original_material(reader:&dyn AssetReader,limit:u64,id:u32)->Result<(crysirror_image::ImageSurface,Option<crysirror_image::ImageSurface>,Material)>{
        use crate::{package::Directory,mesh::Loaded,texture::VramDesc,rsx};
        let dir=Directory::read(reader)?;let p=Loaded::read(reader,limit)?;
        let tab=dir.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1").context("particle material table")?.payload_offset as usize;
        let list=p.ptr(tab+32)?;
        for i in 0..p.u32(tab+12)? as usize{
            let Ok(m)=p.ptr(list+i*4) else{continue};if p.u32(m+24)?!=id{continue}
            let data=p.ptr(p.ptr(p.ptr(m+16)?)?+16)?;let mat=crate::mesh::material(&p,m)?;
            let sampler=rsx::sampler_units(&p,data)?.into_iter().find(|(reg,_)|*reg==0).context("original precipitation base sampler")?.1;
            let tex_id=*mat.samplers.get(sampler as usize).context("unbound precipitation base sampler")?;
            let get=|n|rsx::material_constant(&p,data,n)?.context("missing original precipitation color parameter");
            let extra=rsx::sampler_units(&p,data)?.into_iter().find(|(reg,_)|*reg==1).map(|(_,slot)|mat.samplers[slot as usize]);
            let material=Material{path:String::new(),sparkle:None,sparkle_scale:if extra.is_some(){get("g_fSparkleScale")?[0]}else{0.},sparkle_strength:if extra.is_some(){get("g_fSparkleStrength")?[0]}else{0.},color:get("g_fColor")?,shadow:get("g_fShadowColor")?,alpha:get("g_fAlphaIntensity")?[0],exponent:get("g_fAlphaExponent")?[0]};
            let lookup=|id|->Result<crysirror_image::ImageSurface>{for r in dir.items.iter().filter(|i|i.kind=="VRAM_DESC"){
                if let Ok(desc)=VramDesc::read(reader,r.payload_offset) && desc.id==id{return desc.decode(reader,dir.texture_base)}
            } anyhow::bail!("precipitation texture {id:#x} not resident")};
            return Ok((lookup(tex_id)?,extra.map(lookup).transpose()?,material));
        }
        anyhow::bail!("missing precipitation original material {id:#x}")
    }
    pub fn package()->Result<Vec<u8>>{
        let vertex=r#"
struct Globals { vp:mat4x4<f32>, param:vec4<u32>, eye:vec4<f32> };
@group(0) @binding(0) var<uniform> g:Globals;
@group(0) @binding(1) var<storage, read> words:array<u32>;
struct Out { @builtin(position) pos:vec4<f32>, @location(0) uv:vec2<f32>, @location(1) opacity:f32, @location(2) world:vec3<f32> };
@vertex fn vs_main(@builtin(vertex_index) i:u32)->Out {
 var o:Out; let q=i/6u;
 if q>=g.param.x {o.pos=vec4<f32>(0.,0.,2.,1.);o.uv=vec2<f32>(0.);o.opacity=0.;o.world=vec3<f32>(0.);return o;}
 let k=array<u32,6>(0u,1u,2u,0u,2u,3u)[i%6u];
 let a=words[q*8u+2u*k];let b=words[q*8u+2u*k+1u];let yx=unpack2x16float(a);
 let local=vec3<f32>(yx.y,yx.x,unpack2x16float(b).y);o.pos=g.vp*vec4<f32>(local,1.);o.world=local+g.eye.xyz;
 let t=b&255u;o.uv=vec2<f32>(f32((b>>8u)&255u)/255.,f32(t>>7u));
 o.opacity=f32(t&127u)/127.;return o;
}"#;
        let fragment=r#"
@group(1) @binding(0) var atlas:texture_2d<f32>;
@group(1) @binding(1) var samp:sampler;
struct Material {color:vec4<f32>,shadow:vec4<f32>,opt:vec4<f32>};
@group(1) @binding(2) var<uniform> m:Material;
@group(1) @binding(3) var visibility:texture_2d<f32>;
@group(1) @binding(4) var sparkle:texture_2d<f32>;
@group(1) @binding(5) var wrap:sampler;
@fragment fn fs_main(@builtin(position) p:vec4<f32>,@location(0) uv:vec2<f32>,@location(1) opacity:f32,@location(2) world:vec3<f32>)->@location(0) vec4<f32>{
 let texel=textureSample(atlas,samp,uv);let dims=textureDimensions(visibility);let pix=clamp(vec2<i32>(i32(p.x),i32(dims.y)-1-i32(p.y)),vec2<i32>(0),vec2<i32>(dims)-1);
 let lit=textureLoad(visibility,pix,0).r;let rgb=mix(m.shadow.rgb,m.color.rgb,clamp(lit,0.,1.));
 let coord=world*m.opt.z;let shine=textureSample(sparkle,wrap,coord.xz).g*textureSample(sparkle,wrap,vec2<f32>(0.5,coord.y)).g;
 return vec4<f32>(rgb*(1.+m.opt.w*shine),clamp(texel.g*pow(max(opacity,0.),max(m.opt.y,0.00001))*m.opt.x,0.,1.));
}"#;
        encode_package(&ProgramPackage{vertex:vertex.into(),fragment:fragment.into(),streams:vec![],indices:None,vertex_count:(BATCH*6)as u32,skin:None,
            bindings:vec![BindingLayout::Uniform{group:0,binding:0,size:6},BindingLayout::Storage{group:0,binding:1},BindingLayout::Texture{group:1,binding:0,dim:TextureKind::D2,sample:TextureSample::Float},BindingLayout::Sampler{group:1,binding:1,comparison:false},BindingLayout::Uniform{group:1,binding:2,size:3},BindingLayout::Texture{group:1,binding:3,dim:TextureKind::D2,sample:TextureSample::Float},BindingLayout::Texture{group:1,binding:4,dim:TextureKind::D2,sample:TextureSample::Float},BindingLayout::Sampler{group:1,binding:5,comparison:false}]},&[0;4])
    }
    pub fn spec(pkg:&str,mat:&Material,vp:glam::Mat4,eye:Vec3,quads:&[[u8;32]])->ProgramSpec{
        let mut camera=vp.to_cols_array().map(f32::to_bits).to_vec();camera.extend_from_slice(&[quads.len()as u32,0,0,0]);camera.extend(eye.extend(1.).to_array().map(f32::to_bits));
        let words=quads.iter().flat_map(|q|q.chunks_exact(4).map(|x|u32::from_be_bytes(x.try_into().unwrap()))).collect();
        let uniforms=vec![UniformData{group:0,binding:0,words:camera},UniformData{group:0,binding:1,words},UniformData{group:1,binding:2,words:mat.color.into_iter().chain(mat.shadow).chain([mat.alpha,mat.exponent,mat.sparkle_scale,mat.sparkle_strength]).map(f32::to_bits).collect()}];
        let blend=[BlendComponent{src:Factor::SrcAlpha,dst:Factor::OneMinusSrcAlpha,op:BlendOp::Add},BlendComponent{src:Factor::One,dst:Factor::OneMinusSrcAlpha,op:BlendOp::Add}];
        ProgramSpec{package:pkg.into(),uniforms,shared: Vec::new(), skin:None,queue:3050,state:ProgramState{blend:Some(blend),write_mask:7,depth_compare:Compare::LessEqual,depth_write:false,cull:Cull::None,depth_bias:0,depth_bias_slope:0.},
        textures:vec![TextureData{group:1,binding:0,image:Some(mat.path.clone()),srgb:false,scene:None,bottom_up:false,fallback:[0.;4]},TextureData{group:1,binding:3,image:None,srgb:false,scene:Some(SceneTexture::ShadowMask),bottom_up:false,fallback:[1.;4]},TextureData{group:1,binding:4,image:mat.sparkle.clone(),srgb:false,scene:None,bottom_up:false,fallback:[0.;4]}],
        samplers:vec![SamplerSpec{group:1,binding:1,mag:Filter::Linear,min:Filter::Linear,mip:Filter::Linear,address:[Address::Clamp;3],compare:None,anisotropy:1},SamplerSpec{group:1,binding:5,mag:Filter::Linear,min:Filter::Linear,mip:Filter::Linear,address:[Address::Repeat;3],compare:None,anisotropy:1}]}
    }
}
