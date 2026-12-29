// SPDX-License-Identifier: MPL-2.0
//! Translation of BCUS98103's stock 126 shaft vertex and fragment programs.
//! This only preserves shader arithmetic and the binding ABI. The stock
//! emitter scheduler and live renderer-owned resources gate publication.
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use std::fmt::Write;

fn literal(v: [f32; 4]) -> Result<String> {
    ensure!(v.iter().all(|x| x.is_finite()), "nonfinite UC1 shaft constant");
    Ok(format!("vec4<f32>({:?},{:?},{:?},{:?})", v[0],v[1],v[2],v[3]))
}

pub(super) fn wgsl(p: &crate::mesh::Loaded, vp: usize, fp: usize, pass: usize) -> Result<String> {
    use crate::water_program::{emit_rsx_vertex_ops, store_water_fp, water_fp_expression, water_fp_source};
    let n = p.u16(vp)? as usize;
    let vbase = vp + p.u32(vp+16)? as usize;
    let length = p.u32(fp)? as usize;
    let fbase = fp + p.u32(fp+16)? as usize;
    ensure!((n,length,p.u32(vp+20)?,p.u32(fp+20)?,p.u32(pass+16)?) == (50,0x650,2,9,25),
        "UC1 shaft 126 layout");
    let mut source = String::from(r#"
struct ShaftVertexGlobals {
    world: mat4x4<f32>, vp: mat4x4<f32>, view: mat4x4<f32>,
    eye: vec4<f32>, clock: vec4<f32>, tint: vec4<f32>, radial: vec4<f32>,
    color: vec4<f32>,
};
struct ShaftVaryings {
    @builtin(position) pos: vec4<f32>,
    @location(0) col0: vec4<f32>,
    @location(1) t0: vec4<f32>, @location(2) t1: vec4<f32>,
    @location(3) t2: vec4<f32>, @location(4) t3: vec4<f32>,
    @location(5) t4: vec4<f32>, @location(6) t5: vec4<f32>,
    @location(7) t6: vec4<f32>, @location(8) t7: vec4<f32>,
};
@group(0) @binding(0) var<uniform> g: ShaftVertexGlobals;
@vertex fn vs_main(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>) -> ShaftVaryings {
    let attr0=vec4<f32>(pos,1.); let attr1=vec4<f32>(uv,0.,1.); let attr4=g.color;
    var r: array<vec4<f32>,64>;
    var o: array<vec4<f32>,16>;
    let world=transpose(g.world); let vp=transpose(g.vp); let view=transpose(g.view);
    let c4=world[0]; let c5=world[1]; let c6=world[2]; let c7=world[3];
    let c16=vp[0]; let c17=vp[1]; let c18=vp[2]; let c19=vp[3];
    let c20=g.eye; let c22=g.clock; let c258=view[2]; let c466=g.radial; let c467=g.tint;
"#);
    let name = |at| -> Result<&str> {
        let bytes = p.data.get(at..).context("UC1 shaft semantic pointer")?;
        let len = bytes.iter().take(128).position(|b|*b==0).context("UC1 shaft semantic name")?;
        Ok(std::str::from_utf8(&bytes[..len])?)
    };
    for (i, (slot, class, width, semantic)) in [
        (4,0,64,"g_mWorld"), (256,1,64,"ViewMat"),(16,0,64,"g_mVP"),
        (20,0,16,"g_vCameraPosition"), (22,0,4,"g_time"), (467,0,12,"g_particleTint"),
        (466,1,16,"radialLength"), (465,2,4,"g_fDepthBlend"),
        (464,2,4,"g_fTransparencyDustTile"), (463,2,16,"g_fTransparencyFogScroll"),
        (462,2,16,"g_fTransparencyDustScroll"),
    ].into_iter().enumerate() {
        let row=pass+0x40+16*i;
        ensure!((p.u16(row)?,p.u16(row+6)?,p.u16(row+4)?)==(slot,class,width), "UC1 shaft vertex binding {i}");
        ensure!(name(p.ptr(row + if class==1 {8}else{12})?)?==semantic, "UC1 shaft vertex semantic {i}");
        if class==2 {
            let mut lanes=[0.;4];
            let offset=p.ptr(row+8)?;
            for (j,lane) in lanes[..usize::from(width/4)].iter_mut().enumerate() { *lane=p.f32(offset+j*4)?; }
            writeln!(source,"let c{slot}={};",literal(lanes)?)?;
        }
    }
    let values=(vp+24+2*4+15)&!15;
    for (i, slot) in [461,460].into_iter().enumerate() {
        ensure!(p.u32(vp+24+i*4)?==slot, "UC1 shaft stock inline slot");
        let at=values+i*16;
        let lanes=[p.f32(at)?,p.f32(at+4)?,p.f32(at+8)?,p.f32(at+12)?];
        writeln!(source,"let c{slot}={};",literal(lanes)?)?;
    }
    emit_rsx_vertex_ops(p,vbase,n,&mut source,|input| {
        ensure!(matches!(input,0|1|4),"UC1 shaft vertex attribute {input}");
        Ok(format!("attr{input}"))
    })?;
    source.push_str("return ShaftVaryings(o[0],o[1],o[7],o[8],o[9],o[10],o[11],o[12],o[13],o[14]);}\n");
    let mut patches=BTreeMap::new();
    for (slot,(semantic,selector,width, offset_check)) in [
        ("g_vScreenSizeParam",0,16,&[0x360][..]),
        ("g_shadowParameters[0]",0,16,&[0x3a0]),
        ("g_shadowParameters[1]",16,16,&[0x240]),
        ("g_shadowParameters[3]",48,16,&[0x200]),
        ("g_shadowParameters[4]",64,16,&[0x1e0]),
        ("g_shadowParameters[5]",80,16,&[0x1a0]),
        ("g_worldToViewMatrixZ",0,16,&[0x220]),
        ("g_fogRangeInfo",0,16,&[0x410,0x1c0,0x180]),
        ("g_fogDensityInfo",0,8,&[0x5c0]),
    ].into_iter().enumerate() {
        let row=pass+0x40+(11+slot)*16;
        let class=if matches!(slot,0|6) {0x101}else{0x100};
        ensure!((p.u16(row)? as usize,p.u16(row+2)?,p.u16(row+4)?,p.u16(row+6)?)==(slot,selector,width,class),
            "UC1 shaft fragment binding {slot}");
        ensure!(name(p.ptr(row+12)?)?==semantic,"UC1 shaft fragment semantic {slot}");
        if class==0x100 {
            let want=match slot {1..=5=>0x55,7=>0x56,8=>0x58,_=>unreachable!()};
            ensure!(p.u32(row+8)?==want, "UC1 shaft renderer block {slot}");
        }
        let offsets=fp+p.u32(fp+24+slot*4)? as usize;
        ensure!(usize::from(p.u16(offsets)?)==offset_check.len(),"UC1 shaft immediate count");
        for (j,expected) in offset_check.iter().copied().enumerate() {
            let at=usize::from(p.u16(offsets+2+j*2)?)*16;
            ensure!(at==expected && patches.insert(at,(slot,width)).is_none(),"UC1 shaft immediate relocation");
        }
    }
    source.push_str(r#"
struct ShaftFragmentGlobals { k: array<vec4<f32>,9>, fragment_xy_rsx:vec4<f32> };
@group(1) @binding(0) var<uniform> frag: ShaftFragmentGlobals;
"#);
    // This original shader uses a depth compare on T12, not a lookup of
    // a colour visibility mask. The retail allocator writes RSX ZFUNC=6
    // (0x206, GEQUAL in stored-depth operand order) at 0x8c558/0x8c560.
    // WGPU specifies the check in reference-depth operand order (LEQUAL).
    // T14 is instead the ordinary alpha-bearing primary-depth image.
    for unit in [0u32,1,12,14,15] {
        let (texture, sampler) = if unit == 12 {
            ("texture_depth_2d", "sampler_comparison")
        } else { ("texture_2d<f32>", "sampler") };
        writeln!(source,"@group(1) @binding({}) var tex{unit}:{texture};",1+unit*2)?;
        writeln!(source,"@group(1) @binding({}) var smp{unit}:{sampler};",2+unit*2)?;
    }
    source.push_str(r#"
@fragment fn fs_main(i:ShaftVaryings)->@location(0) vec4<f32> {
    var r:array<vec4<f32>,64>; var h:array<vec4<f32>,64>; var cc=vec4<f32>(0.);
    let xy=frag.fragment_xy_rsx;
    let window=vec4<f32>(fma(i.pos.xy,xy.xy,xy.zw),i.pos.zw);
"#);
    let mut count=0; let mut fetches=0; let mut pc=0;
    loop {
        ensure!(pc+16<=length,"UC1 shaft missing FP end");
        count+=1;
        let at=fbase+pc;
        let w=[p.u32(at)?,p.u32(at+4)?,p.u32(at+8)?,p.u32(at+12)?].map(|x|x.rotate_left(16));
        let [dst,a,b,c]=w;
        let reg=[a,b,c];
        let mut next=pc+16;
        let mut constant=String::new();
        if reg.iter().any(|x|x&3==2) {
            ensure!(next+16<=length,"UC1 shaft constant bounds");
            let at=fbase+next;
            let lanes=[p.u32(at)?,p.u32(at+4)?,p.u32(at+8)?,p.u32(at+12)?]
                .map(|x|f32::from_bits(x.rotate_left(16)));
            constant=match patches.remove(&next) {
                Some((slot,16))=>format!("frag.k[{slot}]"),
                Some((slot,8))=>format!("vec4<f32>(frag.k[{slot}].xy,{:?},{:?})",lanes[2],lanes[3]),
                Some(_)=>anyhow::bail!("UC1 shaft patch width"),
                None=>literal(lanes)?,
            };
            next+=16;
        }
        let operand=|slot| water_fp_source(reg[slot],dst,slot,&constant,|attr|Ok(match attr {
             0=>"window".into(), 1=>"i.col0".into(), x @ 4..=11=>format!("i.t{}",x-4),
             _=>anyhow::bail!("UC1 shaft unsupported fragment attribute {attr}"),
        }));
        let x=operand(0)?;
        let expr=water_fp_expression(dst>>24&63,((dst>>17)&15)as u8,&x,operand,|unit,coord| {
            ensure!(matches!(unit,0|1|12|14|15),"UC1 shaft unexpected texture unit");
            fetches+=1;
            if unit == 12 {
                ensure!(pc==0x3f0 && (dst>>9)&15==1,"unexpected UC1 shadow result lane");
                Ok(format!("vec4<f32>(textureSampleCompare(tex12,smp12,({coord}).xy,({coord}).z))"))
            } else {
                Ok(format!("textureSample(tex{unit},smp{unit},({coord}).xy)"))
            }
        })?;
        store_water_fp(&mut source,expr,pc,w)?;
        pc=next;
        if dst&1!=0 {
            ensure!(dst == 0x0900_0e81,"UC1 shaft final H0 RGB mask");
            break;
        }
    }
    ensure!(pc==length && count==79 && fetches==13 && patches.is_empty(),"UC1 shaft FP translation coverage");
    source.push_str("return h[0];}\n");
    let module=naga::front::wgsl::parse_str(&source)
        .map_err(|e|anyhow::anyhow!("{}",e.emit_to_string(&source)))?;
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::SHADER_FLOAT16_IN_FLOAT32)
        .validate(&module).map_err(|e|anyhow::anyhow!("{}",e.emit_to_string(&source)))?;
    Ok(source)
}


/// Original immediate axial quad (0x48f940..0x48f97c copies 224 B
/// from 0x10059c50). The original stride is 56 bytes; retain only
/// Float3 position and Float2 UV, the two lanes consumed by shader 126.
/// COL0 does not come from those rows: the PPU emits it as a 4-float
/// constant vertex attribute at 0x494260..0x49427c.
pub(crate) const STOCK_QUAD: [[f32; 5]; 4] = [
    [ 0.5,  0.5, 0., 1., 1.],
    [ 0.5, -0.5, 0., 1., 0.],
    [-0.5, -0.5, 0., 0., 0.],
    [-0.5,  0.5, 0., 0., 1.],
];

/// A PS3 RSX_QUADS draw becomes two triangles along original 0→2.
pub(crate) const STOCK_QUAD_INDICES: [u32; 6] = [0, 1, 2, 0, 2, 3];

pub(crate) fn stock_constant_color([r,g,b,a]: [f32; 4], visibility: f32) -> Option<[f32; 4]> {
    // PPU 0x4941c0..0x494200: preserve RGB, multiply alpha by the
    // cull-job visibility at packet+8 before writing constant COL0.
    let color = [r,g,b,a * visibility];
    color.into_iter().all(f32::is_finite).then_some(color)
}

/// Class-5 `radialLength` row at 0x100aea8c reads local attributes +64.
/// PPU 0x493de8/0x493e04..08 copies cull packet +80 to that slot.
/// SPU ordinary non-bone path 0x33d0..0x33e8 halves particle +32 XYZ
/// and clears W before packet +80 is written at 0x444c.
pub(crate) fn stock_radial_length(size: [f32; 3]) -> [f32; 4] {
    [0.5*size[0],0.5*size[1],0.5*size[2],0.]
}

pub(crate) fn package(wgsl: &str) -> Result<Vec<u8>> {
    use crysirror_scene::program::*;
    let mut bindings=vec![
        BindingLayout::Uniform{group:0,binding:0,size:17},
        BindingLayout::Uniform{group:1,binding:0,size:10},
    ];
    for unit in [0,1,12,14,15] {
        let depth=unit==12;
        bindings.push(BindingLayout::Texture {
            group:1,binding:1+unit*2,dim:TextureKind::D2,
            sample:if depth {TextureSample::Depth} else {TextureSample::Float},
        });
        bindings.push(BindingLayout::Sampler {group:1,binding:2+unit*2,comparison:depth});
    }
    let mut buf=Vec::from_iter(STOCK_QUAD.into_iter().flatten().flat_map(f32::to_le_bytes));
    let end=buf.len() as u32;
    buf.extend(STOCK_QUAD_INDICES.into_iter().flat_map(u32::to_le_bytes));
    encode_package(&ProgramPackage {
        vertex:wgsl.into(),fragment:wgsl.into(),bindings,skin:None,
        vertex_count:4,indices:Some([end,buf.len() as u32]),streams:vec![VertexStream {
            stride:20,bytes:[0,end],attributes:vec![
                Attribute{location:0,format:AttributeFormat::Float32x3,offset:0},
                Attribute{location:1,format:AttributeFormat::Float32x2,offset:12},
            ],
        }],
    }, &buf)
}

pub(crate) struct RegisterFrame {
    pub(crate) canvas:[u32;2],
    pub(crate) camera:crysirror_scene::Camera,
    pub(crate) world:[[f32;4];4],
    pub(crate) seconds:f32,
    pub(crate) tint:[f32;4],
    pub(crate) radial:[f32;4],
    pub(crate) color:[f32;4],
    pub(crate) fog:([f32;4],[f32;2]),
    pub(crate) shadows:[[f32;4];6],
}
impl RegisterFrame {
    pub(crate) fn spec(self, package:String, files:[String;2], gradient_clamped:bool) -> Result<crysirror_scene::program::ProgramSpec> {
        use crysirror_scene::program::*;
        use glam::{Mat4,Vec3};
        let [w,h]=self.canvas.map(|v|v as f32);
        ensure!(w>0. && h>0. && self.camera.orthographic.is_none(), "UC1 shaft primary lens");
        let camera=self.camera;
        let [ex,ey,ez]=camera.eye;
        let view=Mat4::look_at_rh(Vec3::from_array(camera.eye),Vec3::from_array(camera.target),Vec3::from_array(camera.up));
        let vp=camera.projection(w/h)*view;
        let eye_z=view.transpose().z_axis.to_array().map(|x|-x);
        let (range, density)=self.fog;
        let sh=self.shadows;
        let globals=self.world.into_iter().flatten()
            .chain(vp.to_cols_array()).chain(view.to_cols_array())
            .chain([ex,ey,ez,1., self.seconds,0.,0.,0.])
            .chain(self.tint).chain(self.radial).chain(self.color)
            .collect::<Vec<_>>();
        let fragments=[[1./w,1./h,-1./w,-1./h],sh[0],sh[1],sh[3],sh[4],sh[5],eye_z,range,
            [density[0],density[1],0.,0.],[1.,-1.,0.,h]];
        ensure!(globals.len()==68 && globals.iter().chain(fragments.iter().flatten()).all(|v|v.is_finite()),
            "UC1 shaft native constant rows");
        let uniforms=vec![UniformData{group:0,binding:0,words:globals.into_iter().map(f32::to_bits).collect()},
            UniformData{group:1,binding:0,words:fragments.into_iter().flatten().map(f32::to_bits).collect()}];
        let mut textures=Vec::new();
        let mut samplers=Vec::new();
        let [noise,gradient]=files;
        for (unit,image,scene) in [
            (0,Some(noise),None),(1,Some(gradient),None),(12,None,Some(SceneTexture::NativeSunAtlasDepth)),
            (14,None,Some(SceneTexture::CameraDepthAlpha)),(15,None,Some(SceneTexture::NativeSunAtlasLookup)),
        ] {
            textures.push(TextureData{group:1,binding:1+2*unit,image,srgb:unit==1,
                fallback:[0.;4],scene,bottom_up:unit<2});
            let edge=if unit>=12 || unit==1&&gradient_clamped {Address::Clamp}else{Address::Repeat};
            let filter=if unit==14 {Filter::Nearest}else{Filter::Linear};
            samplers.push(SamplerSpec{group:1,binding:2+2*unit,mag:filter,min:filter,mip:filter,
                address:[edge;3],compare:(unit==12).then_some(Compare::LessEqual),anisotropy:1});
        }
        let add=BlendComponent{src:Factor::One,dst:Factor::One,op:BlendOp::Add};
        let spec=ProgramSpec{package, uniforms, textures, samplers,
            state:ProgramState{blend:Some([add;2]),write_mask:7,depth_compare:Compare::LessEqual,
                depth_write:false,cull:Cull::None,depth_bias:0,depth_bias_slope:0.},
            queue:3000,shared: Vec::new(), skin:None};
        spec.validate()?;
        Ok(spec)
    }
}

#[test]
fn shaft_native_quad_and_constant_color_preserve_original_axes_and_alpha() {
    let [a,b,c,d] = STOCK_QUAD;
    assert_eq!((a[3],a[4],b[3],b[4],c[3],c[4],d[3],d[4]),(1.,1.,1.,0.,0.,0.,0.,1.));
    assert_eq!(STOCK_QUAD_INDICES,[0,1,2,0,2,3]);
    assert_eq!(stock_radial_length([3.,20.,4.]),[1.5,10.,2.,0.]);
    assert_eq!(stock_constant_color([1.,0.25,0.75,0.5],0.125),Some([1.,0.25,0.75,0.0625]));
    assert!(stock_constant_color([0.;4],f32::NAN).is_none());
}

#[test]
fn shaft_native_package_declares_real_depth_lookup_and_camera_depth() -> Result<()> {
    use crysirror_scene::program::*;
    let package=package("retail shader comes from pak in mounted test")?;
    let (package,bytes)=decode_package(&package)?;
    assert_eq!(package.vertex_count,4);
    assert_eq!(package.indices,Some([80,104]));
    assert_eq!(bytes[80..104],STOCK_QUAD_INDICES.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>());
    assert_eq!(package.bindings.iter().filter_map(|b|match b {
        BindingLayout::Texture{binding,sample,..}=>Some((*binding,*sample)), _=>None,
    }).collect::<Vec<_>>(),[(1,TextureSample::Float),(3,TextureSample::Float),(25,TextureSample::Depth),
        (29,TextureSample::Float),(31,TextureSample::Float)]);
    let frame=RegisterFrame{canvas:[1280,720],camera:crysirror_scene::Camera{
        eye:[0.,0.,4.],target:[0.;3],up:[0.,1.,0.],fov_y_degrees:45.,near:0.5,far:100.,orthographic:None
    },world:glam::Mat4::IDENTITY.to_cols_array_2d(),seconds:1.1,tint:[1.,0.5,1.,0.],
        radial:stock_radial_length([3.,20.,4.]),color:[1.,0.75,0.5,0.6],
        fog:([5.,6.,1.,0.],[0.2,0.8]),shadows:[[1.,2.,3.,4.];6]};
    let spec=frame.spec("p".into(),["noise".into(),"gradient".into()],true)?;
    assert_eq!(spec.uniforms[0].words[60..68].iter().copied().map(f32::from_bits).collect::<Vec<_>>(),
        [1.5,10.,2.,0.,1.,0.75,0.5,0.6]);
    assert_eq!(spec.uniforms[1].words[36..40].iter().copied().map(f32::from_bits).collect::<Vec<_>>(),[1.,-1.,0.,720.]);
    assert_eq!(spec.textures[2].scene,Some(SceneTexture::NativeSunAtlasDepth));
    assert_eq!(spec.textures[3].scene,Some(SceneTexture::CameraDepthAlpha));
    assert_eq!(spec.textures[4].scene,Some(SceneTexture::NativeSunAtlasLookup));
    assert_eq!(spec.samplers[2].compare,Some(Compare::LessEqual));
    assert_eq!(spec.samplers[3].min,Filter::Nearest);
    assert_eq!(spec.samplers[4].min,Filter::Linear);
    Ok(())
}

#[test]
#[ignore = "requires original mounted UC1 EBOOT state and geometry"]
fn shaft_native_quad_equals_all_original_immediate_vertex_positions_and_uvs() -> Result<()> {
    let main = std::path::PathBuf::from(std::env::var_os("ND_UC1_MAIN").context("set ND_UC1_MAIN")?);
    let eboot = std::fs::read(main.join("../../EBOOT.elf"))?;
    let f = |o:usize| -> Result<f32> {
        Ok(f32::from_be_bytes(eboot.get(o..o+4).context("original quad byte")?.try_into()?))
    };
    let base = 0x7c0000 + 0x59c50;
    for (i, expected) in STOCK_QUAD.into_iter().enumerate() {
        let v = base + i*56;
        let got = [f(v)?,f(v+4)?,f(v+8)?,f(v+48)?,f(v+52)?];
        assert_eq!(got.map(f32::to_bits),expected.map(f32::to_bits));
    }
    Ok(())
}

/// The original T15 image is four RGBA32F texels in one row, with three
/// per-frame storage slots. Each texel is copied unchanged from one of the
/// first four 80-byte lighting records at 0x49b2e8..0x49b348.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShadowMatrixLookup(pub(crate) [[f32;4];4]);

#[allow(dead_code)]
impl ShadowMatrixLookup {
    /// Stock normal four-cascade path (0x8e704..0x8e79c, 0x8f240..0x8f3d8).
    /// `fit` contains the pre-atlas affine transform for each shadow camera,
    /// in order [scale_x, offset_x, scale_y, offset_y]. The four native atlas
    /// rows, from 0x10010e98, are [sx, cx, sy, cy]. The negative Y multiplier
    /// is the original RSX texture-coordinate orientation, not a host flip.
    pub(crate) fn build(fit: [[f32; 4]; 4]) -> Option<Self> {
        const ATLAS: [[f32; 4]; 4] = [
            [0.25, 0.25, -0.25, 0.25],
            [0.25, 0.75, -0.25, 0.25],
            [0.25, 0.25, -0.25, 0.75],
            [0.25, 0.75, -0.25, 0.75],
        ];
        let rows = std::array::from_fn(|i| {
            let [a, b, c, d] = ATLAS[i];
            let [sx, ox, sy, oy] = fit[i];
            // 0x8f26c/2a0/2c0/2fc pull the four atlas lanes from
            // stack +368+i*16. The fitted row from the preceding
            // 0x164ba8 call is the *other* source, at stack +176.
            // First convert the local offsets to texture units, then
            // translate to the quadrant centres.
            [a * sx, a.mul_add(ox, b), c * sy, c.mul_add(oy, d)]
        });
        rows.iter().flatten().all(|v| v.is_finite()).then_some(Self(rows))
    }
}

#[test]
fn shaft_native_shadow_matrix_lookup_maps_native_cascade_rows() {
    // Asymmetric inputs reject an XY swap, reflected sign or transposition.
    let fit = [
        [2., 1., 4., -1.],
        [3., 2., 5., -2.],
        [4., 3., 6., -3.],
        [5., 4., 7., -4.],
    ];
    assert_eq!(ShadowMatrixLookup::build(fit), Some(ShadowMatrixLookup([
        [0.5, 0.5, -1., 0.5],
        [0.75, 1.25, -1.25, 0.75],
        [1., 1., -1.5, 1.5],
        [1.25, 1.75, -1.75, 1.75],
    ])));
    let mut invalid = fit;
    invalid[2][3] = f32::INFINITY;
    assert!(ShadowMatrixLookup::build(invalid).is_none());
}

/// Stock sunlight camera's authored orientation (0x166b28,0x166bc8,
/// 0x166cc4,0x166d58). The PS3 uses projected world X, not a world-Y
/// look-at basis. No guessed auxiliary axis is substituted for a singular
/// direction; a valid live fallback must come from the original caller.
#[allow(dead_code)]
pub(crate) fn shadow_light_basis(sun_direction: [f32; 3]) -> Option<[[f32; 3]; 3]> {
    let unit = |x: [f32; 3]| -> Option<[f32; 3]> {
        let [a, b, c] = x;
        let square = (a*a + b*b) + c*c;
        if !square.is_finite() || square <= 0. { return None; }
        let inverse = square.sqrt().recip();
        let result = x.map(|v| v * inverse);
        result.iter().all(|v| v.is_finite()).then_some(result)
    };
    // The caller normalizes sunlight direction at 0x8e8c4..0x8e91c.
    let forward = unit(sun_direction)?.map(|v| -v);
    let side = unit(std::array::from_fn(|i| {
        let e = if i == 0 { 1. } else { 0. };
        e - forward[i]*forward[0]
    }))?;
    let up = unit(std::array::from_fn(|i| {
        let (j, k) = ((i+1)%3, (i+2)%3);
        (-forward[k]).mul_add(side[j], forward[j]*side[k])
    }))?;
    Some([side, up, forward])
}

#[test]
fn shaft_native_shadow_light_basis_selects_original_world_x_reference() {
    let basis = shadow_light_basis([0., 0., 1.]).unwrap();
    assert_eq!(basis, [[1.,0.,0.], [0.,-1.,0.], [0.,0.,-1.]]);
    let basis = shadow_light_basis([0.6,0.,0.8]).unwrap();
    for (a,b) in basis.into_iter().flatten().zip([0.8,0.,-0.6, 0.,-1.,0., -0.6,0.,-0.8]) {
        assert!((a-b).abs() < 1e-6);
    }
    assert!(shadow_light_basis([1.,0.,0.]).is_none());
    assert!(shadow_light_basis([f32::NAN,1.,0.]).is_none());
}

/// Native perspective slice at 0x15d0f8, in the exact packet order
/// consumed by the light fitting calls. Basis vectors are original
/// camera +400,+416,+432, and origin +448; scales are +464,+468.
#[allow(dead_code)]
pub(crate) fn shadow_frustum_corners(
    basis: [[f32; 3]; 3], origin: [f32; 3], aspect: f32, inverse_half_tan: f32,
    near: f32, far: f32,
) -> Option<[[f32; 3]; 8]> {
    if basis.iter().flatten().chain(origin.iter()).chain([aspect,inverse_half_tan,near,far].iter())
        .any(|v| !v.is_finite()) || aspect <= 0. || inverse_half_tan <= 0. || near <= 0. || far <= near
    { return None; }
    let corners = std::array::from_fn(|index| {
        let d = if index < 4 { near } else { far };
        let x = d / inverse_half_tan;
        let y = if index < 4 { (d * aspect) * inverse_half_tan.recip() }
            else { (d * aspect) / inverse_half_tan };
        let minor_sign = if index & 1 != 0 { 1. } else { -1. };
        let major_sign = if index & 2 == 0 { 1. } else { -1. };
        std::array::from_fn(|j| {
            let center = basis[2][j].mul_add(d, origin[j]);
            let major = center + basis[1][j] * y * major_sign;
            major + basis[0][j] * x * minor_sign
        })
    });
    corners.iter().flatten().all(|v| v.is_finite()).then_some(corners)
}

/// Camera-state scalar from 0x92f88..0x92fc8. This scales the half-extents
/// from their fixed center; it is not a scale on shadow opacity.
#[allow(dead_code)]
pub(crate) fn shadow_bounds_scale(camera_468: f32) -> Option<f32> {
    let t = (camera_468 - f32::from_bits(0x3fa6_d03e)) * f32::from_bits(0x3f66_6d5c);
    camera_468.is_finite().then(|| t.clamp(0., 1.).mul_add(0.2, 1.1))
}

#[test]
fn shaft_native_shadow_perspective_packet_and_extent_scale_match_order() {
    let corners = shadow_frustum_corners(
        [[1.,0.,0.], [0.,1.,0.], [0.,0.,1.]], [1.,2.,3.],
        2., 4., 2., 8.,
    ).unwrap();
    assert_eq!(corners, [
        [0.5,3.,5.], [1.5,3.,5.], [0.5,1.,5.], [1.5,1.,5.],
        [-1.,6.,11.], [3.,6.,11.], [-1.,-2.,11.], [3.,-2.,11.],
    ]);
    assert_eq!(shadow_bounds_scale(1.), Some(1.1));
    assert_eq!(shadow_bounds_scale(10.).map(f32::to_bits), Some(0x3fa6_6667));
    let scale = shadow_bounds_scale(1.8).unwrap();
    assert!((scale-1.189_430_6).abs() < 0.000_02);
    assert!(shadow_bounds_scale(f32::NAN).is_none());
}

/// The common full-span light frame preceding four stock cascade fits.
/// Its axis order is original camera +400,+416,+432; `basis` is not a
/// general look-at matrix. `depth` is the exact common world-space row
/// written by the constructor at 0x167788 and read by the cascade job.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(dead_code)]
pub(crate) struct ShadowBaseFit {
    pub(crate) basis: [[f32; 3]; 3],
    pub(crate) local_center: [f32; 3],
    pub(crate) local_half: [f32; 3],
    pub(crate) world_center: [f32; 3],
    pub(crate) depth: [f32; 4],
}

#[allow(dead_code)]
pub(crate) fn shadow_base_fit(
    corners: [[f32; 3]; 8], sun: [f32; 3], camera_468: f32,
) -> Option<ShadowBaseFit> {
    if corners.iter().flatten().any(|v| !v.is_finite()) { return None; }
    let [side, up, forward] = shadow_light_basis(sun)?;
    let basis = [up, forward, side];
    let dot = |basis: [f32; 3], v: [f32; 3]| {
        basis[2].mul_add(v[2], basis[1].mul_add(v[1], basis[0] * v[0]))
    };
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for point in corners {
        for i in 0..3 {
            let q = dot(basis[i], point);
            lo[i] = lo[i].min(q);
            hi[i] = hi[i].max(q);
        }
    }
    let scale = shadow_bounds_scale(camera_468)?;
    let local_center = std::array::from_fn(|i| (hi[i] + lo[i]) * 0.5);
    let local_half = std::array::from_fn(|i| ((hi[i] - lo[i]) * 0.5) * scale);
    if local_half.iter().any(|v| *v < 0.001 || !v.is_finite()) { return None; }
    let world_center = std::array::from_fn(|i| dot([up[i], forward[i], side[i]], local_center));
    let inverse_span = local_half[0].max(local_half[2]).recip() * 0.5;
    let [x, y, z] = forward.map(|v| -v * inverse_span);
    let depth = [x, y, z, local_center[1].mul_add(inverse_span, 0.5)];
    if world_center.iter().chain(depth.iter()).any(|v|!v.is_finite()) { return None; }
    Some(ShadowBaseFit { basis, local_center, local_half, world_center, depth })
}

#[test]
fn shaft_native_shadow_base_fit_agrees_with_independent_original_ppu_replay() {
    let forward = [[1.,0.,0.],[0.,1.,0.],[0.,0.,1.]];
    let turn = [[0.,0.,-1.],[0.,1.,0.],[1.,0.,0.]];
    for (axis, eye, aspect, inv_tan, n, f, light, world_center, depth) in [
        (forward,[1.,2.,3.],1.7,1.5,0.5,50.,[0.36,0.48,0.8],
         [0.85743922,1.80991745,52.68320465],[0.00326255,0.00435006,0.0072501,0.10737073]),
        (forward,[-11.,20.,7.],0.78,2.2,1.,25.,[0.36,0.48,0.8],
         [-13.01390553,19.48056984,26.22519302],[0.01165476,0.01553968,0.02589946,-0.33026618]),
        (turn,[5.,1.,2.],1.77,0.8,2.,20.,[0.,0.6,0.8],
         [16.,1.00000083,2.00000048],[0.,0.00541126,0.00721501,0.48015872]),
        (turn,[-5.,1.,2.],1.2,1.7,3.,20.,[-0.48,0.36,0.8],
         [11.41519928,0.19509614,0.21132667],[-0.01157373,0.00868030,0.01928956,0.62634659]),
    ] {
        let corners = shadow_frustum_corners(axis,eye,aspect,inv_tan,n,f).unwrap();
        let got = shadow_base_fit(corners,light,inv_tan).unwrap();
        for (x,y) in got.world_center.into_iter().zip(world_center) {
            assert!((x-y).abs() < 0.000_04, "center {x:?} != {y:?}");
        }
        for (x,y) in got.depth.into_iter().zip(depth) {
            assert!((x-y).abs() < 0.000_003, "row {x:?} != {y:?}");
        }
    }
    assert!(shadow_base_fit([[1.,2.,3.];8],[0.,1.,1.],1.2).is_none());
}

/// Original 0x164ba8 ordinary path emits the fitted planar transform
/// and writes the same world-to-clip matrix at camera +208 and +336.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(dead_code)]
pub(crate) struct ShadowDrawFrame {
    pub(crate) cuts: [f32; 5],
    pub(crate) view_proj_columns: [[[f32; 4]; 4]; 4],
    pub(crate) lookup: ShadowMatrixLookup,
    pub(crate) planar_scales: [f32; 4],
}

#[allow(dead_code)]
impl ShadowDrawFrame {
    pub(crate) fn for_primary(
        camera: &crysirror_scene::model::Camera,
        canvas: [u32; 2],
        authored: crate::render_settings::Uc1SunAtlasSettings,
    ) -> Option<Self> {
        use glam::Vec3;
        if camera.orthographic.is_some() || canvas.contains(&0)
            || !(0. .. 180.).contains(&camera.fov_y_degrees)
            || !camera.far.is_finite() || camera.far <= camera.near
            || authored.region_cap <= 0. || authored.shadow_distance <= 0.
        {
            return None;
        }
        let eye = Vec3::from_array(camera.eye);
        let forward = (Vec3::from_array(camera.target) - eye).try_normalize()?;
        let side = Vec3::from_array(camera.up).cross(forward).try_normalize()?;
        let up = forward.cross(side);
        let aspect = canvas[1] as f32 / canvas[0] as f32;
        let inverse = aspect / (camera.fov_y_degrees.to_radians() * 0.5).tan();
        let range = authored.shadow_distance.min(authored.region_cap);
        let distance = if range < camera.near * 0.5 { camera.far } else { range };
        // 0x8aa1c normal primary-view path. The optional viewport crop
        // scans a separate 24×40 matrix and is not part of this fit.
        let cuts = shadow_cascade_cuts(camera.near, distance, 1000.)?;
        Self::build([side,up,forward].map(|v|v.to_array()),camera.eye,aspect,inverse,cuts,authored.direction)
    }

    /// Slots consumed by the shafts are made from this same fit, never
    /// an unrelated screen-space shadow mask or a stale previous frame.
    pub(crate) fn receiver_bank(&self, authored: crate::render_settings::Uc1SunAtlasSettings) -> Option<[[f32; 4]; 6]> {
        let [sampling,cuts]=shadow_receiver_preamble(self.cuts,authored.sampling_scale,
            authored.uses_region_bias.then_some(authored.compare_bias))?;
        let depth=self.view_proj_columns[0].map(|v|v[2]);
        shadow_parameter_bank([sampling,cuts,[0.;4],depth,self.planar_scales])
    }

    /// The original clip Z/W row is [-1,+1]. The stage writes
    /// (clipZ+clipW)/2 at 0x4cdd08; WebGPU raster z is already [0,1].
    pub(crate) fn atlas_columns(&self) -> [[[f32; 4]; 4]; 4] {
        self.view_proj_columns.map(|matrix| {
            matrix.map(|[x, y, z, w]| [x, y, (z + w) * 0.5, w])
        })
    }

    pub(crate) fn build(
        view_basis: [[f32; 3]; 3],
        eye: [f32; 3],
        native_aspect: f32,
        inverse_half_tan: f32,
        cuts: [f32; 5],
        sun: [f32; 3],
    ) -> Option<Self> {
        let corners = |near, far| {
            shadow_frustum_corners(view_basis, eye, native_aspect, inverse_half_tan, near, far)
        };
        let base = shadow_base_fit(corners(cuts[0], cuts[4])?, sun, inverse_half_tan)?;
        let mut view_proj_columns = [[[0.; 4]; 4]; 4];
        let mut transforms = [[0.; 4]; 4];
        for i in 0..4 {
            let points = corners(cuts[i], cuts[i + 1])?;
            let mut lo = [f32::INFINITY; 2];
            let mut hi = [f32::NEG_INFINITY; 2];
            let planar = [base.basis[0], base.basis[2]];
            for [x, y, z] in points {
                for (j, [a, b, c]) in planar.into_iter().enumerate() {
                    let projected = c.mul_add(z, b.mul_add(y, a * x));
                    lo[j] = lo[j].min(projected);
                    hi[j] = hi[j].max(projected);
                }
            }
            let pad = if i < 2 { 1. } else { 1.1 };
            let half = (hi[0] - lo[0]).max(hi[1] - lo[1]) * 0.5 * pad;
            if !half.is_finite() || half <= 0. {
                return None;
            }
            let k = half.recip();
            let ox = (hi[0] + lo[0]) * 0.5 * k;
            let oy = (hi[1] + lo[1]) * -0.5 * k;
            transforms[i] = [-k, ox, k, oy];
            let [up, side] = planar;
            view_proj_columns[i] = std::array::from_fn(|j| {
                if j == 3 { [ox, oy, base.depth[j], 1.] }
                else { [up[j] * -k, side[j] * k, base.depth[j], 0.] }
            });
        }
        Some(Self {
            cuts, view_proj_columns, lookup: ShadowMatrixLookup::build(transforms)?,
            planar_scales: transforms.map(|t|t[0]),
        })
    }
}

#[test]
fn shaft_native_shadow_fit_matches_all_receiver_and_caster_columns_of_ppu_replay() {
    let identity = [[1.,0.,0.],[0.,1.,0.],[0.,0.,1.]];
    let turn = [[0.,0.,-1.],[0.,1.,0.],[1.,0.,0.]];
    for (axis, eye, asp, inv, cuts, sun, fits, depth) in [
        (identity, [1.,2.,3.], 1.7, 1.5, [0.5,6.25,12.5,28.125,50.], [0.36,0.48,0.8], [
         [-0.16463862,0.50117642,0.16463862,0.37750593],
         [-0.08231930,0.51529419,0.08231930,0.34757650],
         [-0.03326033,0.47557932,0.03326033,0.30086276],
         [-0.01870893,0.47807488,0.01870893,0.29557219]],
         [0.00326255,0.00435006,0.00725010,0.10737073]),
        (identity, [-11.,20.,7.], 0.78, 2.2, [1.,3.125,6.25,14.0625,25.], [0.36,0.48,0.8], [
         [-0.65341038,-7.94822979,0.65341038,11.16835785],
         [-0.32670540,-3.48322153,0.32670540,5.89934826],
         [-0.13200222,-0.94189709,0.13200222,2.70192599],
         [-0.07425126,-0.13640207,0.07425126,1.77053368]],
         [0.01165476,0.01553968,0.02589946,-0.33026618]),
        (turn, [5.,1.,2.], 1.77, 0.8, [2.,2.5,5.,11.25,20.], [0.,0.6,0.8], [
         [-0.15873018,0.06349204,0.15873018,-1.15079379],
         [-0.07936509,0.03174604,0.07936509,-0.69444454],
         [-0.03206670,0.01282667,0.03206670,-0.42087549],
         [-0.01803752,0.00721500,0.01803752,-0.37202385]],
         [0.,0.00541126,0.00721501,0.48015872]),
    ] {
        let got = ShadowDrawFrame::build(axis,eye,asp,inv,cuts,sun).unwrap();
        let expected = ShadowMatrixLookup::build(fits).unwrap();
        let [side, up, _] = shadow_light_basis(sun).unwrap();
        for i in 0..4 {
            let [sx, ox, sy, oy] = fits[i];
            // The fitted local camera centre must sample the middle of its
            // own tile, even when a moving world origin is far from zero.
            let [a,b,c,d] = got.lookup.0[i];
            let atlas_uv = [a.mul_add(-ox/sx,b),c.mul_add(-oy/sy,d)];
            let center_uv = [0.25 + (i%2) as f32 * 0.5,0.25 + (i/2) as f32 * 0.5];
            for (a,b) in atlas_uv.into_iter().zip(center_uv) {
                assert!((a-b).abs() < 0.000_02, "atlas centre outside its tile");
            }
            for j in 0..4 {
                assert!((got.lookup.0[i][j]-expected.0[i][j]).abs() < 0.000_02);
                let want = if j < 3 { [up[j]*sx,side[j]*sy,depth[j],0.] }
                    else { [ox,oy,depth[j],1.] };
                assert_eq!(got.atlas_columns()[i][j][2],
                    (got.view_proj_columns[i][j][2] + want[3]) * 0.5);
                assert!((got.planar_scales[i]-sx).abs() < 0.000_02);
                for (a,b) in got.view_proj_columns[i][j].into_iter().zip(want) {
                    assert!((a-b).abs() < 0.000_02, "cascade {i} column {j}: {a} != {b}");
                }
            }
        }
    }
    assert!(ShadowDrawFrame::build(identity,[0.;3],1.,1.,[0.5,2.,2.,5.,8.],[0.,1.,1.]).is_none());
}

/// Native normal path 0x8e680..0x8e6d8. The near parameter is the
/// original saved camera near, before its halving at the call site.
/// `camera_limit` is the result of 0x8a9f0 (do not hardcode it in callers).
#[allow(dead_code)]
pub(crate) fn shadow_cascade_cuts(near: f32, authored_range: f32, camera_limit: f32) -> Option<[f32; 5]> {
    if !near.is_finite() || !authored_range.is_finite() || !camera_limit.is_finite() ||
        near <= 0. || authored_range <= 0. || camera_limit <= 0. { return None; }
    let far = authored_range.min(200.).min(camera_limit);
    let cuts = [near * 0.5, (far + far) * 0.0625, (far * 4.) / 16.,
        (far * 9.) / 16., (far * 16.) / 16.];
    cuts.windows(2).all(|pair| pair[0] < pair[1]).then_some(cuts)
}

#[test]
fn shaft_native_shadow_cut_schedule_respects_camera_and_original_cap() {
    assert_eq!(shadow_cascade_cuts(0.5, 320., 300.), Some([0.25, 25., 50., 112.5, 200.]));
    assert_eq!(shadow_cascade_cuts(0.5, 128., 64.), Some([0.25, 8., 16., 36., 64.]));
    assert_eq!(shadow_cascade_cuts(0.5, 128., 512.), Some([0.25, 16., 32., 72., 128.]));
    assert!(shadow_cascade_cuts(32., 32., 32.).is_none());
    assert!(shadow_cascade_cuts(0.5, 128., f32::NAN).is_none());
}

/// Repack the selected shadow pass rows from the original stage packet
/// into the six consecutive renderer-global rows at +656. Stage rows
/// +1680,+1696,+1712,+1728,+1744 feed output slots 0..4. Slots 3 and 5
/// receive the same affine depth row (0x4a64ac and 0x4a64c0).
/// The reciprocal uses IEEE division rather than the VMX estimate/refinement.
#[allow(dead_code)]
pub(crate) fn shadow_parameter_bank(input: [[f32; 4]; 5]) -> Option<[[f32; 4]; 6]> {
    if input.iter().flatten().any(|v| !v.is_finite()) { return None; }
    let [mut sampling, cuts, spare, depth, misc] = input;
    sampling[0] = sampling[2] * (1. / 2432.);
    let depth = depth.map(|v| v.mul_add(input[0][0], v));
    let output = [sampling, cuts, spare, depth, misc, depth];
    output.iter().flatten().all(|v| v.is_finite()).then_some(output)
}

/// Ordinary four-cascade stage packet preamble from 0x8edc8..0x8edf8.
/// A disabled region-bias mode selects the stock literal pair.
#[allow(dead_code)]
pub(crate) fn shadow_receiver_preamble(cuts: [f32; 5], projected_scale: f32,
    region_bias: Option<[f32; 2]>,
) -> Option<[[f32; 4]; 2]> {
    if cuts.iter().any(|v| !v.is_finite()) || !cuts.windows(2).all(|win| win[0] < win[1])
        || !projected_scale.is_finite() { return None; }
    let lane = projected_scale * 61.;
    let [gain, offset] = region_bias.unwrap_or([f32::from_bits(0x3f7f_ff58), f32::from_bits(0xba83_126f)]);
    (lane.is_finite() && gain.is_finite() && offset.is_finite()).then_some([
        [gain, offset, f32::from_bits(0x3f63_8e4b), lane],
        [cuts[1], cuts[2], cuts[3], cuts[4]],
    ])
}

#[test]
fn shaft_native_shadow_bank_publishes_both_depth_slots_and_exact_cuts() {
    let input = [
        [0.25,-3.,2432.,5.], [1.,2.,3.,4.], [8.,9.,10.,11.],
        [4.,8.,12.,16.], [-2.,-4.,-8.,0.],
    ];
    let got = shadow_parameter_bank(input).unwrap();
    let depth = [5.,10.,15.,20.];
    assert_eq!(got, [[1.,-3.,2432.,5.],input[1],input[2],depth,input[4],depth]);
    let mut invalid = input;
    invalid[3][2] = f32::NAN;
    assert!(shadow_parameter_bank(invalid).is_none());

    let cuts = shadow_cascade_cuts(0.4, 120., 128.).unwrap();
    let [sampling, far_cuts] = shadow_receiver_preamble(cuts, 0.25, None).unwrap();
    assert_eq!(sampling.map(f32::to_bits), [0x3f7f_ff58, 0xba83_126f, 0x3f63_8e4b, 15.25f32.to_bits()]);
    assert_eq!(far_cuts, [15.,30.,67.5,120.]);
    let [sampled, _] = shadow_receiver_preamble(cuts,0.01,Some([0.9994,-0.])).unwrap();
    assert_eq!(sampled[1].to_bits(),(-0.0_f32).to_bits());
    assert!(shadow_receiver_preamble(cuts, f32::MAX, None).is_none());
}
