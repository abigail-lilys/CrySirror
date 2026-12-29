// SPDX-License-Identifier: MPL-2.0
//! Retail Dive Boat sky material. Color and reflected sky are distinct
//! programs and do not use the same binding bank.
use anyhow::{Context,Result,ensure};
use crate::mesh::Loaded;
use std::collections::{BTreeMap,BTreeSet};
use std::fmt::Write;

#[derive(Debug)]
struct Constant {
    source: String,
    bytes: u16,
    inline: Option<Vec<f32>>,
}

#[derive(Debug)]
pub(crate) struct SkyPass {
    pub(crate) shader:String,
    pub(crate) samples:Vec<(usize,u8)>,
    pub(crate) images:Vec<(u8,u32,bool)>,
    pub(crate) renderer_constants:Vec<(u16,String)>,
}

pub(crate) fn read(p:&Loaded) -> Result<Option<[SkyPass;2]>> {
    let Some(item)=p.directory.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1") else { return Ok(None); };
    let table=item.payload_offset as usize;
    if p.u32(table+12)?!=1 { return Ok(None); }
    let material=p.ptr(p.ptr(table+0x20)?)?;
    if cstr(p,p.ptr(material)?)?!="Levels/Sky/new/sky-dive-boat/Default" { return Ok(None); }
    ensure!(p.u32(material+12)?==3,"stock UC1 Dive Boat sky pass count");
    Ok(Some([compile(p,table,material,0)?,compile(p,table,material,2)?]))
}

pub(crate) struct SkyAssets {
    pub packages:[Vec<u8>;2],
    /// Each texture only occurs once across both native programs.
    pub textures:BTreeMap<u32,Vec<u8>>,
    pub vertices:usize,
    pub triangles:usize,
}

