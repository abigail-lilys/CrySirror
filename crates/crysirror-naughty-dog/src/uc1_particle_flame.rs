// SPDX-License-Identifier: MPL-2.0
//! BCAS20024 primary (pass 24) emissive Temple brazier flame receiver.
//! The bloom/screen-capture passes and the separate dot/light emitter
//! have different packet contracts and are not inferred here.
use anyhow::{Context, Result, bail, ensure};
use crate::{mesh::Loaded,water_program::{
    emit_rsx_vertex_ops,store_water_fp,water_fp_expression,water_fp_source}};
use std::collections::BTreeMap;

pub(crate) const GROUP:&str="group-temple-brazier-flame";
pub(crate) const MATERIALS:[(&str,u32,u32);6]=[
    ("blurflame05-color.tga",0x810acc97,0xda390369),
    ("blurflame06-color.tga",0x93ca2f8a,0x2b1aa0cd),
    ("blurflame07-color.tga",0x61ca85ec,0x3ae0c990),
    ("blurflame08-color.tga",0x3809ea85,0x7160dc97),
    ("blurflame09-color.tga",0xca0940e3,0x5ed9b455),
    ("blurflame10-color.tga",0x36db49d7,0x185c4e1b),
];

/// The legacy color emitter is a separate stream from the FlickerLight
/// companion. Copy only its six real unit-speed curve banks and exact
/// birth/advance tables; the shared constants remain unmodified.
#[derive(Clone,Debug)]
pub(crate) struct Profile {
    curves:[[f32;24];6],
    pub(crate) rate:f32,
    pub(crate) distance:[f32;2],
    light:FlickerDefinition,
}

/// Separate cull-SPU variant 0x3000 -> 0x51c0 -> packet type 6 -> PPU
/// 0x4d3b20. Keep its distance fade and PPU parameters distinct from the
/// sprite radius modified by bytecode. These are not PBR attenuation.
#[derive(Clone,Copy,Debug)]
struct FlickerDefinition {
    camera:super::ShaftDistance,
    response:[f32;5],
}

