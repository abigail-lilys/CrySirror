// SPDX-License-Identifier: MPL-2.0
//! Retail UC1 ocean material binding layout. This verifies the native
//! receiver and its program without substituting the sequel's no-jitter draw.
use anyhow::{Context, Result, ensure};
use crate::mesh::Loaded;
use super::uc1_spectrum::{Grid,Simulation,near_vertex};

const DRAW_VERTICES: usize = 776;
const DRAW_CHUNKS: usize = 10;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Receiver {
    pub unit: u32,
    pub material: u32,
    /// Native surface chunks share id 100; registration ID is not a
    /// unique draw key. Unit 14 is retained separately for reflection.
    pub surface_chunks: usize,
    pub surface_vertices: u32,
    pub surface_triangles: u32,
    pub variants: [u32; 3],
    pub vp_instructions: u16,
    pub program_wgsl: String,
    pub fp_bytes: u32,
    pub reflection_slot: u16,
    pub reflection_read: usize,
    /// Original FP constant patch slots: reflected camera and rows 0/1/3.
    pub reflection_constants: [u16; 4],
    pub fragment_constants: Vec<FragmentConstant>,
    pub brightness: f32,
    pub jitter: f32,
    pub textures: [u32; 4],
    pub samplers: Vec<OceanSampler>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OceanSamplerSource {
    File(u32),
    Wake,
    Reflection,
    PrimaryColor,
    PrimaryDepth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OceanFilter {
    Nearest,
    Linear,
    Trilinear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OceanSampler {
    pub slot: u16,
    pub source: OceanSamplerSource,
    pub min: OceanFilter,
    pub mag: OceanFilter,
    pub srgb: bool,
}

impl OceanSampler {
    fn read(p: &Loaded, slot: u16, state: usize, source: OceanSamplerSource) -> Result<Self> {
        let filter = |at| match p.u32(state + at)? {
            0x2600 => Ok(OceanFilter::Nearest),
            0x2601 => Ok(OceanFilter::Linear),
            0x2703 => Ok(OceanFilter::Trilinear),
            value => anyhow::bail!("UC1 ocean sampler filter {value:#x}"),
        };
        let (min, mag) = (filter(4)?, filter(8)?);
        ensure!(mag != OceanFilter::Trilinear, "UC1 ocean sampler magnification filter");
        let gamma = p.u32(state + 0x1c)?;
        ensure!(matches!(gamma, 0 | 0x70_0000), "UC1 ocean sampler gamma flags {gamma:#x}");
        Ok(Self { slot, source, min, mag, srgb: gamma != 0 })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FragmentConstant {
    pub slot: u16,
    pub semantic: String,
    pub selector: u16,
    pub bytes: u16,
    /// Byte positions of the immediate vectors inside the FP, not PCs.
    pub offsets: Vec<u32>,
    pub source: FragmentSource,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FragmentSource {
    /// Class 0x100: indexed renderer-owned value.
    Global(u32),
    /// Class 0x101: named runtime binding.
    Dynamic(String),
    /// Class 0x102: stock packed float payload, 1–4 lanes. The bytes
    /// immediately after the actual lanes are frequently the next string.
    Material(Vec<f32>),
}

/// Attest the actual texture-coordinate subprogram as well as its slots.
/// These are decoded RSX words, not host viewport assumptions: the two
/// DIVs saturate and target H2.w/z before TEX samples swizzle zw.
fn reflection_lookup_words(p: &Loaded, f: usize) -> Result<()> {
    for (pc, want) in [
        (0xb20, [0x03000e02, 0x1c9fc904, 0x0001c908, 0x0001c800]), // jitter - flat
        (0xb30, [0x01001002, 0x1c9c0002, 0x0001c800, 0x0001c800]), // w = 1
        (0xb40, [0x3f800000, 0, 0, 0]),                              // inline 1
        (0xb50, [0x04000e02, 0x1c9dc804, 0x00000002, 0x0001c904]), // MAD with jitter
        (0xb70, [0x03000e02, 0x1c9dc804, 0x0001c802, 0x0001c800]), // add mirror eye
        (0xb90, [0x06000804, 0x1c9dc804, 0x0001c802, 0x0001c800]), // clip x
        (0xbb0, [0x06000204, 0x1c9dc804, 0x0001c802, 0x0001c800]), // clip y
        (0xbe0, [0x06000202, 0x1c9dc804, 0x0001c802, 0x0001c800]), // clip w
        (0xc00, [0xba001084, 0x1c9c0008, 0x0001c804, 0x0001c800]), // saturate y/w
        (0xc10, [0xba000884, 0x1c9dc808, 0x0001c804, 0x0001c800]), // saturate x/w
    ] {
        for (i, expected) in want.into_iter().enumerate() {
            ensure!(p.u32(f + pc + i * 4)?.rotate_left(16) == expected,
                "UC1 ocean mirror lookup opcode or operand at {pc:#x}");
        }
    }
    let tex = p.u32(f + 0xec4)?.rotate_left(16);
    ensure!(tex & 0x1ffff == 0x15d08, "UC1 ocean TEX reflection coordinate swizzle");
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MirrorBasis {
    pub eye: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub forward: [f32; 3],
}

impl MirrorBasis {
    /// BCUS98103 0x8b220 reflects the eye as a point and all three
    /// axes as vectors. Rebuilding the right axis with a cross product
    /// *after* reflection flips the native horizontal orientation.
    /// `plane` is the normalized WaterMgr Hessian plane (0x399978).
    pub fn reflect(eye: [f32;3], target: [f32;3], up: [f32;3], plane: [f32;4]) -> Option<Self> {
        use glam::Vec3;
        let eye = Vec3::from_array(eye);
        let forward = (Vec3::from_array(target) - eye).try_normalize()?;
        let right = forward.cross(Vec3::from_array(up)).try_normalize()?;
        let up = right.cross(forward);
        let n = Vec3::new(plane[0],plane[1],plane[2]);
        if !eye.is_finite() || !plane[3].is_finite()
            || !n.is_finite() || (n.length_squared() - 1.).abs() > 1e-4
        {
            return None;
        }
        let mirror = |v: Vec3, w| {
            let dot = (v.x*n.x + v.y*n.y) + v.z*n.z;
            v - n * (2. * (dot + w))
        };
        Some(Self {
            eye: mirror(eye, plane[3]).to_array(),
            right: mirror(right, 0.).to_array(),
            up: mirror(up, 0.).to_array(),
            forward: mirror(forward, 0.).to_array(),
        })
    }
}

#[test]
fn uc1_ocean_basis_retains_native_reflected_handedness() {
    use glam::Vec3;
    let a = MirrorBasis::reflect([1.,3.,0.], [1.,3.,-2.], [0.,1.,0.], [0.,1.,0.,1.15]).unwrap();
    assert_eq!(a.eye, [1., 3. - 2.*(3.+1.15), 0.]);
    assert_eq!(a.right, [1.,0.,0.]);
    assert_eq!(a.up, [0.,-1.,0.]);
    assert_eq!(a.forward, [0.,0.,-1.]);
    assert_eq!(Vec3::from(a.forward).cross(Vec3::from(a.up)), -Vec3::from(a.right));
    assert!(MirrorBasis::reflect([1.,3.,0.], [1.,4.,0.], [0.,1.,0.], [0.,1.,0.,1.15]).is_none());
    assert!(MirrorBasis::reflect([1.,3.,0.], [1.,3.,-2.], [0.,1.,0.], [0.,2.,0.,1.15]).is_none());
}

fn cstr(p: &Loaded, ptr: usize) -> Result<&str> {
    let bytes = p.data.get(ptr..).context("UC1 ocean material string address")?;
    let n = bytes.iter().take(160).position(|&b| b == 0).context("UC1 ocean material string")?;
    Ok(std::str::from_utf8(&bytes[..n])?)
}

fn signature(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325, |a, &b| (a ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

/// Compile the stock VP at its native attribute boundary. The input values
/// are physically bound by WaterDisp; this function does not presume the UC2
/// SPU deforms or unpacks the UC1 stream in the same way.
fn vertex_wgsl(p: &Loaded, vp: usize, base: usize, n: usize, pass: usize) -> Result<String> {
    use std::fmt::Write;
    let mut s = String::from(r#"
struct NativeOceanVertex {
    object_view_projection: mat4x4<f32>,
    world: mat4x4<f32>,
    time: vec4<f32>,
};
@group(0) @binding(0) var<uniform> g: NativeOceanVertex;
@group(0) @binding(1) var<uniform> wave: array<vec4<f32>, 776>;
@group(0) @binding(2) var<uniform> units: array<vec4<f32>, 10>;
struct OceanVaryings {
    @builtin(position) position: vec4<f32>,
    @location(0) t0: vec4<f32>, @location(1) t1: vec4<f32>,
    @location(2) t2: vec4<f32>, @location(3) t3: vec4<f32>,
    @location(4) t4: vec4<f32>, @location(5) t5: vec4<f32>,
    @location(6) t6: vec4<f32>, @location(7) t7: vec4<f32>,
};
@vertex fn vs_main(
    @builtin(vertex_index) vertex: u32,
    @location(0) base_position: vec3<f32>, @location(1) base_uv: vec2<f32>,
    @location(2) normal: vec3<f32>, @location(3) tangent: vec3<f32>,
    @location(4) flow: vec4<f32>, @location(5) binormal: vec3<f32>,
) -> OceanVaryings {
    var r: array<vec4<f32>, 64>;
    var o: array<vec4<f32>, 16>;
    var unit:vec4<f32>;
    for (var i=0u; i<10u; i++) {
        let q=units[i];
        if f32(vertex)<q.x { unit=q; break; }
    }
    let uv = base_uv + unit.yz;
    let pos = base_position + wave[vertex].xyz;
    let tangent4 = vec4<f32>(tangent, 0.);
    let vp = transpose(g.object_view_projection);
    let world = transpose(g.world);
    let c0 = vp[0]; let c1 = vp[1]; let c2 = vp[2]; let c3 = vp[3];
    let c4 = world[0]; let c5 = world[1]; let c6 = world[2]; let c7 = world[3];
    let c22 = g.time;
"#);
    let emit = |buf: &mut String, slot: u32, at: usize, lanes: usize| -> Result<()> {
        let mut v = [0.; 4];
        for (i, lane) in v[..lanes].iter_mut().enumerate() {
            *lane = p.f32(at + i * 4)?;
            ensure!(lane.is_finite(), "UC1 ocean nonfinite vertex constant");
        }
        writeln!(buf, "let c{slot}=vec4<f32>({:?},{:?},{:?},{:?});", v[0], v[1], v[2], v[3])?;
        Ok(())
    };
    for (i, (slot, id, name, bytes)) in [
        (0, 9, "g_mOVP", 64), (4, 3, "g_mWorld", 64), (22, 11, "g_time", 4),
    ].into_iter().enumerate() {
        let at = pass + 0x40 + i * 16;
        ensure!((p.u16(at)?, p.u32(at + 8)?, cstr(p, p.ptr(at + 12)?)?, p.u16(at + 4)?, p.u16(at + 6)?)
            == (slot, id, name, bytes, 0), "UC1 ocean stock vertex global binding");
    }
    let mut used = std::collections::BTreeSet::new();
    for i in 3..10 {
        let at = pass + 0x40 + i * 16;
        let slot = u32::from(p.u16(at)?);
        let bytes = p.u16(at + 4)?;
        ensure!((461..=467).contains(&slot) && used.insert(slot) && matches!(bytes, 4 | 8 | 12 | 16)
            && p.u16(at + 6)? == 2, "UC1 ocean stock vertex material binding");
        emit(&mut s, slot, p.ptr(at + 8)?, usize::from(bytes / 4))?;
    }
    let count = p.u32(vp + 20)? as usize;
    ensure!(count == 2, "UC1 ocean inline vertex constants");
    let values = (vp + 24 + 4 * count + 15) & !15;
    for i in 0..count {
        let slot = p.u32(vp + 24 + 4 * i)?;
        ensure!((459..=460).contains(&slot) && used.insert(slot), "UC1 ocean inline vertex slot");
        emit(&mut s, slot, values + 16 * i, 4)?;
    }
    crate::water_program::emit_water_vertex_ops(p, base, n, &mut s)?;
    s.push_str("let position=select(vec4<f32>(2.,2.,1.,1.),o[0],unit.w>0.);return OceanVaryings(position,o[7],o[8],o[9],o[10],o[11],o[12],o[13],o[14]);}");
    Ok(s)
}

#[derive(Default)]
pub(crate) struct DrawState {
    pub package: Option<String>,
    pub images: [String;4],
    pub wake:Option<String>,
    pub centered_wake:super::uc1_wake::CenteredMask,
    pub boat_wake:super::uc1_wake::BoatWake,
    pub centered_stamps:u64,
    pub wake_clock:Option<f64>,
    pub entity:Option<u32>,
}

impl DrawState {
    pub(crate) fn clear(&mut self,host:&mut dyn crysirror_core::service::HostServices,
        client:crysirror_core::state::ClientId,ops:&mut Vec<serde_json::Value>) -> Result<()> {
        use crysirror_core::path::{Mount,VfsPath};
        self.hide(ops);
        let previous=std::mem::take(self);
        for path in previous.package.into_iter().chain(previous.wake).chain(previous.images)
            .filter(|path|!path.is_empty()) {
            host.release_model(client,&VfsPath::new(Mount::Asset,&path)?)?;
        }
        Ok(())
    }

    pub(crate) fn hide(&mut self,ops:&mut Vec<serde_json::Value>) {
        if let Some(id)=self.entity.take(){
            ops.push(serde_json::json!({"op":"despawn","id":id}));
        }
    }
}

/// The opposite-eye view paired with the current PBR planar target.
/// The PBR pass rebuilds its right axis and uses top-left texture
/// coordinates; undo the horizontal orientation of the native reflection
/// projection here, once, rather than flipping the opaque primary view.
pub(crate) fn planar_rows(basis:MirrorBasis, projection:glam::Mat4) -> [[f32;4];3] {
    let eye=glam::Vec3::from(basis.eye);
    let view=glam::Mat4::look_to_rh(eye,glam::Vec3::from(basis.forward),glam::Vec3::from(basis.up));
    let [x,y,_,w]=(projection*view).transpose().to_cols_array_2d().map(glam::Vec4::from);
    [(0.5*(w+x)).to_array(),(0.5*(w-y)).to_array(),w.to_array()]
}

impl Receiver {
    pub(crate) fn draw_spec(&self, package:String, images:[String;4], wake:String,
        frame:FragmentFrame, camera:&crysirror_scene::model::Camera,
        elapsed:f32, geometry:DrawGeometry) -> Result<crysirror_scene::program::ProgramSpec>
    {
        use crysirror_scene::program::*;
        ensure!(elapsed.is_finite() && geometry.displacement.len()==4*DRAW_VERTICES,
            "UC1 ocean frame geometry extent");
        let [w,h] = frame.viewport.map(|d|d as f32);
        let view=glam::Mat4::look_at_rh(glam::Vec3::from(camera.eye),
            glam::Vec3::from(camera.target),glam::Vec3::from(camera.up));
        let projection=camera.projection(w/h);
        let globals=(projection*view).to_cols_array().into_iter()
            .chain(glam::Mat4::IDENTITY.to_cols_array()).chain([elapsed,0.,0.,0.])
            .map(f32::to_bits).collect();
        let uniforms=vec![
            UniformData {group:0,binding:0,words:globals},
            UniformData {group:0,binding:1,words:geometry.displacement},
            UniformData {group:0,binding:2,words:geometry.units.into_iter().flatten().collect()},
            UniformData {group:1,binding:0,words:self.fragment_frame(frame)?},
        ];
        let mut textures=Vec::new();
        let mut samplers=Vec::new();
        for s in &self.samplers {
            use OceanSamplerSource::*;
            let slot=u32::from(s.slot)*2;
            let (image,scene,flip,address)=match s.source {
                File(_) => (Some(images[usize::from(s.slot)].clone()),None,true,Address::Repeat),
                Wake => (Some(wake.clone()),None,false,Address::Clamp),
                Reflection => (None,Some(SceneTexture::PlanarColor),false,Address::Clamp),
                PrimaryColor => (None,Some(SceneTexture::PrimaryLogLuv),false,Address::Clamp),
                PrimaryDepth => (None,Some(SceneTexture::CameraDepthAlpha),false,Address::Clamp),
            };
            let filter=|f|if f==OceanFilter::Nearest{Filter::Nearest}else{Filter::Linear};
            let mip=if s.min==OceanFilter::Trilinear {Filter::Linear}else{Filter::Nearest};
            textures.push(TextureData{group:1,binding:slot+1,image,srgb:s.srgb,
                fallback:[0.;4],scene,bottom_up:flip});
            samplers.push(SamplerSpec{group:1,binding:slot+2,mag:filter(s.mag),min:filter(s.min),
                mip,address:[address;3],compare:None,anisotropy:1});
        }
        let blend=BlendComponent{src:Factor::SrcAlpha,dst:Factor::OneMinusSrcAlpha,op:BlendOp::Add};
        let spec=ProgramSpec{package,uniforms,textures,samplers,
            state:ProgramState{blend:Some([blend;2]),write_mask:15,depth_compare:Compare::LessEqual,
                depth_write:false,cull:Cull::None,depth_bias:0,depth_bias_slope:0.},
            queue:3000,shared: Vec::new(), skin:None};
        spec.validate()?;
        Ok(spec)
    }
}

/// A backend cannot execute a receiver with missing legacy inputs. Keep the
/// lens/T13/T14 coordinate bridge separate from numerical material literals.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FragmentFrame {
    pub viewport: [u32;2],
    pub camera_eye: [f32;4],
    pub sun_direction: [f32;4],
    pub fog_range: [f32;4],
    pub fog_color: [f32;3],
    pub fog_density: [f32;2],
    pub wake_coordinates: [f32;4],
    pub reflection_eye: [f32;4],
    pub reflection_rows: [[f32;4];3],
}

impl Receiver {
    /// Bind the specific UC1 program's actual global/renderer namespaces
    /// (PPU table 0x100ae258..0x100ae584) instead of a sequel constants
    /// buffer. All original material literals continue to live inline.
    pub(crate) fn fragment_frame(&self, frame: FragmentFrame) -> Result<Vec<u32>> {
        let [w,h] = frame.viewport.map(|v| v as f32);
        ensure!(w>0. && h>0., "UC1 ocean screen/primary targets must be resident");
        let mut rows = [[0.;4];44];
        for c in &self.fragment_constants {
            use FragmentSource::*;
            let row = match (&c.source,c.slot) {
                (Material(_),_) => continue,
                (Global(0xe),0) => frame.camera_eye,
                (Dynamic(name),1) if name=="ScreenSizeParam" => [1./w,1./h,-1./w,-1./h],
                (Global(0xc),2) if c.selector==16 => frame.sun_direction,
                (Global(0x56),3) => frame.fog_range,
                (Global(0x57),4) => [frame.fog_color[0],frame.fog_color[1],frame.fog_color[2],0.],
                (Global(0x58),5) => [frame.fog_density[0],frame.fog_density[1],0.,0.],
                (Dynamic(name),8) if name=="interactiveBumpPosition" => frame.wake_coordinates,
                (Dynamic(name),9) if name=="reflectionCameraPosition" => frame.reflection_eye,
                (Dynamic(name),10) if name=="worldReflectionMat0" => frame.reflection_rows[0],
                (Dynamic(name),11) if name=="worldReflectionMat1" => frame.reflection_rows[1],
                (Dynamic(name),12) if name=="worldReflectionMat3" => frame.reflection_rows[2],
                _ => anyhow::bail!("UC1 ocean missing renderer binding: {}",c.semantic),
            };
            ensure!(row.into_iter().all(f32::is_finite), "UC1 ocean nonfinite renderer binding: {}",c.semantic);
            rows[usize::from(c.slot)] = row;
        }
        // The stock FP multiplies native WPOS.y by -1/height and adds 1
        // (0x0190..0x01b0). PBR's real primary targets start at upper left;
        // bridge to the opposite WPOS origin prior to the unmodified MAD.
        rows[43] = [1.,-1.,0.,h];
        Ok(rows.into_iter().flatten().map(f32::to_bits).collect())
    }
}

/// Compile the stock FP against native buffer contracts. The host must
/// supply original-format targets and coordinates. In particular a reversed
/// depth-only view is not the metric RGBA data sampled from unit 14.
fn fragment_wgsl(p: &Loaded, base: usize, length: usize, constants: &[FragmentConstant], s: &mut String) -> Result<()> {
    use crate::water_program::{store_water_fp, water_fp_expression, water_fp_source};
    use std::fmt::Write;
    const UNITS: [u8; 8] = [0, 1, 2, 3, 11, 12, 13, 14];
    s.push_str(r#"
struct NativeOceanFragment {
    k: array<vec4<f32>, 43>,
    window_xy_multiplier_offset: vec4<f32>,
};
@group(1) @binding(0) var<uniform> fp: NativeOceanFragment;
"#);
    for unit in UNITS {
        writeln!(s, "@group(1) @binding({}) var tex{unit}: texture_2d<f32>;", 1 + 2 * unit)?;
        writeln!(s, "@group(1) @binding({}) var smp{unit}: sampler;", 2 + 2 * unit)?;
    }
    s.push_str(r#"
@fragment fn fs_main(i: OceanVaryings) -> @location(0) vec4<f32> {
    let xy = fp.window_xy_multiplier_offset;
    let window = vec4<f32>(fma(i.position.xy,xy.xy,xy.zw),i.position.zw);
    var r: array<vec4<f32>,64>;
    var h: array<vec4<f32>,64>;
    var cc = vec4<f32>(0.);
"#);
    let patch = constants.iter().flat_map(|c| c.offsets.iter().map(move |offset| (*offset as usize, c)))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut at = 0;
    let mut used = std::collections::BTreeSet::new();
    let mut instruction_count = 0;
    loop {
        ensure!(at + 16 <= length, "UC1 ocean FP missing end");
        instruction_count += 1;
        let pc = at;
        let mut w = [0; 4];
        for (j, q) in w.iter_mut().enumerate() { *q = p.u32(base + at + j * 4)?.rotate_left(16); }
        let [dst, a, b, c] = w;
        let regs = [a, b, c];
        let op = dst >> 24 & 63;
        at += 16;
        let literal = if regs.iter().any(|word| word & 3 == 2) {
            ensure!(at + 16 <= length, "UC1 ocean FP inline constant bounds");
            let mut lanes = [0.; 4];
            for (j, f) in lanes.iter_mut().enumerate() { *f = f32::from_bits(p.u32(base + at + j * 4)?.rotate_left(16)); }
            let constant = match patch.get(&at).map(|c| (&c.source, c.slot)) {
                Some((FragmentSource::Material(values), _)) => {
                    lanes[..values.len()].copy_from_slice(values);
                    None
                }
                Some((_, slot)) => {
                    // Native patches copy exactly the declared bytes at each
                    // PC. A three-lane fog colour cannot overwrite the fourth
                    // halfword-pair baked independently into this instruction.
                    let n = usize::from(patch[&at].bytes / 4);
                    ensure!((1..=4).contains(&n), "UC1 ocean patch width");
                    if n == 4 {
                        Some(format!("fp.k[{slot}]"))
                    } else {
                        let swizzle = &"xyzw"[..n];
                        ensure!(lanes[n..].iter().all(|v| v.is_finite()), "UC1 FP unpatched nonfinite lane at {pc:#x}");
                        let tail = lanes[n..].iter().map(|lane| format!("{lane:?}")).collect::<Vec<_>>().join(",");
                        Some(format!("vec4<f32>(fp.k[{slot}].{swizzle},{tail})"))
                    }
                },
                _ => None,
            };
            at += 16;
            if let Some(expr) = constant { expr } else {
                ensure!(lanes.iter().all(|v| v.is_finite()), "UC1 ocean nonfinite FP literal at {pc:#x}");
                format!("vec4<f32>({:?},{:?},{:?},{:?})", lanes[0], lanes[1], lanes[2], lanes[3])
            }
        } else { String::new() };
        if op == 0x3d {
            // The five native texture fences carry no general register
            // result. WGSL texture uses are already ordered by data flow.
            ensure!(w == [0x7d001e7e,0x1c9dc800,0x0001c800,0x0001c800], "UC1 ocean FP unexpected fence");
            continue;
        }
        let src = |j: usize| water_fp_source(regs[j], dst, j, &literal, |input| match input {
            0 => Ok("window".into()),
            v @ 4..=11 => Ok(format!("i.t{}", v - 4)),
            bad => anyhow::bail!("UC1 ocean unexpected FP input {bad}"),
        });
        let a = src(0)?;
        let exp = water_fp_expression(op, ((dst >> 17) & 15) as u8, &a, src, |unit, xy| {
            ensure!(UNITS.contains(&unit), "UC1 ocean FP undeclared sampler {unit}");
            Ok(format!("textureSample(tex{unit},smp{unit},({xy}).xy)"))
        })?;
        if op == 0x17 { used.insert(((dst >> 17) & 15) as u8); }
        store_water_fp(s, exp, pc, w)?;
        if dst & 1 != 0 {
            ensure!(dst == 0x09000e81, "UC1 ocean FP final output bank");
            break;
        }
    }
    ensure!(at == length && instruction_count == 204 && used.into_iter().eq(UNITS), "UC1 ocean FP translation coverage");
    s.push_str("return h[0];}");
    Ok(())
}

#[derive(Debug)]
pub(crate) struct BaseStream {
    pub vertex_count: u32,
    pub index_count: u32,
    pub job_flags: u8,
    pub bytes: Vec<u8>,
    near: Vec<(usize,[u8;40])>,
    chunks: Vec<Chunk>,
}

#[derive(Clone, Copy, Debug)]
struct Chunk {
    registry_index:usize,
    end:usize,
    id:u32,
    kind:u32,
}

pub(crate) struct DrawGeometry {
    pub(crate) displacement:Vec<u32>,
    pub(crate) units:[[u32;4];DRAW_CHUNKS],
    pub(crate) any_visible:bool,
}

pub(crate) struct NativeAssets {
    pub program: Vec<u8>,
    pub job_flags: u8,
    pub spectral_job: Option<[f32; 5]>,
    pub images: [Vec<u8>; 4],
    near: Vec<(usize,[u8;40])>,
    chunks: Vec<Chunk>,
    origin: glam::Vec3,
    uv_scale: f32,
    simulation: Simulation,
}

impl NativeAssets {
    pub fn read(p: &Loaded, source: &dyn crysirror_core::service::AssetReader, receiver: &Receiver,
        profile: &super::Uc1SurfaceProfile, origin: glam::Vec3) -> Result<Self> {
        let base = base_stream(p, receiver, profile, origin)?;
        ensure!(base.job_flags == 4, "UC1 ocean requires its retail spectral job");
        let simulation=Simulation::new(profile.spectrum.context("original ocean spectrum controls")?)?;
        Ok(Self {
            program: base.encode(receiver)?,
            job_flags: base.job_flags,
            spectral_job: profile.spectral_job,
            images: encode_images(p, source, receiver)?,
            near:base.near,chunks:base.chunks,origin,uv_scale:profile.uv_scale,simulation,
        })
    }

    /// Immutable disk geometry plus the original WaterDisp outputs for
    /// this time. The first eight authored far vertices are not deformed;
    /// the bounded GPU update contains no asset/package rebuild.
    pub(crate) fn geometry(&self, elapsed:f32, units:Option<&[super::Water]>) -> Result<DrawGeometry> {
        let data = self.simulation.update(elapsed)?;
        let grid = Grid::read(&data)?;
        let params = self.spectral_job.context("UC1 ocean dynamic surface profile")?;
        let mut words=vec![0;DRAW_VERTICES*4];
        let mut rows=[[0;4];DRAW_CHUNKS];
        let (mut start,mut any_visible,mut near_offset)=(0,false,0);
        for (i,chunk) in self.chunks.iter().enumerate(){
            let (offset,visible)=match units {
                Some(units)=>{
                    let u=units.get(chunk.registry_index).context("UC1 ocean live WaterUnit index")?;
                    ensure!((u.id,u.kind,u.profile_index,u.uc1_origin)==(chunk.id,chunk.kind,14,self.origin),
                        "UC1 ocean render registration split from the original WaterUnit");
                    (u.uc1_offset,u.enabled)
                },
                None=>(glam::Vec3::ZERO,true),
            };
            let origin=self.origin+offset;
            ensure!(origin.is_finite(),"UC1 ocean WaterUnit live origin");
            rows[i]=[chunk.end as f32,offset.x*self.uv_scale,offset.z*self.uv_scale,
                if visible {1.} else {0.}].map(f32::to_bits);
            any_visible|=visible;
            let next=if chunk.kind==4 {near_offset+chunk.end-start}else{near_offset};
            if chunk.kind==4 {
                for (index,packed) in &self.near[near_offset..next] {
                    let v = near_vertex(packed,origin,self.uv_scale,&grid,params)
                        .context("UC1 ocean displaced vertex")?;
                    let base=super::SurfaceVertex::unpack(packed,self.origin.to_array(),self.uv_scale);
                    for lane in 0..3 { words[4*index+lane]=(v.position[lane]-base.position[lane]).to_bits(); }
                }
            } else {
                for index in start..chunk.end {
                    for (lane,v) in offset.to_array().into_iter().enumerate() {words[4*index+lane]=v.to_bits();}
                }
            }
            start=chunk.end;
            near_offset=next;
        }
        ensure!(near_offset==self.near.len(),"UC1 ocean near substreams underflow");
        Ok(DrawGeometry{displacement:words,units:rows,any_visible})
    }
}

pub(crate) fn encode_images(p: &Loaded, source: &dyn crysirror_core::service::AssetReader,
    receiver: &Receiver) -> Result<[Vec<u8>; 4]> {
    let mut images = [const { Vec::new() }; 4];
    for (slot, id) in receiver.textures.into_iter().enumerate() {
        let mut matched = p.directory.items.iter().filter(|item| item.kind == "VRAM_DESC"
            && p.u32(item.payload_offset as usize + 12).ok() == Some(id));
        let item = matched.next().context("UC1 ocean file sampler without original VRAM_DESC")?;
        ensure!(matched.next().is_none(), "UC1 ocean file sampler with ambiguous VRAM_DESC");
        let image = crate::texture::VramDesc::read(source, item.payload_offset)?;
        images[slot] = image.encode_native_2d_bc(source, p.directory.texture_base)?;
    }
    Ok(images)
}

impl BaseStream {
    /// Ship the verified register input layout to the render backend.
    /// Submission requires a completed job output and all scene sources.
    pub(crate) fn encode(&self, receiver: &Receiver) -> Result<Vec<u8>> {
        use crysirror_scene::program::*;
        use AttributeFormat::{Float32x2 as X2, Float32x3 as X3, Float32x4 as X4};
        let bindings = [
            BindingLayout::Uniform { group: 0, binding: 0, size: 9 },
            BindingLayout::Uniform { group: 0, binding: 1, size: DRAW_VERTICES as u32 },
            BindingLayout::Uniform { group: 0, binding: 2, size: DRAW_CHUNKS as u32 },
            BindingLayout::Uniform { group: 1, binding: 0, size: 44 },
        ].into_iter().chain(receiver.samplers.iter().flat_map(|s| {
            let slot = u32::from(s.slot)*2;
            [
                BindingLayout::Texture { group: 1, binding: slot + 1, dim: TextureKind::D2, sample: TextureSample::Float },
                BindingLayout::Sampler { group: 1, binding: slot + 2, comparison: false },
            ]
        })).collect();
        let attributes = [(0,0,X3),(1,64,X2),(2,12,X3),(3,24,X3),(4,48,X4),(5,36,X3)]
            .map(|(location,offset,format)| Attribute { location,offset,format }).into();
        let index_offset = self.vertex_count * 80;
        encode_package(&ProgramPackage {
            vertex: receiver.program_wgsl.clone(), fragment: receiver.program_wgsl.clone(), bindings,
            streams: vec![VertexStream { stride: 80, attributes, bytes: [0, index_offset] }],
            indices: Some([index_offset, index_offset + 4*self.index_count]), vertex_count: self.vertex_count, skin: None,
        }, &self.bytes)
    }
}

/// Define the authored geometry in the output layout of WaterDisp.
/// The simple 0x07e8 path attests this stream shape and UV scale,
/// not final stock vertices for profile 14: flag 4 loads the spectrum grid
/// before the kind 4 branch displaces the near geometry (SPU 0x026c/0x0624).
/// Keep this basis diagnostic until the grid and kind-specific kernels run.
pub(crate) fn base_stream(p: &Loaded, receiver: &Receiver, profile: &super::Uc1SurfaceProfile,
    origin: glam::Vec3) -> Result<BaseStream> {
    ensure!(profile.name == "dive-boat" && origin.is_finite(), "UC1 ocean profile or origin");
    let data = p.directory.items.iter().find(|i| i.kind == "WATER_DATA").context("UC1 ocean data item")?;
    let water = data.payload_offset as usize;
    let count = p.u32(water + 4)? as usize;
    ensure!(count <= 1024, "UC1 ocean units");
    let base = p.ptr(water + 8)?;
    let mut vertices = Vec::new();
    let mut near=Vec::new();
    let mut chunks=Vec::new();
    let empty_grid = vec![0;64*64*12];
    let grid=Grid::read(&empty_grid)?;
    let spectral=profile.spectral_job.context("UC1 ocean retail spectral job controls")?;
    let mut indices = Vec::new();
    let mut vertex_count = 0u32;
    let mut index_count = 0u32;
    for i in 0..count {
        let r = base + 0x70 * i;
        let (id, kind) = (p.u32(r + 12)?, p.u32(r + 16)?);
        if p.u32(r + 4)? != receiver.material || p.u32(r + 8)? != 14
            || !matches!((id, kind), (14,5) | (100,4)) { continue; }
        let (nv, nt) = (p.u32(r + 68)?, p.u32(r + 72)?);
        ensure!((1..=65_536).contains(&nv) && (1..=262_144).contains(&nt), "UC1 ocean base chunk bounds");
        let (vb, ib) = (p.ptr(r + 76)?, p.ptr(r + 80)?);
        for j in 0..nv as usize {
            let pos = vb + 40 * j;
            let raw: &[u8;40] = p.data.get(pos..pos+40).context("UC1 ocean source vertex")?.try_into()?;
            let v = if kind==4 {
                near.push((vertex_count as usize+j,*raw));
                near_vertex(raw,origin,profile.uv_scale,&grid,spectral).context("UC1 ocean base vertex")?
            } else {
                super::SurfaceVertex::unpack(raw, origin.to_array(), profile.uv_scale)
            };
            let payload = [v.position.as_slice(), &v.normal, &v.tangent, &v.bitangent, &v.flow_mask,
                &v.primary_uv, &v.detail_uv];
            for lane in payload.into_iter().flatten() {
                ensure!(lane.is_finite(), "UC1 ocean nonfinite source vertex");
                vertices.extend(lane.to_le_bytes());
            }
        }
        for j in 0..nt as usize * 3 {
            let local = u32::from(p.u16(ib + 2*j)?);
            ensure!(local < nv, "UC1 ocean base chunk index");
            indices.extend((vertex_count + local).to_le_bytes());
        }
        vertex_count += nv;
        chunks.push(Chunk{registry_index:i,end:vertex_count as usize,id,kind});
        index_count += nt * 3;
    }
    ensure!(vertex_count as usize == DRAW_VERTICES && chunks.len()==DRAW_CHUNKS && near.len() == receiver.surface_vertices as usize
        && index_count >= 3 * receiver.surface_triangles,
        "UC1 ocean base stream incomplete");
    vertices.extend(indices);
    Ok(BaseStream { vertex_count, index_count, job_flags: profile.job_flags, bytes: vertices,near,chunks })
}
pub(crate) fn read(p: &Loaded) -> Result<Option<Receiver>> {
    let item = |kind| p.directory.items.iter().find(|i| i.kind == kind).map(|i| i.payload_offset as usize);
    let (Some(water), Some(table)) = (item("WATER_DATA"), item("MATERIAL_TABLE_1")) else { return Ok(None) };
    let count = p.u32(water + 4)? as usize;
    ensure!(count <= 1024, "UC1 water slots");
    let base = p.ptr(water + 8)?;
    let mut native = None;
    for i in 0..count {
        let r = base + 0x70 * i;
        if p.u32(r + 12)? == 14 && p.u32(r + 16)? == 5 && p.u32(r + 8)? == 14 {
            ensure!(native.replace(r).is_none(), "UC1 ocean unit 14 must be unique in its package");
        }
    }
    let Some(r) = native else { return Ok(None) };
    let material = p.u32(r + 4)?;
    let (mut surface_chunks, mut surface_vertices, mut surface_triangles) = (0usize, 0u32, 0u32);
    for i in 0..count {
        let body = base + 0x70 * i;
        if p.u32(body + 4)? != material || p.u32(body + 12)? != 100
            || p.u32(body + 8)? != 14 || p.u32(body + 16)? != 4
        { continue; }
        let (vertices, triangles) = (p.u32(body + 0x44)?, p.u32(body + 0x48)?);
        ensure!((1..=65_536).contains(&vertices) && (1..=262_144).contains(&triangles), "UC1 ocean chunk size");
        let (v, ix) = (p.ptr(body + 76)?, p.ptr(body + 80)?);
        p.data.get(v..v + vertices as usize * 40).context("UC1 ocean vertex stream extent")?;
        p.data.get(ix..ix + triangles as usize * 6).context("UC1 ocean index stream extent")?;
        ensure!((0..triangles as usize * 3)
            .all(|j| p.u16(ix + j * 2).is_ok_and(|x| u32::from(x) < vertices)),
            "UC1 ocean surfacing triangle index");
        surface_chunks += 1;
        surface_vertices += vertices;
        surface_triangles += triangles;
    }
    ensure!(surface_chunks > 0, "UC1 ocean receiver has no registered surface chunks");
    let count = p.u32(table + 12)? as usize;
    ensure!(count <= 65536, "UC1 ocean material count");
    let list = p.ptr(table + 32)?;
    let mut found = None;
    for i in 0..count {
        let mat = p.ptr(list + i * 4)?;
        if p.u32(mat + 20)? == material {
            ensure!(found.replace(mat).is_none(), "duplicate UC1 ocean material key");
        }
    }
    let mat = found.context("UC1 ocean unit without its own material")?;
    if cstr(p, p.ptr(mat)?)? != "Levels/water/01-dive-boat/dive-boat-ocean-surface/surface_oceanMtl" {
        return Ok(None);
    }
    let count = p.u32(mat + 12)? as usize;
    ensure!(count == 21, "UC1 ocean material must have three original pass groups");
    let passes = p.ptr(mat + 16)?;
    let mut info: Option<Receiver> = None;
    let mut variants = [0; 3];
    for (i, ordinal) in [0, 7, 14].into_iter().enumerate() {
        let pass = p.ptr(passes + ordinal * 4)?;
        ensure!(p.u32(pass + 4)? == 0 && p.u32(pass + 8)? == 1 && p.u32(pass + 12)? == 0x12345,
            "UC1 ocean primary color pass");
        let data = p.ptr(p.ptr(pass + 16)?)?;
        ensure!(p.u16(data+0x20)?==0xf380 && p.u16(data+0x24)?==0x207
            && p.u16(data+0x26)?==0x203 && p.u32(data+0x2c)?==0x8006_8006
            && p.u32(data+0x30)?==0x0302_0303 && p.u32(data+0x34)?==0x0302_0303,
            "UC1 ocean stock transparent blend and depth controls");
        let index = p.u32(data)?;
        variants[i] = index;
        ensure!(index < p.u32(table + 8)?, "UC1 ocean shader index");
        let shaders = p.ptr(table + 0x1c)?;
        let shader = shaders + 24 * index as usize;
        let (vp, fp) = (p.ptr(shader + 16)?, p.ptr(shader + 20)?);
        let (vp_instructions, fp_bytes) = (p.u16(vp)?, p.u32(fp)?);
        ensure!(vp_instructions == 74 && fp_bytes == 0x1280, "UC1 ocean program size");
        let (v, f) = (vp + p.u32(vp + 16)? as usize, fp + p.u32(fp + 16)? as usize);
        let vp_code = p.data.get(v..v + 16 * vp_instructions as usize).context("UC1 ocean vertex extent")?;
        let fp_code = p.data.get(f..f + fp_bytes as usize).context("UC1 ocean fragment extent")?;
        ensure!(signature(vp_code) == 0xd951_feb3_26d3_e811 && signature(fp_code) == 0x165e_4741_cab5_8cb3,
            "only the mounted stock ocean shader is admitted");
        // At +0xec0 the microcode samples TEX unit 12; a metadata name
        // alone would not prove a reflected color read in this variant.
        let reflection_read = 0xec0;
        let fetch = p.u32(f + reflection_read)?.rotate_left(16);
        ensure!((fetch >> 24) & 63 == 0x17 && (fetch >> 17) & 15 == 12, "UC1 ocean reflection fetch");
        reflection_lookup_words(p, f)?;

        let n = p.u32(data + 16)? as usize;
        ensure!(n == 61, "UC1 ocean inline binding row count");
        let mut textures = [None; 4];
        let mut buffers = [None; 4];
        let mut samplers = Vec::new();
        let mut brightness = None;
        let mut jitter = None;
        let mut reflection_constants = [None; 4];
        let mut fragment_constants = vec![None; 43];
        let mut relocated = std::collections::BTreeSet::new();
        ensure!(p.u32(fp + 20)? == 43, "UC1 ocean fragment relocation slots");
        for j in 0..n {
            let row = data + 0x40 + 16 * j;
            let slot = p.u16(row)?;
            let class = p.u16(row + 6)?;
            if matches!(class, 0x100..=0x102) {
                let entry = fragment_constants.get_mut(slot as usize).context("UC1 ocean fragment constant slot")?;
                ensure!(entry.is_none(), "duplicate UC1 ocean fragment constant slot {slot}");
                let selector = p.u16(row + 2)?;
                let bytes = p.u16(row + 4)?;
                ensure!(matches!(bytes, 4 | 8 | 12 | 16), "UC1 ocean fragment constant width");
                let semantic = cstr(p, p.ptr(row + 12)?)?.to_owned();
                let source = match class {
                    0x100 => FragmentSource::Global(p.u32(row + 8)?),
                    0x101 => FragmentSource::Dynamic(cstr(p, p.ptr(row + 8)?)?.to_owned()),
                    _ => {
                        let at = p.ptr(row + 8)?;
                        let material = (0..usize::from(bytes / 4)).map(|i| p.f32(at + i * 4)).collect::<Result<Vec<_>>>()?;
                        ensure!(material.iter().all(|x| x.is_finite()), "UC1 ocean nonfinite material value");
                        FragmentSource::Material(material)
                    }
                };
                let patches = fp + p.u32(fp + 24 + 4 * slot as usize)? as usize;
                let count = p.u16(patches)? as usize;
                ensure!((1..=128).contains(&count), "UC1 ocean fragment relocation count");
                let mut offsets = Vec::with_capacity(count);
                for i in 0..count {
                    let offset = u32::from(p.u16(patches + 2 + i * 2)?) * 16;
                    ensure!(offset >= 16 && offset + 16 <= fp_bytes && relocated.insert(offset),
                        "UC1 ocean fragment relocation overlap/bounds");
                    let pc = f + offset as usize - 16;
                    let has_immediate = [4, 8, 12].into_iter()
                        .try_fold(false, |any, j| Ok::<_, anyhow::Error>(any || p.u32(pc + j)?.rotate_left(16) & 3 == 2))?;
                    ensure!(has_immediate, "UC1 ocean relocation does not point at an immediate");
                    offsets.push(offset);
                }
                *entry = Some(FragmentConstant { slot, semantic, selector, bytes, offsets, source });
            }
            match class {
                0x201 => {
                    let name = cstr(p, p.ptr(row + 8)?)?;
                    use OceanSamplerSource::*;
                    let (index, source) = match name {
                        "WakeMaskSampler" => (0, Wake),
                        "ReflectionBufferSampler" => (1, Reflection),
                        "PrimaryColorBufferSampler" => (2, PrimaryColor),
                        "PrimaryDepthBufferSampler" => (3, PrimaryDepth),
                        _ => anyhow::bail!("unsupported UC1 ocean runtime sampler {name}"),
                    };
                    ensure!(buffers[index].replace(slot).is_none(), "duplicate UC1 ocean runtime sampler");
                    samplers.push(OceanSampler::read(p, slot, p.ptr(row + 12)?, source)?);
                }
                0x202 => {
                    ensure!(slot < 4 && textures[slot as usize].is_none(), "invalid UC1 ocean material sampler");
                    let state = p.ptr(row + 12)?;
                    let id = p.u32(p.ptr(state)?)?;
                    textures[slot as usize] = Some(id);
                    samplers.push(OceanSampler::read(p, slot, state, OceanSamplerSource::File(id))?);
                }
                0x101 => {
                    let index = match cstr(p, p.ptr(row + 8)?)? {
                        "reflectionCameraPosition" => Some(0),
                        "worldReflectionMat0" => Some(1),
                        "worldReflectionMat1" => Some(2),
                        "worldReflectionMat3" => Some(3),
                        _ => None,
                    };
                    if let Some(index) = index {
                        ensure!(reflection_constants[index].replace(slot).is_none(), "duplicate UC1 ocean projection uniform");
                    }
                }
                0x102 => match cstr(p, p.ptr(row + 12)?)? {
                    "g_fReflectionBrightness" if slot == 16 => brightness = Some(p.f32(p.ptr(row + 8)?)?),
                    "g_fReflectionJitterBlend" if slot == 17 => jitter = Some(p.f32(p.ptr(row + 8)?)?),
                    _ => (),
                },
                _ => (),
            }
        }
        ensure!(buffers == [Some(11), Some(12), Some(13), Some(14)], "unexpected ocean runtime slot map");
        let [Some(camera), Some(x), Some(y), Some(w)] = reflection_constants else {
            anyhow::bail!("incomplete UC1 reflection projection bindings");
        };
        samplers.sort_by_key(|s| s.slot);
        let fragment_constants = fragment_constants.into_iter().collect::<Option<Vec<_>>>()
            .context("unbound UC1 ocean fragment constant")?;
        let reflection_constants = [camera, x, y, w];
        for (slot, offset) in reflection_constants.into_iter().zip([0xb80, 0xba0, 0xbc0, 0xbf0]) {
            ensure!(slot < 43, "UC1 ocean reflection constant outside relocation table");
            let patches = fp + p.u32(fp + 24 + 4 * slot as usize)? as usize;
            ensure!(p.u16(patches)? == 1 && p.u16(patches + 2)? as usize * 16 == offset,
                "UC1 ocean reflection coordinate patch");
        }
        let [Some(a),Some(b),Some(c),Some(d)] = textures else { anyhow::bail!("incomplete UC1 ocean file sampler map") };
        let brightness = brightness.context("UC1 stock ocean reflection gain")?;
        let jitter = jitter.context("UC1 stock ocean reflection jitter")?;
        ensure!(brightness.is_finite() && jitter.is_finite(), "nonfinite ocean reflection uniforms");
        let mut program_wgsl = vertex_wgsl(p, vp, v, usize::from(vp_instructions), data)?;
        fragment_wgsl(p, f, fp_bytes as usize, &fragment_constants, &mut program_wgsl)?;
        let value = Receiver { unit: 14, material, surface_chunks, surface_vertices, surface_triangles,
            variants: [0;3], vp_instructions, program_wgsl, fp_bytes,
            reflection_slot: 12, reflection_read, reflection_constants, fragment_constants, brightness, jitter, textures: [a,b,c,d], samplers };
        ensure!(info.as_ref().is_none_or(|old| old == &value), "UC1 ocean variants disagree");
        info = Some(value);
    }
    Ok(info.map(|mut v| { v.variants = variants; v }))
}