pub(crate) fn pack(p:&Loaded,asset:&dyn crysirror_core::service::AssetReader,passes:&[SkyPass;2])->Result<SkyAssets> {
    use crysirror_scene::program::{Attribute,AttributeFormat as F,BindingLayout as B,
        ProgramPackage,ProgramTarget,TextureKind,TextureSample,VertexStream,encode_target_package,encode_rgba_base_level};
    let item=p.directory.items.iter().find(|i|i.kind=="PM_COLLECTION_2").context("original sky dome mesh")?;
    let at=item.payload_offset as usize;
    let meshes=crate::mesh::prototype_meshes(p,at)?;
    let [mesh]=meshes.as_slice() else{anyhow::bail!("stock sky dome prototype count");};
    ensure!(mesh.fragments.iter().all(|f|f.skin.is_empty()) && mesh.fragments.len()==2 && mesh.groups.len()==1
        && mesh.groups[0].material.name=="Levels/Sky/new/sky-dive-boat/Default"
        && mesh.groups[0].fragments==(0..2),"original Dive Boat sky PM layout");
    let header=p.ptr(p.ptr(at+4)?)?;
    let list=p.ptr(header+0x14)?;
    let mut entries=Vec::new();
    let mut topology=Vec::new();
    let mut vertices=0usize;
    for (i,part) in mesh.fragments.iter().enumerate(){
        let f=p.ptr(list+4*i)?;
        let n=part.positions.len();
        ensure!((n,part.triangles.len())==[(575,1024),(513,876)][i]
            && part.uvs.len()==n && part.normals.len()==n,"original sky POS/UV/NORMAL stream extent");
        let desc=p.ptr(f+0x28)?;
        ensure!(p.u32(desc+8+3*8)?==[0x1563005c,0x15630074][i]
            && p.u32(desc+12+3*8)?==0,"original sky constant vertex-color stream");
        let color=crate::mesh::source_colour(p,f,n)?;
        ensure!(color.iter().all(|rgb|*rgb==color[0]),"sky vertex-color must not vary");
        for (j,&p) in part.positions.iter().enumerate(){
            let [r,g,b]=color[j];
            for lane in p.into_iter().chain(part.uvs[j]).chain(part.normals[j]).chain([r,g,b,1.]) {
                ensure!(lane.is_finite(),"non-finite original sky vertex");
                entries.extend_from_slice(&lane.to_le_bytes());
            }
        }
        for corner in part.triangles.iter().flatten(){
            topology.extend_from_slice(&((vertices+usize::from(*corner)) as u32).to_le_bytes());
        }
        vertices+=n;
    }
    let end=entries.len() as u32;
    let triangles=topology.len()/12;
    entries.extend(topology);
    let streams=vec![VertexStream{stride:48,bytes:[0,end],attributes:vec![
        Attribute{location:0,offset:0,format:F::Float32x3},
        Attribute{location:1,offset:12,format:F::Float32x2},
        Attribute{location:2,offset:20,format:F::Float32x3},
        Attribute{location:4,offset:32,format:F::Float32x4},
    ]}];
    let build=|pass:&SkyPass,target|->Result<Vec<u8>>{
        let mut bindings=vec![B::Uniform{group:0,binding:0,size:10},B::Uniform{group:1,binding:0,size:20}];
        for (slot,_,_) in &pass.images {
            bindings.push(B::Texture{group:1,binding:1+2*u32::from(*slot),dim:TextureKind::D2,sample:TextureSample::Float});
            bindings.push(B::Sampler{group:1,binding:2+2*u32::from(*slot),comparison:false});
        }
        let package=ProgramPackage{vertex:pass.shader.clone(),fragment:pass.shader.clone(),streams:streams.clone(),
            indices:Some([end,end+(triangles*12) as u32]),vertex_count:vertices as u32,bindings,skin:None};
        encode_target_package(&package,&entries,target)
    };
    let want=passes.iter().flat_map(|pass|pass.images.iter().map(|s|s.1)).collect::<BTreeSet<_>>();
    let mut textures=BTreeMap::new();
    use crate::texture::{Format,VramDesc};
    for item in p.directory.items.iter().filter(|i|i.kind=="VRAM_DESC"){
        let desc=VramDesc::read(asset,item.payload_offset)?;
        if !want.contains(&desc.id){continue;}
        let key=(desc.id,desc.format,desc.width,desc.height,desc.levels,desc.remap,desc.faces);
        let image=match key {
            (0x4ab59998,Format::Argb8,512,512,1,0xaa1b,1)=>{
                let decoded=desc.decode(asset,p.directory.texture_base)?;
                encode_rgba_base_level(decoded.width,decoded.height,&decoded.rgba)?
            },
            (0x67e89c7a,Format::Dxt1,4096,2048,1,0xaae4,1)=>desc.encode_native_2d_bc_base(asset,p.directory.texture_base)?,
            (0x239e2a1f|0x280bb415,Format::Dxt1,512,128,10,0xaae4,1)|
            (0xf14e2775,Format::Dxt1,512,512,10,0xaae4,1)=>desc.encode_native_2d_bc(asset,p.directory.texture_base)?,
            _=>anyhow::bail!("unknown UC1 sky texture source {key:?}"),
        };
        ensure!(textures.insert(desc.id,image).is_none(),"duplicate UC1 sky texture");
    }
    ensure!(textures.keys().copied().eq(want),"missing authored UC1 sky texture");
    Ok(SkyAssets{packages:[build(&passes[0],ProgramTarget::PrimarySky)?,build(&passes[1],ProgramTarget::PlanarSky)?],textures,vertices,triangles})
}