#[derive(Clone,Copy,Debug,PartialEq)]
pub(crate) struct FlickerEmission {
    pub(crate) world_center:[f32;3],
    pub(crate) rgb:[f32;3],
    // Source packet +0x48 -> PPU live light +0x20. It is a sized
    // sphere, distinct from the independent camera-distance scalar.
    pub(crate) cull_radius:f32,
    pub(crate) camera_gain:f32,
    pub(crate) response:[f32;5],
}
impl FlickerDefinition {
    fn read(mem:&crate::dc::Memory,at:u32)->Result<Self>{
        ensure!((mem.u32(at+4)?,mem.u32(at+0x74)?>>16,mem.u32(at+0xb0)?,mem.u32(at+0xb4)?,
            mem.u32(at+0x78)?,mem.u32(at+0xe0)?,mem.u32(at+0xe4)?)==(0x10,0,0x3000,2,1,0,0),
            "original Temple FlickerLight source class and unscaled cull basis");
        let a=[0xc0,0xc4,0xc8,0xcc].map(|p|mem.f32(at+p)).into_iter().collect::<Result<Vec<_>>>()?;
        let response=[0x7c,0x80,0x84,0x88,0x8c].map(|p|mem.f32(at+p)).into_iter()
            .collect::<Result<Vec<_>>>()?;
        ensure!(response==[45.,45.,0.2,0.04,0.001],"original Temple point light response inputs");
        Ok(Self{camera:super::ShaftDistance::new(a.try_into().unwrap()).context("original Temple light camera cull bounds")?,
            response:response.try_into().unwrap()})
    }
    fn emitted(self,particle:Particle,owner:&[u32;32],eye:[f32;3])->Option<FlickerEmission>{
        use glam::{Quat,Vec3};
        let f=|i:usize|f32::from_bits(particle.regs[i]);
        let q=Quat::from_array([owner[0],owner[1],owner[2],owner[3]].map(f32::from_bits));
        let offset=Vec3::from_array([f(4),f(5),f(6)]);
        let translation=Vec3::from_array([owner[4],owner[5],owner[6]].map(f32::from_bits));
        let scale=Vec3::from_array([owner[8],owner[9],owner[10]].map(f32::from_bits));
        let center=translation+q*(scale*offset);
        let rgb=[f(12),f(13),f(14)];
        if !center.is_finite() || !q.is_normalized() || !rgb.into_iter().all(|c|c.is_finite()&&c>=0.){return None;}
        // CullSPU 0x3298/0x3990: with no joint handle, no projection
        // scale and 0x3000, the sized diagonal columns feed 0x5240.
        // Its radius is length(.5*X + .5*Y); mode 0x3200 instead
        // selects half Z. The type-6 branch copies W unchanged.
        if particle.regs[20]!=0{return None;}
        let basis=[[f(8),0.,0.,0.],[0.,f(9),0.,0.],[0.,0.,f(10),0.],center.extend(1.).to_array()];
        let cull_radius=super::stock_axial_radius(basis,0x3000)?;
        let camera_gain=self.camera.from_points(eye,center.to_array())?;
        Some(FlickerEmission{world_center:center.to_array(),rgb,cull_radius,camera_gain,response:self.response})
    }
}
impl Profile{
    pub(crate) fn read(mem:&crate::dc::Memory,g:u32,e:u32)->Result<Self>{
        ensure!((mem.u32(g+8)?,mem.u32(g+0x10)?,mem.u32(g+0x14)?,
            mem.u32(g+0x18)?,mem.u32(e+4)?,mem.u32(e+0x1c)?)
            ==(2,6,7,94,0,100),"original brazier primary dispatch layout");
        let key=mem.u32(g+0x24)?;
        ensure!(mem.u32(key+20)?==0x07000000,"original brazier uniform rate descriptor");
        let profile=Self{curves:{
            let pointer=mem.u32(g+0x20)?;
            let mut rows=[[0.;24];6];
            for (i,slot) in rows.iter_mut().flatten().enumerate(){*slot=mem.f32(pointer+4*i as u32)?;}
            rows
        },rate:mem.f32(key+4)?,distance:[mem.f32(e+8)?,mem.f32(e+12)?],
            light:FlickerDefinition::read(mem,e+super::EMITTER_BYTES)?};
        ensure!(profile.curves.iter().flatten().all(|v|v.is_finite())
            && profile.rate.to_bits()==0x40555555 && profile.distance==[1.,100.],
            "original brazier primary descriptor ranges");
        Ok(profile)
    }
    fn evaluate(&self,e:&super::Emitter,constants:&[u32],owner:&[u32;32],
        clock:f32,mut particle:Particle,birth:bool)->Result<Particle>{
        ensure!(e.name=="part-temple-brazier-flame" && e.variant==0
            && e.materials.iter().copied().eq(MATERIALS.map(|(_,mat,_)|mat))
            && e.dispatch.each_ref().map(Vec::len)==[27,53]&&constants.len()==94,
            "original brazier primary dispatch ownership");
        let mut vm=super::splash::SprayVm{owner,
            particle:particle.regs,scratch:constants.to_vec(),curves:&self.curves,
            seed:particle.seed,clock,phase_origin:0.};
        vm.execute_flame(&e.dispatch[usize::from(!birth)],e.materials.len() as u16)?;
        particle.regs=vm.particle;
        particle.seed=vm.seed;
        Ok(particle)
    }
    fn flicker(&self,e:&super::Emitter,constants:&[u32],owner:&[u32;32],
        clock:f32,mut particle:Particle,birth:bool)->Result<Particle>{
        ensure!(e.name=="part-temple-brazier-light" && e.variant==0x3000
            && e.materials==[0xabc0e261] && e.dispatch.each_ref().map(Vec::len)==[10,44]
            && constants.len()==94,"original brazier light emitter ownership");
        let mut vm=super::splash::SprayVm{owner,particle:particle.regs,
            scratch:constants.to_vec(),curves:&self.curves,seed:particle.seed,clock,phase_origin:0.};
        vm.execute_flicker(&e.dispatch[usize::from(!birth)])?;
        particle.regs=vm.particle;
        particle.seed=vm.seed;
        Ok(particle)
    }
}
#[derive(Clone,Copy)]
struct Particle{regs:[u32;32],seed:u16}
impl Particle{
    fn new(at:f32,seed:u16,owner:&[u32;32])->Self{
        let mut regs=[0;32];
        regs[..4].copy_from_slice(&owner[..4]);
        regs[8..11].copy_from_slice(&owner[8..11]);
        regs[24]=at.to_bits();
        Self{regs,seed}
    }
}