impl SkyPass {
    /// Pack the witnessed native draw binding. The caller supplies the
    /// draw's own ObjectToWorld and ObjectToClip; neither variant may
    /// reuse ordinary scene/PBR projection constants in its place.
    pub(crate) fn spec(&self,package:String,paths:&BTreeMap<u32,String>,
        authored:crate::render_settings::Uc1Sky,fog:crate::render_settings::Uc1Fog,
        object_to_clip:glam::Mat4,world:glam::Mat4,clock_300hz:u64,
        reflected_plane:Option<[f32;4]>)->Result<crysirror_scene::program::ProgramSpec> {
        use crysirror_scene::program::{Address,Compare,Cull,Filter,ProgramSpec,ProgramState,SamplerSpec,TextureData,UniformData};
        let [primary,planar]=[self.renderer_constants.iter().any(|(_,n)|n=="skyIntensity"),
            self.renderer_constants.iter().any(|(_,n)|n=="reflectionSurfacePlane")];
        ensure!((primary,planar)==(reflected_plane.is_none(),reflected_plane.is_some()),"UC1 sky constants/target mismatch");
        let (range,density)=fog.sky_material_uniforms().context("original sky ordinary fog is invalid")?;
        // 48b480 contains exact native f32 pi/180; 48b788 uses
        // the renderer's 300 Hz millisecond-independent time base.
        let angle=|degrees:f32|degrees*f32::from_bits(0x3c8e_fa35);
        let time=clock_300hz as f32*f32::from_bits(0x3b5a_740e);
        let vertex=object_to_clip.to_cols_array().into_iter().chain(world.to_cols_array())
            .chain([time,0.,0.,0.,angle(authored.sun_altitude_degrees),angle(authored.sun_longitude_degrees),0.,0.])
            .map(f32::to_bits).collect();
        let mut fragment=[0u32;80];
        for (slot,name) in &self.renderer_constants {
            let v=match name.as_str(){
                "g_fogRangeInfo"=>range,
                "g_fogDensityInfo"=>[density[0],density[1],0.,0.],
                "skyFogColorInfo"=>[authored.sky_fog_color[0],authored.sky_fog_color[1],authored.sky_fog_color[2],0.],
                "skyIntensity"=>[authored.intensity,0.,0.,0.],
                "skyRotation"=>[angle(authored.rotation_degrees),0.,0.,0.],
                "reflectionSurfacePlane"=>reflected_plane.context("expected the native reflected-camera clip plane")?,
                "skyReflectionIntensity"=>authored.reflection_intensity,
                n=>anyhow::bail!("missing UC1 sky constant {n}"),
            };
            ensure!(v.into_iter().all(f32::is_finite),"nonfinite UC1 sky constant");
            fragment[4*usize::from(*slot)..][..4].copy_from_slice(&v.map(f32::to_bits));
        }
        ensure!(object_to_clip.is_finite()&&world.is_finite(),"nonfinite UC1 sky camera matrix");
        let textures=self.images.iter().map(|(slot,id,srgb)|Ok(TextureData{
            group:1,binding:1+2*u32::from(*slot),image:Some(paths.get(id).context("missing original sky material image")?.clone()),
            srgb:*srgb,scene:None,
            // Native BC transport uses the raw block orientation; the
            // ARGB stream was already expanded into raw row order.
            bottom_up:*id!=0x4ab59998,fallback:[0.;4],
        })).collect::<Result<Vec<_>>>()?;
        let samplers=self.images.iter().map(|(slot,_,_)|SamplerSpec{
            group:1,binding:2+2*u32::from(*slot),mag:Filter::Linear,min:Filter::Linear,mip:Filter::Linear,
            address:[Address::Repeat;3],compare:None,anisotropy:1,
        }).collect();
        let spec=ProgramSpec{package,textures,samplers,uniforms:vec![
            UniformData{group:0,binding:0,words:vertex},UniformData{group:1,binding:0,words:fragment.to_vec()},
        ],state:ProgramState{blend:None,write_mask:15,depth_compare:Compare::LessEqual,
            depth_write:false,cull:Cull::None,depth_bias:0,depth_bias_slope:0.},queue:1000,shared: Vec::new(), skin:None};
        spec.validate()?;
        Ok(spec)
    }
}

pub(crate) struct Mounted {
    pub passes:[SkyPass;2],
    pub assets:SkyAssets,
    pub origin:glam::Vec3,
}

#[derive(Default)]
pub(crate) struct DrawState {
    pub mounted:Option<Mounted>,
    pub package:[String;2],
    pub texture:BTreeMap<u32,String>,
    pub entities:[Option<u32>;2],
    pub error:Option<String>,
}
impl DrawState {
    pub(crate) fn hide(&mut self,world:&mut Vec<serde_json::Value>){
        for entity in &mut self.entities {
            if let Some(id)=entity.take(){
                world.push(serde_json::json!({"op":"despawn","id":id}));
            }
        }
    }
    pub(crate) fn clear(&mut self,host:&mut dyn crysirror_core::service::HostServices,
        client:crysirror_core::state::ClientId,world:&mut Vec<serde_json::Value>)->Result<()> {
        use crysirror_core::path::{Mount,VfsPath};
        self.hide(world);
        let old=std::mem::take(self);
        for path in old.package.into_iter().chain(old.texture.into_values()).filter(|name|!name.is_empty()) {
            host.release_model(client,&VfsPath::new(Mount::Asset,&path)?)?;
        }
        Ok(())
    }
}

fn cstr(p:&Loaded,at:usize)->Result<&str>{
    let tail=p.data.get(at..).context("UC1 sky binding name offset")?;
    let end=tail.iter().take(160).position(|b|*b==0).context("UC1 sky binding name terminator")?;
    Ok(std::str::from_utf8(&tail[..end])?)
}
fn digest(b:&[u8])->u64{
    b.iter().fold(0xcbf2_9ce4_8422_2325,|h,b|(h^u64::from(*b)).wrapping_mul(0x100_0000_01b3))
}
fn vector(a:&[f32])->Result<String>{
    let mut v=[0.;4];
    ensure!(a.len()<=4 && a.iter().all(|x|x.is_finite()),"UC1 sky numeric constant");
    v[..a.len()].copy_from_slice(a);
    Ok(format!("vec4<f32>({:?},{:?},{:?},{:?})",v[0],v[1],v[2],v[3]))
}

/// Color pass tail 0x6b0..0x7d0 stores a custom LogLuv signal
/// (XYZ rows below, chromaticity / (X+15Y+3Z), split log2 luminance).
/// CrySirror's PBR attachment is linear HDR. The *planar* variant has
/// no corresponding encoder and must keep its linear output.
const UNPACK_PRIMARY:&str=r#"
fn unpack_sky_hdr(value:vec4f)->vec4f {
    if value.y <= 0. { return vec4f(0.,0.,0.,1.); }
    let luma=exp2(value.z+round(255.*value.w)-64.);
    let denom=14.46875*luma/value.y;
    let x=value.x*denom/6.4296875;
    let z=(denom-x-15.*luma)/3.;
    let mr=vec3f(0.4970703125,0.339111328125,0.1639404296875);
    let mg=vec3f(0.256103515625,0.67822265625,0.06597900390625);
    let mb=vec3f(0.0229949951171875,0.11297607421875,0.86376953125);
    let a=cross(mg,mb);
    let b=cross(mb,mr);
    let c=cross(mr,mg);
    return vec4f(max((x*a+luma*b+z*c)/dot(mr,a),vec3f(0.)),1.);
}
"#;