/// Keep allocation RNG distinct from the per-particle dispatch stream.
/// The old job allocates from the distance-dependent Q8 interval.
pub(crate) struct Live {
    frame:[u32;32],
    position:glam::Vec3,
    started:f64,
    previous:Option<i64>,
    birth:Option<i64>,
    allocation_seed:u16,
    particles:Vec<Particle>,
    flicker:Option<(i64,Particle)>,
    flicker_seed:u16,
}
impl Live {
    pub(crate) fn new(position:[f32;3],rotation:[f32;4],seed:u16,now:f64)->Option<Self>{
        let q=glam::Quat::from_array(rotation);
        let at=glam::Vec3::from_array(position);
        if !at.is_finite() || !q.is_normalized() || !now.is_finite(){return None}
        let mut frame=[0;32];
        frame[..4].copy_from_slice(&rotation.map(f32::to_bits));
        frame[4..7].copy_from_slice(&position.map(f32::to_bits));
        frame[8..11].fill(1f32.to_bits());
        Some(Self{frame,position:at,started:now,previous:None,birth:None,
            allocation_seed:seed,particles:Vec::with_capacity(LIMIT),
            flicker:None,flicker_seed:seed.wrapping_mul(7853).wrapping_add(13849)})
    }

    pub(crate) fn sample(&mut self,group:&super::Group,eye:glam::Vec3,origin:glam::Vec3,now:f64)->Result<()>{
        let profile=group.flame.as_ref().context("native brazier emitter profile")?;
        let e=group.emitters.first().context("native brazier color emitter")?;
        let current=((now-self.started).max(0.)*60.*256.).round() as i64;
        if self.previous.is_some_and(|t|t>=current){return Ok(())}
        let begin=self.previous.unwrap_or(0).max(current.saturating_sub(90*256));
        let range=eye.distance(self.position-origin);
        let [near,far]=profile.distance;
        let rate=profile.rate*((far-range)/(far-near)).clamp(0.,1.);
        let cycle=209715.1875f64;
        let time=|t:i64|(t as f64/256.).rem_euclid(cycle) as f32;
        let present=time(current);
        self.particles.retain(|p|{
            let life=f32::from_bits(p.regs[25]);
            (present-f32::from_bits(p.regs[24])).rem_euclid(cycle as f32)<life
        });
        if rate>0.00001{
            let stride=(256./rate+0.5) as i64;
            let mut next=self.birth.map_or(begin,|b|b+stride).max(begin);
            while self.particles.len()<LIMIT && (next<current || self.birth.is_none()&&next==current){
                let birth=time(next);
                let seeded=Particle::new(birth,self.allocation_seed,&self.frame);
                self.allocation_seed=self.allocation_seed.wrapping_mul(7853).wrapping_add(13849);
                let p=profile.evaluate(e,&group.constants,&self.frame,birth,seeded,true)?;
                self.particles.push(p);
                self.birth=Some(next);
                next+=stride;
            }
        }
        for p in &mut self.particles{
            *p=profile.evaluate(e,&group.constants,&self.frame,present,*p,false)?;
        }
        self.previous=Some(current);
        Ok(())
    }

    /// Singleton light emitter uses its own particle registers and is
    /// independent of the primary material's queue/fog/visible quads.
    /// This yields the inputs for type 6, before the PPU local-light
    /// packing stage. Neither a point-light slot nor photons are assumed.
    pub(crate) fn sample_flicker(&mut self,group:&super::Group,
        world_eye:[f32;3],now:f64)->Result<Option<FlickerEmission>>{
        let profile=group.flame.as_ref().context("native brazier flicker profile")?;
        let emitter=group.emitters.get(1).context("native singleton light emitter")?;
        let q8=((now-self.started).max(0.)*60.*256.).round() as i64;
        let clock=(q8 as f64/256.).rem_euclid(209715.1875) as f32;
        if self.flicker.is_none_or(|(previous,_)|q8>previous){
            let p=match self.flicker {
                Some((_,p))=>profile.flicker(emitter,&group.constants,&self.frame,clock,p,false)?,
                None=>profile.flicker(emitter,&group.constants,&self.frame,0.,
                    Particle::new(0.,self.flicker_seed,&self.frame),true)?,
            };
            self.flicker=Some((q8,p));
        }
        Ok(self.flicker.and_then(|(_,p)|profile.light.emitted(p,&self.frame,world_eye)))
    }

    /// Variant zero follows the unflagged 0x1f0 → 0x550 matrix branch,
    /// not the displaced sphere shell used by 0x200/0x204. The packet's
    /// original quaternion, two size lanes and unshifted center compose
    /// with the active camera basis before the primary vertex program.
    #[cfg(test)]
    pub(crate) fn diagnostic(&self)->(usize,Option<i64>,Option<[f32;3]>){
        (self.particles.len(),self.previous,self.particles.first().map(|p|
            [p.regs[4],p.regs[5],p.regs[6]].map(f32::from_bits)))
    }

    pub(crate) fn rows(&self,camera:&crysirror_scene::Camera,origin:glam::Vec3)
        ->Option<[Vec<(glam::Mat4,[f32;4])>;6]>{
        use glam::{Mat4,Quat,Vec3};
        let eye=Vec3::from_array(camera.eye);
        let look=(Vec3::from_array(camera.target)-eye).try_normalize()?;
        let right=look.cross(Vec3::from_array(camera.up)).try_normalize()?;
        let up=right.cross(look);
        let basis=glam::Mat3::from_cols(right,up,-look);
        let mut rows=std::array::from_fn(|_|Vec::new());
        for p in &self.particles{
            let f=|i:usize|f32::from_bits(p.regs[i]);
            let at=Vec3::new(f(4),f(5),f(6))-origin;
            let size=Vec3::new(f(8),f(9),f(10));
            let q=Quat::from_array([f(0),f(1),f(2),f(3)]);
            let tint=[f(12),f(13),f(14),f(15)];
            if !at.is_finite() || !size.is_finite() || size.min_element()<=0.
                || !q.is_normalized() || !tint.iter().all(|f|f.is_finite())
                || tint[0..3].iter().all(|&c|c<=0.) || (at-eye).dot(look)<=camera.near
            {continue}
            let m=basis*glam::Mat3::from_quat(q)*glam::Mat3::from_diagonal(size);
            let world=Mat4::from_cols(m.x_axis.extend(0.),m.y_axis.extend(0.),m.z_axis.extend(0.),at.extend(1.));
            rows[(p.regs[7]&0xff) as usize].push((world,tint));
        }
        Some(rows)
    }
}

/// The light packet's +0x51 is 1, carried through PPU +0x5d.
/// RuntimeLightList at 0x177580–584 writes Y=(2*1+1)/32.
/// Both bilinearly sampled rows of the original ramp are exactly
/// grayscale value x. Require the corresponding retail FP as well.
pub(crate) fn point_ramp_contract(reader:&dyn crysirror_core::service::AssetReader)->Result<()> {
    let p=Loaded::read(reader,16*1024*1024)?;
    let table=p.directory.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1").context("stock post materials")?
        .payload_offset as usize;
    ensure!(p.u32(table+12)?==1 && p.u32(table+8)?==128,"stock post materials table");
    let material=p.ptr(p.ptr(table+32)?)?;
    let passes=p.ptr(material+16)?;
    let shaders=p.ptr(table+28)?;
    for (mode,length,hash) in [(62,832,0x62272e7412b37bb4),(89,992,0xb8284c437082bbbd)] {
        let row=p.ptr(passes+4*mode)?;
        let state=p.ptr(p.ptr(row+16)?)?;
        ensure!(p.u32(row+4)?==mode as u32 && p.u32(state)?==mode as u32,"stock point pass index");
        let fp=p.ptr(shaders+24*mode+20)?;
        let code=fp+p.u32(fp+16)? as usize;
        ensure!(p.u32(fp)?==length as u32 && p.data.get(code..code+length).context("stock point FP bounds")?
            .iter().fold(0xcbf2_9ce4_8422_2325u64,|hash,b|
                (hash^u64::from(*b)).wrapping_mul(0x0100_0000_01b3))==hash,
            "stock point FP fingerprint");
    }
    let at=p.directory.items.iter().find(|d|d.kind=="VRAM_DESC"
        && p.u32(d.payload_offset as usize+12).ok()==Some(0x134887cd))
        .context("stock light falloff sampler")?.payload_offset;
    let d=crate::texture::VramDesc::read(reader,at)?;
    ensure!((d.width,d.height,d.levels,d.faces,d.remap,d.format)==
        (256,32,9,1,0xaa1b,crate::texture::Format::Argb8)
        && d.name.ends_with("light-falloff.tga/921CB387BF8ADE82.ndb"),"stock point ramp identity");
    let rgba=d.decode(reader,p.directory.texture_base)?;
    ensure!(rgba.rgba[2*256*4..4*256*4].chunks_exact(4).enumerate()
        .all(|(i,rgba)|{let q=i as u8;rgba==[q,q,q,255]}),"stock point ramp's two sampled rows");
    Ok(())
}