fn compile(p:&Loaded,table:usize,material:usize,ordinal:usize)->Result<SkyPass>{
    let pass=p.ptr(p.ptr(material+16)?+4*ordinal)?;
    ensure!(p.u32(pass+4)?==ordinal as u32 && p.u32(pass+8)?==1,"UC1 sky pass kind");
    let desc=p.ptr(p.ptr(pass+16)?)?;
    let index=p.u32(desc)? as usize;
    ensure!(index==ordinal,"UC1 sky shader index");
    let shaders=p.ptr(table+0x1c)?;
    let vp=p.ptr(shaders+24*index+16)?;
    let fp=p.ptr(shaders+24*index+20)?;
    let (vb,fb)=(vp+p.u32(vp+16)? as usize,fp+p.u32(fp+16)? as usize);
    let (vc,fc)=(p.u16(vp)?,p.u32(fp)? as usize);
    let (len,fp_hash,ins,fp_slots) = if ordinal==0 {
        (2016,0xfa88_0967_0607_2da4,88,20)
    } else {
        (672,0x535c_6ecc_3d1b_270b,26,6)
    };
    ensure!((vc,fc)==(29,len) && p.u32(vp+20)?==1 && p.u32(fp+20)?==fp_slots,"UC1 sky program extent");
    ensure!(digest(p.data.get(vb..vb+29*16).context("UC1 sky VP bytes")?)==0x7d30_6861_6d12_6b9b
        && digest(p.data.get(fb..fb+fc).context("UC1 sky FP bytes")?)==fp_hash,
        "UC1 sky original shader signature");
    let n=p.u32(desc+16)? as usize;
    ensure!(n==if ordinal==0{34}else{17},"UC1 sky binding row count");
    let mut fp_constants=BTreeMap::new();
    let mut vp_constants=BTreeMap::new();
    let mut renderer_constants=Vec::new();
    let mut images=Vec::new();
    for row in (0..n).map(|i|desc+0x40+i*16) {
        let (slot,bytes,class)=(p.u16(row)?,p.u16(row+4)?,p.u16(row+6)?);
        match class {
            0 => {
                let name=cstr(p,p.ptr(row+12)?)?;
                ensure!(matches!((slot,bytes,p.u32(row+8)?,name),(0,64,9,"g_mOVP")|(4,64,3,"g_mWorld")|(22,4,11,"g_time")),
                    "UC1 sky unexpected vertex global");
            },
            1|2 => {
                ensure!(bytes==4,"UC1 sky VP uniform width");
                let expr=if class==1 {
                    let name=cstr(p,p.ptr(row+8)?)?;
                    match (slot,name) {
                        (461,"sunAltitude")=>"vp.sun.x".to_owned(),
                        (462,"sunLongitude")=>"vp.sun.y".to_owned(),
                        _=>anyhow::bail!("UC1 sky unexpected dynamic VP binding"),
                    }
                } else{
                    format!("{:?}",p.f32(p.ptr(row+8)?)?)
                };
                ensure!(vp_constants.insert(slot,expr).is_none(),"duplicate UC1 sky VP uniform");
            },
            0x100..=0x102 => {
                ensure!(matches!(bytes,4|8|12|16) && u32::from(slot)<fp_slots,"UC1 sky FP binding width/slot");
                let name=cstr(p,p.ptr(row+12)?)?;
                let inline=if class==0x102 {
                    let start=p.ptr(row+8)?;
                    Some((0..usize::from(bytes/4)).map(|j|p.f32(start+4*j)).collect::<Result<Vec<_>>>()?)
                } else {
                    let source=if class==0x101 { cstr(p,p.ptr(row+8)?)? } else { name };
                    renderer_constants.push((slot,source.to_owned()));
                    None
                };
                let patch=fp+p.u32(fp+24+usize::from(slot)*4)? as usize;
                let m=p.u16(patch)? as usize;
                ensure!(m>=1 && m<=64,"UC1 sky FP relocation length");
                for j in 0..m {
                    let at=16*usize::from(p.u16(patch+2+2*j)?);
                    ensure!(at>=16 && at+16<=fc && fp_constants.insert(at,Constant{
                        source:format!("fp.k[{slot}]"),bytes,inline:inline.clone(),
                    }).is_none(),"UC1 sky FP relocation bounds/overlap");
                }
            },
            0x202 => {
                let at=p.ptr(row+12)?;
                let gamma=p.u32(at+0x1c)?;
                ensure!(slot<4 && p.u32(at+4)?==0x2703 && p.u32(at+8)?==0x2601 && matches!(gamma,0|0x700000),
                    "UC1 sky original sampler state");
                images.push((slot as u8,p.u32(p.ptr(at)?)?,gamma!=0));
            },
            _=>anyhow::bail!("UC1 sky unknown material binding {class:#x}"),
        }
    }
    images.sort_unstable_by_key(|v|v.0);
    renderer_constants.sort_unstable_by_key(|v|v.0);
    ensure!(vp_constants.keys().copied().eq(461..=467),"UC1 sky VP literal/uniform bank");
    let mut seen=BTreeSet::new();
    let mut shader=String::from(r#"
struct SkyV {ovp:mat4x4<f32>,world:mat4x4<f32>,time:vec4<f32>,sun:vec4<f32>};
@group(0) @binding(0) var<uniform> vp:SkyV;
struct SkyF {k:array<vec4<f32>,20>};
@group(1) @binding(0) var<uniform> fp:SkyF;
struct Varyings {
 @builtin(position) position:vec4<f32>,
 @location(0) t0:vec4<f32>,
 @location(1) t1:vec4<f32>,
 @location(2) t2:vec4<f32>,
 @location(4) t4:vec4<f32>,
};
@vertex fn vs_main(@location(0) pos:vec3<f32>,@location(1) uv:vec2<f32>,
 @location(2) normal:vec3<f32>,@location(4) flow:vec4<f32>)->Varyings {
 var r:array<vec4<f32>,64>;
 var o:array<vec4<f32>,16>;
 let proj=transpose(vp.ovp); let world=transpose(vp.world);
 let c0=proj[0]; let c1=proj[1]; let c2=proj[2]; let c3=proj[3];
 let c4=world[0]; let c5=world[1]; let c6=world[2]; let c7=world[3];
 let c22=vp.time;
"#);
    ensure!(p.u32(vp+24)?==460,"UC1 sky inline VP slot");
    let literal=(vp+28+4+15)&!15;
    writeln!(shader,"let c460={};",vector(&(0..4).map(|j|p.f32(literal+4*j)).collect::<Result<Vec<_>>>()?)?)?;
    for (slot,constant) in vp_constants { writeln!(shader,"let c{slot}=vec4<f32>({constant});")?; }
    crate::water_program::emit_water_vertex_ops(p,vb,usize::from(vc),&mut shader)?;
    shader.push_str("return Varyings(o[0],o[7],o[8],o[9],o[11]);}
");
    for (slot,_,_) in &images {
        writeln!(shader,"@group(1) @binding({}) var tex{slot}:texture_2d<f32>;",1+2*slot)?;
        writeln!(shader,"@group(1) @binding({}) var smp{slot}:sampler;",2+2*slot)?;
    }
    if ordinal==0 { shader.push_str(UNPACK_PRIMARY); }
    shader.push_str("@fragment fn fs_main(i:Varyings)->@location(0) vec4<f32>{var r:array<vec4<f32>,64>;var h:array<vec4<f32>,64>;var cc=vec4<f32>(0.);
");
    let mut at=0;
    let mut count=0;
    let mut samples=Vec::new();
    while at<fc {
        let pc=at;
        let words=(0..4).map(|k|p.u32(fb+pc+4*k).map(|w|w.rotate_left(16))).collect::<Result<Vec<_>>>()?;
        let [dst,a,b,c]:[u32;4]=words.try_into().unwrap();
        let opa=[a,b,c];
        let op=(dst>>24)&63;
        at+=16;
        count+=1;
        let literal=if opa.iter().any(|w|w&3==2) {
            ensure!(at+16<=fc,"UC1 sky FP immediate extent");
            let mut vals=(0..4).map(|k|p.u32(fb+at+4*k).map(|w|f32::from_bits(w.rotate_left(16)))).collect::<Result<Vec<_>>>()?;
            let expr=if let Some(k)=fp_constants.get(&at) {
                seen.insert(at);
                let n=usize::from(k.bytes/4);
                if let Some(lit)=&k.inline {
                    vals[..n].copy_from_slice(lit);
                    vector(&vals)?
                } else if n==4 {
                    k.source.clone()
                } else {
                    let tail=vals[n..].iter().map(|v|format!("{v:?}")).collect::<Vec<_>>().join(",");
                    format!("vec4<f32>({}.{}, {tail})",k.source,&"xyzw"[..n])
                }
            } else{vector(&vals)?};
            at+=16;
            expr
        } else {String::new()};
        use crate::water_program::{water_fp_source,water_fp_expression,store_water_fp};
        if matches!(op,0x3d|0x3e) {
            ensure!((dst,a,b,c)==(((0x40|op)<<24)|0x001e7e,0x1c9dc800,0x1c800,0x1c800),"stock UC1 sky texture fence");
        } else if op==0x12 {
            ensure!(ordinal==2 && pc==0x1b0 && (dst,a,b,c)==(0x5200067e,0x0015c800,0x1c800,0x1c800),
                "UC1 reflected sky KIL source");
            // Exact swizzle and condition: any component selected by .xxxx
            // differs from zero (here only cc.x). Emitted at the original PC.
            shader.push_str("if cc.x != 0. { discard; }
");
        } else {
            let src=|j|water_fp_source(opa[j],dst,j,&literal,|k|match k {
                4|5|6|8=>Ok(format!("i.t{}",k-4)),
                _=>anyhow::bail!("UC1 sky native FP input {k}"),
            });
            let x=src(0)?;
            let unit=((dst>>17)&15) as u8;
            let expr=if op==0x0a {
                format!("select(vec4<f32>(0.),vec4<f32>(1.),{x}<{})",src(1)?)
            } else {
                water_fp_expression(op,unit,&x,src,|u,xy|{
                    ensure!(images.iter().any(|s|s.0==u),"UC1 sky unbound original sampler {u}");
                    Ok(format!("textureSample(tex{u},smp{u},({xy}).xy)"))
                })?
            };
            if op==0x17 { samples.push((pc,unit)); }
            store_water_fp(&mut shader,expr,pc,[dst,a,b,c])?;
        }
        if dst&1!=0 {
            ensure!(dst==if ordinal==0{0x03400881}else{0x09001e81},"UC1 sky fragment return");
            break
        }
    }
    ensure!(at==fc && count==ins && seen.len()==fp_constants.len(),"UC1 sky opcode and patch coverage");
    shader.push_str(if ordinal==0 {"return unpack_sky_hdr(h[0]);}\n"}else{"return h[0];}\n"});
    Ok(SkyPass{shader,samples,images,renderer_constants})
}

#[cfg(all(test,unix))]
#[test]
#[ignore = "attests the legacy sky constant publisher against the retail PPU ELF"]
fn uc1_sky_retail_publisher_addresses_match_the_material_packet()->Result<()> {
    use std::os::unix::fs::FileExt;
    let disc=std::path::PathBuf::from(std::env::var_os("ND_UC1_MAIN").context("set ND_UC1_MAIN")?);
    let elf=std::fs::File::open(disc.join("../../EBOOT.elf"))?;
    let word=|address:u64|->Result<u32>{
        let mut bytes=[0;4];
        let off=if address<0x1000_0000 {address-0x1_0000}
            else{address-0x100a_0000+0x86_0000};
        elf.read_exact_at(&mut bytes,off)?;
        Ok(u32::from_be_bytes(bytes))
    };
    for (pc,want) in [
        (0x48b480,0xc19e8050),(0x48b484,0xc00901b4),(0x48b48c,0xd01f00b0),
        (0x48b490,0xc1a901d0),(0x48b498,0xd1bf00b4),(0x48b49c,0xc00901d4),
        (0x48b4a4,0xd01f00b8),(0x48b620,0xc17e8058),(0x48b628,0x801e8030),
        (0x48b39c,0xec0b0032),(0x48b3a8,0xedad0332),(0x48b3bc,0xec0a0024),
        (0x48b7b0,0xec000372),(0x7abd48-32688,0x3c8efa35),
        (0x7abd48-32716,0x3f55224d),(0x7abd48-32744,0x3b5a740e),
        (0x100ae480+12,0x56),(0x100ae4b8+12,0x58),(0x100ae4d4+20,0x1f0),
    ]{
        assert_eq!(word(pc)?,want,"retail sky packet at {pc:#x}");
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn native_primary_sky_packing_is_not_linear_rgb() {
    // Independently follow the last stock FP registers, including
    // half rounding, then compare the attachment conversion against its
    // input. These are not pixel-derived calibration values.
    use glam::{Mat3,Vec3,Vec4};
    let x=Vec3::new(0.4970703125,0.339111328125,0.1639404296875);
    let y=Vec3::new(0.256103515625,0.67822265625,0.06597900390625);
    let z=Vec3::new(0.0229949951171875,0.11297607421875,0.86376953125);
    let matrix=Mat3::from_cols(x,y,z).transpose();
    let h=|q:f32|{
        if q==0.{return q;}
        let exponent=((q.abs().to_bits()>>23)&255) as i32-127;
        let step=2f32.powi((exponent-10).max(-24));
        (q/step).round_ties_even()*step
    };
    for color in [Vec3::new(0.035,0.44,0.9),Vec3::new(0.15,0.29,0.448),Vec3::new(1.5,0.4,0.4),
        Vec3::splat(10.),Vec3::splat(0.0075)] {
        let xyz=(matrix*color).to_array().map(h);
        let s=h(Vec3::from_array(xyz).dot(Vec3::new(1.,15.,3.)));
        let e=h(h(xyz[1].log2())+64.);
        let bin=h(e.floor());
        let native=Vec4::new(h(h(xyz[0]*6.4296875)/s),h(h(xyz[1]*14.46875)/s),h(e-bin),h(bin/255.));
        assert_ne!(native.truncate(),color);
        let luma=(native.z+(native.w*255.).round()-64.).exp2();
        let s=14.46875*luma/native.y;
        let x=native.x*s/6.4296875;
        let restored=(matrix.inverse()*Vec3::new(x,luma,(s-x-15.*luma)/3.)).max(Vec3::ZERO);
        assert!((color-restored).abs().max_element()<color.max_element()*0.035,"{color:?} -> {restored:?}");
    }
}