pub(crate) fn wgsl(p:&Loaded,vp:usize,fp:usize,pass:usize,tex:u32)->Result<String>{
    ensure!((p.u16(vp)?,p.u32(vp+20)?,p.u32(fp)?,p.u32(fp+20)?,p.u32(pass+16)?)
        ==(11,0,368,2,5),"Temple flame primary shader layout");
    let name=|at|->Result<&str>{
        let b=p.data.get(at..).context("Temple flame parameter name")?;
        let n=b.iter().take(128).position(|&v|v==0).context("Temple flame parameter length")?;
        Ok(std::str::from_utf8(&b[..n])?)
    };
    let row=|i:usize|pass+64+16*i;
    for (i,(slot,class,width,key)) in [
        (4,0,64,"g_mWorld"),(16,0,64,"g_mVP"),
        (0,0x100,16,"g_fogRangeInfo"),(1,0x100,8,"g_fogDensityInfo"),
    ].into_iter().enumerate(){
        let a=row(i);
        ensure!((p.u16(a)?,p.u16(a+6)?,p.u16(a+4)?,name(p.ptr(a+12)?)?)
            ==(slot,class,width,key),"Temple flame program parameter {i}");
    }
    let sampler=row(4);
    let data=p.ptr(sampler+12)?;
    ensure!((p.u16(sampler)?,p.u16(sampler+6)?,p.u32(p.ptr(data)?)?)==(0,0x202,tex),
        "Temple flame original color sampler");
    ensure!([4,8,0xc,0x10,0x1c].into_iter().map(|o|p.u32(data+o)).collect::<Result<Vec<_>>>()?
        ==[0x2703,0x2601,0,0,0x70_0000],"Temple flame original texture filter/transfer");
    let mut constants=BTreeMap::new();
    for (i,(width,offsets)) in [(16,&[6,4,2][..]),(8,&[15][..])].into_iter().enumerate(){
        let reloc=fp+p.u32(fp+24+i*4)? as usize;
        ensure!(p.u16(reloc)? as usize==offsets.len(),"Temple flame uniform relocations");
        for (j,&o) in offsets.iter().enumerate(){
            ensure!(p.u16(reloc+2+j*2)?==o && constants.insert(o as usize*16,(i,width)).is_none(),
                "Temple flame uniform address");
        }
    }
    let mut s=String::from(r#"
struct Particle { world:mat4x4f, tint:vec4f };
struct VertexFrame { vp:mat4x4f, packets:array<Particle,100> };
struct FragmentFrame { fog_params:array<vec4f,2> };
struct V { @builtin(position) pos:vec4f,
    @location(0) t0:vec4f,@location(1) t1:vec4f,@location(2) t2:vec4f };
@group(0) @binding(0) var<uniform> v:VertexFrame;
@group(1) @binding(0) var<uniform> f:FragmentFrame;
@group(1) @binding(1) var flame:texture_2d<f32>;
@group(1) @binding(2) var smp:sampler;
@vertex fn vs_main(@location(0) pos:vec3f,@location(1) uv:vec2f,@location(2) idx:f32)->V{
    let packet=v.packets[u32(idx)];
    if packet.world[3].w==0. {
        return V(vec4f(2.,2.,0.,1.),vec4f(0.),vec4f(0.),vec4f(0.));
    }
    let attr0=vec4f(pos,1.);let attr1=vec4f(uv,0.,1.);let attr4=packet.tint;
    let w=transpose(packet.world);let m=transpose(v.vp);
    let c4=w[0];let c5=w[1];let c6=w[2];
    let c16=m[0];let c17=m[1];let c18=m[2];let c19=m[3];
    var r:array<vec4f,64>;var o:array<vec4f,16>;
"#);
    emit_rsx_vertex_ops(p,vp+p.u32(vp+16)? as usize,11,&mut s,|a|{
        ensure!(matches!(a,0|1|4),"Temple flame vertex input {a}");
        Ok(format!("attr{a}"))
    })?;
    s.push_str(r#"return V(o[0],o[7],o[8],o[9]);}
@fragment fn fs_main(i:V)->@location(0) vec4f{
    var r:array<vec4f,64>;var h:array<vec4f,64>;var cc=vec4f(0.);
"#);
    let start=fp+p.u32(fp+16)? as usize;
    let mut pc=0;
    let mut n=0;
    let mut samples=vec![];
    loop{
        ensure!(pc+16<=368,"Temple flame code bounds");
        let at=start+pc;
        let mut w=[0;4];
        for (i,word) in w.iter_mut().enumerate(){*word=p.u32(at+i*4)?.rotate_left(16);}
        let d=w[0];
        let regs=[w[1],w[2],w[3]];
        let mut next=pc+16;
        let mut k=String::new();
        if regs.iter().any(|w|w&3==2){
            ensure!(next+16<=368,"Temple flame inline constant bounds");
            let a=start+next;
            let mut v=[0.;4];
            for (i,f) in v.iter_mut().enumerate(){*f=f32::from_bits(p.u32(a+4*i)?.rotate_left(16));}
            ensure!(v.into_iter().all(f32::is_finite),"Temple flame inline literal");
            k=match constants.remove(&next){
                Some((i,16))=>format!("f.fog_params[{i}]"),
                Some((i,8))=>format!("vec4f(f.fog_params[{i}].xy,{:?},{:?})",v[2],v[3]),
                None=>format!("vec4f({:?},{:?},{:?},{:?})",v[0],v[1],v[2],v[3]),
                _=>bail!("Temple flame uniform width"),
            };
            next+=16;
        }
        let src=|j:usize|water_fp_source(regs[j],d,j,&k,|a|Ok(match a {
            4..=6=>format!("i.t{}",a-4),
            _=>bail!("Temple flame fragment input {a}"),
        }));
        let x=src(0)?;
        let e=water_fp_expression(d>>24&63,((d>>17)&15) as u8,&x,src,|unit,x|{
            ensure!(unit==0,"Temple flame sampled color input");
            samples.push(pc);
            Ok(format!("textureSample(flame,smp,({x}).xy)"))
        })?;
        store_water_fp(&mut s,e,pc,w)?;
        n+=1;
        pc=next;
        if d&1!=0{
            ensure!(d==0x09000e81,"Temple flame final half register");
            break;
        }
    }
    ensure!(pc==368 && n==16 && samples==[0xc0] && constants.is_empty(),"Temple flame instruction receipt");
    s.push_str("return h[0];}\n");
    let m=naga::front::wgsl::parse_str(&s).map_err(|e|anyhow::anyhow!("{}",e.emit_to_string(&s)))?;
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::SHADER_FLOAT16_IN_FLOAT32).validate(&m)?;
    Ok(s)
}

/// Primary native billboard draw uses the original static quad and one
/// source texture per material. The caller must supply actual optical
/// world transforms/tints from the legacy SPU output; this does not
/// invent particles, material indices, or a separate fake light.
const LIMIT:usize=100;
pub(crate) fn package(shader:&str)->Result<Vec<u8>>{
    use crysirror_scene::program::*;
    let mut bytes=Vec::with_capacity(LIMIT*120);
    for slot in 0..LIMIT{
        for v in super::shaft::STOCK_QUAD{
            bytes.extend(v.into_iter().chain([slot as f32]).flat_map(f32::to_le_bytes));
        }
    }
    let end=bytes.len() as u32;
    for slot in 0..LIMIT as u32{
        bytes.extend(super::shaft::STOCK_QUAD_INDICES.into_iter().map(|j|4*slot+j).flat_map(u32::to_le_bytes));
    }
    encode_package(&ProgramPackage{
        vertex:shader.into(),fragment:shader.into(),skin:None,vertex_count:(4*LIMIT) as u32,
        indices:Some([end,bytes.len() as u32]),
        streams:vec![VertexStream{stride:24,bytes:[0,end],attributes:vec![
            Attribute{location:0,offset:0,format:AttributeFormat::Float32x3},
            Attribute{location:1,offset:12,format:AttributeFormat::Float32x2},
            Attribute{location:2,offset:20,format:AttributeFormat::Float32x1}
        ]}],
        bindings:vec![
            BindingLayout::Uniform{group:0,binding:0,size:(4+5*LIMIT) as u32},
            BindingLayout::Uniform{group:1,binding:0,size:2},
            BindingLayout::Texture{group:1,binding:1,dim:TextureKind::D2,sample:TextureSample::Float},
            BindingLayout::Sampler{group:1,binding:2,comparison:false},
        ],
    },&bytes)
}

pub(crate) fn packet(
    package:&str,texture:&str,vp:glam::Mat4,particles:&[(glam::Mat4,[f32;4])],
    registers:crate::render_settings::Uc1MistRegisters
)->Result<Option<crysirror_scene::program::ProgramSpec>>{
    use crysirror_scene::program::*;
    if particles.is_empty(){return Ok(None)}
    ensure!(particles.len()<=LIMIT && vp.is_finite(),"Temple flame original packet bounds");
    let n=particles.len();
    let mut vertex=Vec::with_capacity(4*(4+5*LIMIT));
    vertex.extend(vp.to_cols_array());
    for (world,tint) in particles{
        ensure!(world.is_finite() && world.w_axis.w==1. && tint.iter().all(|f|f.is_finite()),
            "Temple flame finite native output packet");
        vertex.extend(world.to_cols_array());
        vertex.extend(*tint);
    }
    vertex.resize(vertex.len()+20*(LIMIT-n),0.);
    let frag=[registers.fog_range,registers.fog_density];
    ensure!(frag.iter().flatten().all(|f|f.is_finite()),"Temple flame native fog");
    let additive=BlendComponent{src:Factor::One,dst:Factor::One,op:BlendOp::Add};
    Ok(Some(ProgramSpec{
        package:package.to_owned(),
        uniforms:vec![
            UniformData{group:0,binding:0,words:vertex.into_iter().map(f32::to_bits).collect()},
            UniformData{group:1,binding:0,words:frag.into_iter().flatten().map(f32::to_bits).collect()},
        ],
        textures:vec![TextureData{group:1,binding:1,image:Some(texture.to_owned()),scene:None,
            srgb:true,fallback:[0.;4],bottom_up:true}],
        samplers:vec![SamplerSpec{group:1,binding:2,mag:Filter::Linear,min:Filter::Linear,
            mip:Filter::Linear,address:[Address::Repeat;3],compare:None,anisotropy:1}],
        state:ProgramState{blend:Some([additive;2]),write_mask:7,depth_compare:Compare::LessEqual,
            depth_write:false,cull:Cull::None,depth_bias:0,depth_bias_slope:0.},
        queue:3000,shared: Vec::new(), skin:None,
    }))
}

#[cfg(all(test,feature="runtime"))]
#[test]
#[ignore="mounts stock Temple particle code, its six RSX textures and authored dispatch tables"]
fn uc1_temple_flame_primary_original_assets()->Result<()>{
    use crate::uc1_particles::{self as p,Sampler};
    use crysirror_core::vfs::VfsProvider;
    let main=std::path::PathBuf::from(std::env::var_os("ND_UC1_MAIN").context("set ND_UC1_MAIN")?);
    let bank=p::Bank::parse(&std::fs::read(main.join("dc1/particles.bin"))?)?;
    let group=bank.group(GROUP).context("original Temple brazier flame group")?;
    let [color,light]=group.emitters.as_slice()else{bail!("original Temple fire splits color/light")};
    let profile=group.flame.as_ref().context("native brazier dispatch profile")?;
    let expected=MATERIALS.map(|(_,mat,_)|mat);
    assert_eq!((color.name.as_str(),color.variant,color.materials.as_slice(),color.dispatch.each_ref().map(Vec::len)),
        ("part-temple-brazier-flame",0,expected.as_slice(),[27,53]));
    assert_eq!((light.name.as_str(),light.variant,light.materials.as_slice()),
        ("part-temple-brazier-light",0x3000,&[0xabc0e261][..]));
    // Independently executing the real SPU rows against the mounted
    // offsets yields the birth packet and the original register updates
    // below. This is a seeded phase receipt, not a GPU screenshot or
    // an assertion that global RNG ordering matches an entire frame.
    let mut owner=[0;32];
    owner[3]=1f32.to_bits();
    owner[4..7].copy_from_slice(&[0.07680000f32,6.01170015,-33.33649826].map(f32::to_bits));
    owner[8..11].fill(1f32.to_bits());
    let mut particle=profile.evaluate(color,&group.constants,&owner,1.,
        Particle::new(1.,0xffff,&owner),true)?;
    let near=|a:f32,b:f32|assert!((a-b).abs()<0.00003,"legacy flame lane {a} vs source {b}");
    assert_eq!((particle.regs[7]&0xff,particle.seed),(5,0x9706));
    for (i,v) in [0.3215703,7.3010678,-32.9393539].into_iter().enumerate(){
        near(f32::from_bits(particle.regs[4+i]),v);
    }
    near(f32::from_bits(particle.regs[25]),61.3604736);
    for (t,seed,scale,rgb) in [
        (0.25,0x3642,[1.394334,0.4134035],[0.4414685,0.0784078,0.0207508]),
        (1.,0x9ebe,[1.3059999,0.3872813],[1.726856,0.3562785,0.0871779]),
        (2.,0x2c7a,[1.4161937,0.5604335],[3.3454638,0.9798751,0.1837204]),
    ]{
        particle=profile.evaluate(color,&group.constants,&owner,1.+t,particle,false)?;
        assert_eq!((particle.regs[7]&0xff,particle.seed),(5,seed));
        for (i,v) in scale.into_iter().enumerate(){near(f32::from_bits(particle.regs[8+i]),v);}
        for (i,v) in rgb.into_iter().enumerate(){near(f32::from_bits(particle.regs[12+i]),v);}
    }
    // The independent flicker stream has real conditional jumps and two
    // RNG lanes. Retain their exact package output before a light can
    // be submitted at the receiver's separately attested transform.
    let mut flicker=profile.flicker(light,&group.constants,&owner,1.,
        Particle::new(1.,0x1234,&owner),true)?;
    assert_eq!((flicker.regs[5],flicker.regs[8],flicker.regs[12]),
        (1.5f32.to_bits(),15f32.to_bits(),2f32.to_bits()));
    // Original cull variant 0x3000 emits a type-6 light packet, not a
    // sprite. It supplies world xyz and an independent camera gain;
    // the PPU's authored attenuation fields are not the animated size.
    let base=profile.light.emitted(flicker,&owner,[0.0768,7.51170015,-33.33649826])
        .context("original flame local light receipt")?;
    assert_eq!(base.world_center,[0.0768,7.51170015,-33.33649826]);
    // Independent execution of the original 0x5240 instruction
    // block with two 15m basis lengths yields this verified W.
    near(base.cull_radius,10.6066017);
    assert_eq!((base.rgb,base.camera_gain,base.response),([2.,0.4,0.01],0.,[45.,45.,0.2,0.04,0.001]));
    let f=|d:f32|profile.light.emitted(flicker,&owner,
        [base.world_center[0]+d,base.world_center[1],base.world_center[2]]).unwrap().camera_gain;
    for (distance,gain) in [(8.,1.),(9.,0.5),(10.,1.),(15.,0.5),(20.,1.),(21.,0.)] {near(f(distance),gain);}
    for (t,seed,packed,radius,color) in [
        (0.25,0x072c,0x3619,15.0109901,[1.8692443,0.3738489,0.0093462]),
        (1.,0x4924,0xbe66,15.0184813,[1.9292613,0.3858523,0.0096463]),
        (2.,0xb81c,0x79f7,15.0066261,[1.3518076,0.2703615,0.006759]),
    ]{
        flicker=profile.flicker(light,&group.constants,&owner,1.+t,flicker,false)?;
        assert_eq!((flicker.seed,(flicker.regs[19]>>16) as u16),(seed,packed));
        near(f32::from_bits(flicker.regs[8]),radius);
        for (i,v) in color.into_iter().enumerate(){near(f32::from_bits(flicker.regs[12+i]),v);}
    }
    let archive=crate::adapter::tests::installed_archive_at(&main,"uc1-temple-flame","pak19.psarc")?;
    point_ramp_contract(archive.open("post.pak")?.as_ref())?;
    let reader=archive.open("particle.pak")?;
    let asset=Loaded::read(reader.as_ref(),32*1024*1024)?;
    let table=asset.directory.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1").context("particle material table")?;
    let materials=p::materials(&asset,table.payload_offset as usize,&expected.into_iter().collect())?;
    assert_eq!(materials.len(),6);
    let mut code=None;
    for (name,mat,file) in MATERIALS {
        let m=materials.get(&mat).context("physical flame material")?;
        let primary=m.passes.iter().find(|row|row.draw_mode==0).context("real primary")?;
        assert_eq!(primary.samplers.get(&0),Some(&Sampler::Material(file)));
        let s=primary.flame_wgsl.as_deref().context("translated primary shader")?;
        if let Some(prev)=code { assert_eq!(s,prev); } else { code=Some(s); }
        assert_eq!(p::native_particle_texture(&asset,reader.as_ref(),file,name,[128,128],8)?.levels,8);
    }
    let blob=package(code.context("real flame primary")?)?;
    let (out,_)=crysirror_scene::program::decode_package(&blob)?;
    assert_eq!((out.vertex_count,out.indices),(400,Some([9600,12000])));
    eprintln!("Original Temple flame: exact separate color and light emitters, six authored BC samplers, all six primary 11/368 RSX programs translated and validated");
    Ok(())
}
