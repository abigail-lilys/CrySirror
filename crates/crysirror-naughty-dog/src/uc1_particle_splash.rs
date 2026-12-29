// SPDX-License-Identifier: MPL-2.0
//! Original UC1 splashfoam receiver. The independently
//! authored 22-command birth and 30-command advance VM own the live packets.
use crate::{
    mesh::Loaded,
    water_program::{emit_rsx_vertex_ops, store_water_fp, water_fp_expression, water_fp_source},
};
use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeMap, fmt::Write};

pub(crate) const MATERIAL: u32 = 0x13345b78;
pub(crate) const LIMIT: usize = 100;
pub(crate) const FILES: [u32; 2] = [0x2d6f8103, 0xd59d59eb];

fn literal(v: [f32; 4]) -> Result<String> {
    ensure!(
        v.into_iter().all(f32::is_finite),
        "UC1 splashfoam nonfinite literal"
    );
    Ok(format!(
        "vec4f({:?},{:?},{:?},{:?})",
        v[0], v[1], v[2], v[3]
    ))
}

pub(crate) fn wgsl(p: &Loaded, vp: usize, fp: usize, pass: usize) -> Result<String> {
    ensure!(
        (
            p.u16(vp)?,
            p.u32(vp + 20)?,
            p.u32(fp)?,
            p.u32(fp + 20)?,
            p.u32(pass + 16)?
        ) == (19, 1, 928, 6, 16),
        "UC1 splashfoam original GPU extent"
    );
    for (i, word) in [
        0x7a800000, 0x02070203, 0, 0x80068006, 0x03020303, 0x00010303,
    ]
    .into_iter()
    .enumerate()
    {
        ensure!(
            p.u32(pass + 32 + 4 * i)? == word,
            "UC1 splashfoam state {i}"
        );
    }
    let name = |at| -> Result<&str> {
        let str = p.data.get(at..).context("UC1 splashfoam name bounds")?;
        let end = str
            .iter()
            .take(128)
            .position(|c| *c == 0)
            .context("UC1 splashfoam name terminator")?;
        Ok(std::str::from_utf8(&str[..end])?)
    };
    let mut s = String::from(
        r#"
struct Particle { world:mat4x4f,radial:vec4f,color:vec4f };
struct SplashVertex { vp:mat4x4f, sun:vec4f, scale:vec4f,tint:vec4f, particles:array<Particle,100> };
struct V {
    @builtin(position) pos:vec4f, @location(0) col0:vec4f,
    @location(1) t0:vec4f,@location(2) t1:vec4f,@location(3) t2:vec4f,@location(4) t4:vec4f,
};
@group(0) @binding(0) var<uniform> g:SplashVertex;
@vertex fn vs_main(@location(0) pos:vec3f,@location(1) uv:vec2f,@location(2) idx:f32)->V{
    let row=g.particles[u32(idx)];
    if row.color.w==0. {
        return V(vec4f(2.,2.,0.,1.),vec4f(0.),vec4f(0.),vec4f(0.),vec4f(0.),vec4f(0.));
    }
    let attr0=vec4f(pos,1.);let attr1=vec4f(uv,0.,1.); let attr4=row.color;
    let t=transpose(row.world);let vp=transpose(g.vp);
    let c4=t[0];let c5=t[1];let c6=t[2];let c7=t[3];
    let c16=vp[0];let c17=vp[1];let c18=vp[2];let c19=vp[3];
    let c467=g.sun;let c466=g.scale;let c465=g.tint;let c464=row.radial;
    var r:array<vec4f,64>;var o:array<vec4f,16>;
"#,
    );
    for (i, (slot, class, width, semantic)) in [
        (4, 0, 64, "g_mWorld"),
        (16, 0, 64, "g_mVP"),
        (467, 0, 16, "g_leGameLightDatabase.dirLightArray[0].color"),
        (466, 0, 12, "g_particleLightScale"),
        (465, 0, 12, "g_particleTint"),
        (464, 1, 16, "radialLength"),
        (463, 2, 4, "g_fDepthBlend"),
    ]
    .into_iter()
    .enumerate()
    {
        let row = pass + 64 + i * 16;
        ensure!(
            (p.u16(row)?, p.u16(row + 6)?, p.u16(row + 4)?) == (slot, class, width)
                && name(p.ptr(row + if class == 1 { 8 } else { 12 })?)? == semantic,
            "UC1 splashfoam vertex register {i}"
        );
        if class == 2 {
            writeln!(
                s,
                "let c{slot}={};",
                literal([p.f32(p.ptr(row + 8)?)?, 0., 0., 0.])?
            )?;
        }
    }
    ensure!(
        p.u32(vp + 24)? == 462,
        "UC1 splashfoam stock inline vertex register"
    );
    let off = (vp + 28 + 15) & !15;
    writeln!(
        s,
        "let c462={};",
        literal([
            p.f32(off)?,
            p.f32(off + 4)?,
            p.f32(off + 8)?,
            p.f32(off + 12)?
        ])?
    )?;
    emit_rsx_vertex_ops(p, vp + p.u32(vp + 16)? as usize, 19, &mut s, |idx| {
        ensure!(matches!(idx, 0 | 1 | 4), "UC1 splashfoam vertex attribute");
        Ok(format!("attr{idx}"))
    })?;
    s.push_str("return V(o[0],o[1],o[7],o[8],o[9],o[11]);}\n");
    let mut patches = BTreeMap::new();
    for (i, (class, width, semantic, where_)) in [
        (0x101, 16, "g_vScreenSizeParam", &[0x30, 0x10][..]),
        (0x100, 12, "g_particleAmbient", &[0x100]),
        (0x100, 16, "g_fogRangeInfo", &[0x1a0, 0x160, 0x120]),
        (0x100, 12, "g_fogColorInfo", &[0x340, 0x260]),
        (0x100, 8, "g_fogDensityInfo", &[0x310]),
        (0x100, 16, "g_screenViewParameter", &[0x2e0, 0x290]),
    ]
    .into_iter()
    .enumerate()
    {
        let row = pass + 64 + (7 + i) * 16;
        ensure!(
            (p.u16(row)? as usize, p.u16(row + 6)?, p.u16(row + 4)?) == (i, class, width)
                && name(p.ptr(row + 12)?)? == semantic,
            "UC1 splashfoam fragment register {i}"
        );
        let reloc = fp + p.u32(fp + 24 + i * 4)? as usize;
        ensure!(
            p.u16(reloc)? as usize == where_.len(),
            "UC1 splashfoam relocation count"
        );
        for (j, &off) in where_.iter().enumerate() {
            ensure!(
                p.u16(reloc + 2 + 2 * j)? as usize * 16 == off
                    && patches.insert(off, (i, width)).is_none(),
                "UC1 splashfoam register relocation"
            );
        }
    }
    for (i, (unit, texture)) in [(11, None), (1, Some(FILES[1])), (0, Some(FILES[0]))]
        .into_iter()
        .enumerate()
    {
        let row = pass + 64 + (13 + i) * 16;
        let data = p.ptr(row + 12)?;
        let got = (
            p.u16(row)?,
            p.u16(row + 6)?,
            p.u32(data + 4)?,
            p.u32(data + 8)?,
            p.u32(data + 28)?,
        );
        if let Some(id) = texture {
            ensure!(
                got == (
                    unit,
                    0x202,
                    0x2703,
                    0x2601,
                    if unit == 1 { 0x700000 } else { 0 }
                ) && p.u32(p.ptr(data)?)? == id,
                "UC1 splashfoam authored file {unit}"
            );
        } else {
            ensure!(
                got == (unit, 0x201, 0x2600, 0x2600, 0)
                    && name(p.ptr(row + 8)?)? == "CurrentDepthBufferSampler",
                "UC1 splashfoam native D24"
            );
        }
    }
    s.push_str(
        r#"
struct SplashFragment { k:array<vec4f,6>, window_xy:vec4f };
@group(1) @binding(0) var<uniform> frag:SplashFragment;
@group(1) @binding(1) var tex0:texture_2d<f32>;
@group(1) @binding(2) var smp0:sampler;
@group(1) @binding(3) var tex1:texture_2d<f32>;
@group(1) @binding(4) var smp1:sampler;
@group(1) @binding(23) var tex11:texture_2d<f32>;
@group(1) @binding(24) var smp11:sampler;
@fragment fn fs_main(i:V)->@location(0) vec4f{
    var r:array<vec4f,64>;var h:array<vec4f,64>;var cc=vec4f(0.);
    let xy=frag.window_xy;
    let window=vec4f(fma(i.pos.xy,xy.xy,xy.zw),i.pos.zw);
"#,
    );
    let base = fp + p.u32(fp + 16)? as usize;
    let mut pc = 0;
    let mut n = 0;
    let mut samples = vec![];
    loop {
        ensure!(pc + 16 <= 928, "UC1 splashfoam shader termination");
        n += 1;
        let at = base + pc;
        let w = [p.u32(at)?, p.u32(at + 4)?, p.u32(at + 8)?, p.u32(at + 12)?]
            .map(|x| x.rotate_left(16));
        let [d, a, b, c] = w;
        let op = d >> 24 & 63;
        let regs = [a, b, c];
        let mut next = pc + 16;
        let mut k = String::new();
        if regs.iter().any(|x| x & 3 == 2) {
            ensure!(next + 16 <= 928, "UC1 splashfoam inline data");
            let at = base + next;
            let lanes = [p.u32(at)?, p.u32(at + 4)?, p.u32(at + 8)?, p.u32(at + 12)?]
                .map(|x| f32::from_bits(x.rotate_left(16)));
            k = match patches.remove(&next) {
                Some((slot, 16)) => format!("frag.k[{slot}]"),
                Some((slot, 12)) => format!("vec4f(frag.k[{slot}].xyz,{:?})", lanes[3]),
                Some((slot, 8)) => {
                    format!("vec4f(frag.k[{slot}].xy,{:?},{:?})", lanes[2], lanes[3])
                }
                Some(_) => bail!("UC1 splashfoam invalid relocation lanes"),
                None => literal(lanes)?,
            };
            next += 16;
        }
        let src = |j| {
            water_fp_source(regs[j], d, j, &k, |idx| {
                Ok(match idx {
                    0 => "window".to_owned(),
                    1 => "i.col0".to_owned(),
                    4 | 5 | 6 | 8 => format!("i.t{}", idx - 4),
                    _ => bail!("UC1 splashfoam fragment attribute {idx}"),
                })
            })
        };
        let x = src(0)?;
        let e = water_fp_expression(op, ((d >> 17) & 15) as u8, &x, src, |unit, x| {
            ensure!(matches!(unit, 0 | 1 | 11), "UC1 splashfoam sampled unit");
            samples.push((pc, unit));
            Ok(format!("textureSample(tex{unit},smp{unit},({x}).xy)"))
        })?;
        store_water_fp(&mut s, e, pc, w)?;
        pc = next;
        if d & 1 != 0 {
            ensure!(d == 0x09000e81, "UC1 splashfoam output register");
            break;
        }
    }
    ensure!(
        (pc, n, samples.as_slice()) == (928, 38, &[(0x130, 11), (0x240, 1), (0x360, 0)])
            && patches.is_empty(),
        "UC1 splashfoam shader receipt"
    );
    s.push_str("return h[0];}\n");
    let m = naga::front::wgsl::parse_str(&s)
        .map_err(|e| anyhow::anyhow!("{}", e.emit_to_string(&s)))?;
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::SHADER_FLOAT16_IN_FLOAT32,
    )
    .validate(&m)
    .map_err(|e| anyhow::anyhow!("{}", e.emit_to_string(&s)))?;
    Ok(s)
}

/// The legacy float/curve helpers used by the authored spray. Constant
/// writes are per invocation (temporary scalar registers in the SPU bank),
/// never changes to the loaded DC module or to another emitter's state.
pub(super) struct SprayVm<'a> {
    pub(super) particle: [u32; 32],
    pub(super) owner: &'a [u32; 32],
    pub(super) scratch: Vec<u32>,
    pub(super) curves: &'a [[f32; 24]],
    pub(super) seed: u16,
    pub(super) clock: f32,
    pub(super) phase_origin: f32,
}
impl SprayVm<'_> {
    fn read(&self, off: u16) -> Result<u32> {
        ensure!(off % 4 == 0, "unaligned UC1 splash operand");
        let (b, i): (&[u32], u16) = match off {
            0..=127 => (&self.particle, off),
            128..=255 => (self.owner, off - 128),
            384.. => (&self.scratch, off - 384),
            _ => bail!("unsupported UC1 splash VM address bank"),
        };
        b.get(usize::from(i / 4))
            .copied()
            .context("UC1 splash VM operand range")
    }
    fn f(&self, off: u16) -> Result<f32> {
        Ok(f32::from_bits(self.read(off)?))
    }
    fn v(&self, off: u16) -> Result<[f32; 3]> {
        Ok([self.f(off)?, self.f(off + 4)?, self.f(off + 8)?])
    }
    fn put(&mut self, off: u16, value: u32) -> Result<()> {
        ensure!(off % 4 == 0, "unaligned UC1 splash result");
        let (b, i): (&mut [u32], u16) = match off {
            0..=127 => (&mut self.particle, off),
            384.. => (&mut self.scratch, off - 384),
            _ => bail!("UC1 splash cannot write another owner"),
        };
        *b.get_mut(usize::from(i / 4))
            .context("UC1 splash VM result range")? = value;
        Ok(())
    }
    fn curve(&self, first: u16, last: u16, t: f32) -> Result<f32> {
        if first > last {
            return Ok(0.);
        }
        let curves = self
            .curves
            .get(usize::from(first)..=usize::from(last))
            .context("UC1 splash VM curve range")?;
        for p in curves {
            if !(p[0] < t && t < p[7]) {
                continue;
            }
            for j in 0..4 {
                let (start, end) = (p[j], p[j + 4]);
                if !(start <= t && t < end) {
                    continue;
                }
                let q = (t - start) / (end - start);
                let u = 1. - q;
                let (a, b, c, d) = (p[8 + j], p[12 + j], p[16 + j], p[20 + j]);
                // De Casteljau in original lane/FMA order (0xae70..0xaeb4).
                let ab = q.mul_add(b, u * a);
                let bc = q.mul_add(c, u * b);
                let cd = q.mul_add(d, u * c);
                let abc = q.mul_add(bc, u * ab);
                let bcd = q.mul_add(cd, u * bc);
                return Ok(q.mul_add(bcd, u * abc));
            }
        }
        Ok(0.)
    }
    fn execute(&mut self,script:&[crate::uc1_particles::LegacyDispatch])->Result<()>{
        self.dispatch(script,None,false)
    }
    pub(super) fn execute_flame(&mut self,script:&[crate::uc1_particles::LegacyDispatch], materials:u16)->Result<()>{
        ensure!(materials==6,"original brazier legacy material count");
        self.dispatch(script,Some(materials),false)
    }
    pub(super) fn execute_flicker(&mut self,script:&[crate::uc1_particles::LegacyDispatch])->Result<()>{
        self.dispatch(script,None,true)
    }
    fn dispatch(&mut self,script:&[crate::uc1_particles::LegacyDispatch],materials:Option<u16>,flicker:bool)->Result<()>{
        use crate::uc1_particles::LegacyDispatch;
        let mut pc=0;
        while let Some(LegacyDispatch{opcode,arguments:[dst,a,b,c,x,y,z]})=script.get(pc).copied(){
            pc+=1;
            ensure!(
                x == 0 && y == 0 && z == 0,
                "UC1 splash unsupported trailing fields"
            );
            let scalar = match opcode {
                0x01 => {
                    let buckets=self.f(c)?;
                    ensure!(buckets==0. || materials.is_some() && buckets.abs()>=2.
                        && buckets.is_finite(),"UC1 particle random quantization range");
                    let mut draw = f32::from(self.seed) * (1. / 65536.);
                    self.seed = self.seed.wrapping_mul(25173).wrapping_add(13849);
                    if buckets!=0.{
                        // 0x6c8c..0x6ce8: truncate the bucket, then
                        // use (n - 1) for positive/equal-end bins or
                        // -n for a negative bin count.
                        draw=(draw*buckets).trunc()/if buckets>0.{buckets-1.}else{-buckets};
                    }
                    let (base, span) = (self.f(a)?, self.f(b)?);
                    // The negative span branch (0xccd8..0xcd04) samples
                    // symmetrically about base; it is not a one-sided range.
                    (if span < 0. {
                        span.mul_add(-2. * draw, span + base)
                    } else {
                        draw.mul_add(span, base)
                    })
                    .to_bits()
                }
                0x02 => self.curve(a, b, self.f(c)?)?.to_bits(),
                0x04 => self.read(a)?,
                0x36 if flicker=>{
                    // 0x7048 copies its independent RNG into the
                    // first halfword at particle +0x4c, not the stream
                    // seed used by scalar random commands.
                    ensure!([dst,a,b,c]==[4,0,0,0],"native flicker RNG operand");
                    let old=self.read(76)?;
                    let rng=((old>>16) as u16).wrapping_mul(25173).wrapping_add(13849);
                    self.put(76,(u32::from(rng)<<16)|(old&0xffff))?;
                    continue;
                }
                0x37 | 0x3a | 0x3b if flicker=>{
                    let take=match opcode{
                        0x37=>a==0 && b==0,
                        0x3a=>self.f(b)?>self.f(a)?,
                        0x3b=>self.f(a)?<=self.f(b)?,
                        _=>unreachable!(),
                    };
                    ensure!(c==0 && pc+usize::from(dst)<=script.len(),"native flicker branch");
                    if take{pc+=usize::from(dst);}
                    continue;
                }
                0x31 if materials.is_some()=>{
                    // 0x7230..0x7274 converts toward zero and writes only
                    // the material byte (not the owner's higher bytes).
                    ensure!(a==0 && b==0 && c==0,"legacy flame material operand");
                    let id=self.f(dst)?;
                    ensure!(id.is_finite() && id>=0. && id<f32::from(materials.unwrap()),
                        "legacy flame selected material slot");
                    let index=(id as u32)&0xff;
                    self.put(28,(self.read(28)?&!0xff)|index)?;
                    continue;
                }
                0x32 if materials.is_some()=>{
                    // 0x7200..0x722c -> 0x70e8 converts the native
                    // emitter's material-count word to particle float.
                    ensure!(a==0 && b==0 && c==0,"legacy flame material count operand");
                    f32::from(materials.unwrap()).to_bits()
                }
                0x06 => (self.f(a)? + self.f(b)?).to_bits(),
                0x08 => (self.f(a)? * self.f(b)?).to_bits(),
                0x09 => (self.f(a)? / self.f(b)?).to_bits(),
                0x0b => self.f(b)?.mul_add(self.f(c)?, self.f(a)?).to_bits(),
                0x0c => (-self.f(b)?).mul_add(self.f(c)?, self.f(a)?).to_bits(),
                0x10 => self.f(a)?.max(self.f(b)?).min(self.f(c)?).to_bits(),
                0x11 => {
                    let wrap = |x: f32| if x < 0. { x + 209715.1875 } else { x };
                    let t = wrap(self.clock - self.f(96)?) - self.phase_origin;
                    (if t > 209715.1875 { t - 209715.1875 } else { t }).to_bits()
                }
                0x2d if materials.is_some()=>{
                    // 0x75d8 -> 0x74f8 composes this Y-axis quaternion
                    // before the later 0x2b owner-frame transform.
                    let p=self.v(a)?;
                    let theta=self.f(b)?;
                    ensure!(c==0 && theta.is_finite(),"legacy flame yaw");
                    let (wave,crest)=theta.sin_cos();
                    let v=[crest.mul_add(p[0],wave*p[2]),p[1],(-wave).mul_add(p[0],crest*p[2])];
                    for (i,x) in v.into_iter().enumerate(){self.put(dst+4*i as u16,x.to_bits())?;}
                    continue;
                }
                0x14 | 0x16 | 0x19 | 0x1b | 0x2b => {
                    let v = match opcode {
                        0x14 => [self.f(a)?, self.f(b)?, self.f(c)?],
                        0x16 => {
                            let (a, b) = (self.v(a)?, self.v(b)?);
                            std::array::from_fn(|i| a[i] + b[i])
                        }
                        0x19 => {
                            let (a, b, c) = (self.v(a)?, self.v(b)?, self.f(c)?);
                            std::array::from_fn(|i| c.mul_add(b[i], a[i]))
                        }
                        0x1b => {
                            let (a, b) = (self.v(a)?, self.f(b)?);
                            a.map(|x| x * b)
                        }
                        0x2b => {
                            let (q, v, w) = (self.v(a)?, self.v(b)?, self.f(a + 12)?);
                            let cross = |a: [f32; 3], b: [f32; 3]| -> [f32; 3] {
                                std::array::from_fn(|i| {
                                    let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                                    (-b[j]).mul_add(a[k], a[j] * b[k])
                                })
                            };
                            let d = cross(q, v);
                            let e = cross(q, d);
                            std::array::from_fn(|i| 2f32.mul_add(w.mul_add(d[i], e[i]), v[i]))
                        }
                        _ => unreachable!(),
                    };
                    for (i, x) in v.into_iter().enumerate() {
                        self.put(dst + 4 * i as u16, x.to_bits())?;
                    }
                    continue;
                }
                _ => bail!("UC1 splash VM opcode {opcode:#x}"),
            };
            self.put(dst, scalar)?;
        }
        Ok(())
    }
}

#[test]
fn spray_scalar_and_curves_match_independent_stock_spu_instructions() -> Result<()> {
    use crate::uc1_particles::LegacyDispatch;
    let owner = [0; 32];
    // Two original cubic curve rows from the mounted module were executed
    // instruction-by-instruction outside this translation; these expected
    // values test raw lane order, strict outer boundaries and inner knots.
    let curves = [
        [
            0.,
            0.,
            0.,
            0.,
            1.,
            1.,
            1.,
            1.,
            0.5,
            0.,
            0.,
            0.,
            2.209157943725586,
            0.,
            0.,
            0.,
            2.,
            0.,
            0.,
            0.,
            2.,
            0.,
            0.,
            0.,
        ],
        [
            0., 0.1, 0.9, 0., 0.1, 0.9, 1., 1., 0., 1., 1., 0., 0., 1., 1., 0., 1., 1., 0., 0., 1.,
            1., 0., 0.,
        ],
    ];
    let mut vm = SprayVm {
        owner: &owner,
        particle: [0; 32],
        scratch: vec![0; 44],
        curves: &curves,
        seed: 0x1234,
        clock: 1.25,
        phase_origin: 0.,
    };
    vm.scratch[..4].copy_from_slice(&[1f32, 4., 0., 0.].map(f32::to_bits));
    vm.particle[24] = 1f32.to_bits();
    vm.execute(&[
        LegacyDispatch {
            opcode: 1,
            arguments: [464, 384, 388, 392, 0, 0, 0],
        },
        LegacyDispatch {
            opcode: 0x11,
            arguments: [468, 0, 0, 0, 0, 0, 0],
        },
    ])?;
    assert_eq!(
        (vm.f(464)?, vm.f(468)?, vm.seed),
        (
            1.284423828125,
            0.25,
            0x1234u16.wrapping_mul(25173).wrapping_add(13849)
        )
    );
    for (row, t, want) in [
        (0, 0., 0.),
        (0, 0.025, 0.6246232986450195),
        (0, 0.25, 1.4554259777069092),
        (0, 0.95, 2.001302719116211),
        (0, 1., 0.),
        (1, 0.025, 0.15625),
        (1, 0.05, 0.5),
        (1, 0.1, 1.),
        (1, 0.9, 1.),
        (1, 0.95, 0.5),
        (1, 1., 0.),
    ] {
        assert!(
            (vm.curve(row, row, t)? - want).abs() < 1e-6,
            "curve {row} timestamp {t}"
        );
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn verify_mounted_vm(bytes: &[u8]) -> Result<()> {
    use crate::{
        dc::{Dc, sid},
        uc1_particles::Bank,
    };
    let bank = Bank::parse(bytes)?;
    let id = sid("group-jungle-falls-mist4");
    let group = bank.groups.get(&id).context("stock splash group")?;
    let e = group.emitters.get(1).context("stock splash child")?;
    let profile = group.splash.as_ref().context("mounted spray schedule")?;
    for (distance, stride) in [
        (0., Some(256)),
        (30., Some(256)),
        (40., Some(320)),
        (55., Some(512)),
        (75., Some(2560)),
        (80., None),
        (85., None),
    ] {
        assert_eq!(profile.stride_q8(distance), stride);
    }
    assert_eq!(
        (
            e.name.as_str(),
            e.variant,
            e.materials.as_slice(),
            e.dispatch[0].len(),
            e.dispatch[1].len()
        ),
        ("part-jungle-falls-splash4", 0x200, &[MATERIAL][..], 22, 30)
    );
    let mut dc = Dc::default();
    dc.load(sid("particles"), bytes)?;
    let addr = dc.symbols[&id];
    assert_eq!(dc.mem.u32(addr + 0x10)?, 2);
    let curve = dc.mem.u32(addr + 0x20)?;
    let curves =
        [0, 96].map(|o| std::array::from_fn(|i| dc.mem.f32(curve + o + 4 * i as u32).unwrap()));
    let mut owner = [0; 32];
    let q = [0., 0.4617487788, 0., 0.8870107532].map(f32::to_bits);
    owner[..4].copy_from_slice(&q);
    owner[4..7].copy_from_slice(&[-23.30714989, 1.00389193, 79.81252289].map(f32::to_bits));
    owner[8..11].fill(1f32.to_bits());
    let mut particle = [0; 32];
    particle[..4].copy_from_slice(&q);
    particle[8..11].fill(1f32.to_bits());
    particle[24] = 1f32.to_bits();
    let mut vm = SprayVm {
        particle,
        owner: &owner,
        scratch: group.constants.clone(),
        curves: &curves,
        seed: 0x1234,
        clock: 1.,
        phase_origin: 0.,
    };
    vm.execute(&e.dispatch[0])?;
    let approx = |a: f32, b: f32| assert!((a - b).abs() < 1e-5, "native {b}, host {a}");
    for (i, b) in [-22.81605339, 0.70389193, 79.11116028]
        .into_iter()
        .enumerate()
    {
        approx(vm.f(16 + i as u16 * 4)?, b);
    }
    for (i, b) in [0.17425074, 0.2093567, 0.19518641].into_iter().enumerate() {
        approx(vm.f(48 + i as u16 * 4)?, b);
    }
    approx(vm.f(32)?, 0.41907045);
    approx(vm.f(68)?, 0.01785177);
    assert_eq!(vm.seed, 0x82f6);
    for (t, size, alpha, seed) in [
        (1. / 60., 0.28717601, 0.00000528, 0x6fb5),
        (2. / 60., 0.26004419, 0.00003189, 0xc888),
        (0.25, 0.29375765, 0.00215072, 0xbfdf),
    ] {
        vm.clock = 1. + t;
        vm.scratch.copy_from_slice(&group.constants);
        vm.execute(&e.dispatch[1])?;
        approx(vm.f(32)?, size);
        approx(vm.f(60)?, alpha);
        assert_eq!(vm.seed, seed);
    }
    Ok(())
}

/// Same four published PPU quad vertices for each item. A single accepted
/// sphere packet yields a destination draw with up to 100 slots per original
/// owner; inactive slots produce degenerate geometry without depth writes.
pub(crate) fn batch_package(wgsl: &str) -> Result<Vec<u8>> {
    use crysirror_scene::program::*;
    let mut vs = Vec::with_capacity(24 * 4 * LIMIT + 6 * 4 * LIMIT);
    for i in 0..LIMIT {
        for row in super::shaft::STOCK_QUAD {
            vs.extend(row.into_iter().chain([i as f32]).flat_map(f32::to_le_bytes));
        }
    }
    let end = vs.len() as u32;
    for i in 0..LIMIT as u32 {
        vs.extend(
            super::shaft::STOCK_QUAD_INDICES
                .map(|j| 4 * i + j)
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
    }
    let mut bindings = vec![
        BindingLayout::Uniform {
            group: 0,
            binding: 0,
            size: 7 + 6 * LIMIT as u32,
        },
        BindingLayout::Uniform {
            group: 1,
            binding: 0,
            size: 7,
        },
    ];
    for unit in [0, 1, 11] {
        bindings.push(BindingLayout::Texture {
            group: 1,
            binding: 1 + unit * 2,
            dim: TextureKind::D2,
            sample: TextureSample::Float,
        });
        bindings.push(BindingLayout::Sampler {
            group: 1,
            binding: 2 + unit * 2,
            comparison: false,
        });
    }
    encode_package(
        &ProgramPackage {
            vertex: wgsl.into(),
            fragment: wgsl.into(),
            bindings,
            skin: None,
            vertex_count: 4 * LIMIT as u32,
            indices: Some([end, vs.len() as u32]),
            streams: vec![VertexStream {
                stride: 24,
                bytes: [0, end],
                attributes: vec![
                    Attribute {
                        location: 0,
                        offset: 0,
                        format: AttributeFormat::Float32x3,
                    },
                    Attribute {
                        location: 1,
                        offset: 12,
                        format: AttributeFormat::Float32x2,
                    },
                    Attribute {
                        location: 2,
                        offset: 20,
                        format: AttributeFormat::Float32x1,
                    },
                ],
            }],
        },
        &vs,
    )
}

#[cfg(test)]
pub(crate) fn verify_mounted_batch(wgsl: &str) -> Result<()> {
    use crysirror_scene::program::*;
    let out = batch_package(wgsl)?;
    let (packet, bin) = decode_package(&out)?;
    assert_eq!(packet.vertex_count, 400);
    assert_eq!(packet.indices, Some([9600, 12000]));
    assert!(matches!(
        packet.bindings[0],
        BindingLayout::Uniform {
            group: 0,
            binding: 0,
            size: 607
        }
    ));
    for i in [0, 24 * 4, 24 * 4 * 99] {
        assert_eq!(
            f32::from_le_bytes(bin[i + 20..i + 24].try_into().unwrap()),
            (i / (24 * 4)) as f32
        );
    }
    Ok(())
}

/// Sphere packet variant 0x200 shares the projected shell of 0x204. Its
/// extra scalar at particle+0x5c rotates the camera-facing X/Y axes before
/// the low-detail color shader runs. This corresponds to the non-volumetric
/// splash draw, not the persistent mist ray-volume packet.
fn stock_rolled_sphere(
    center: glam::Vec3,
    eye: glam::Vec3,
    forward: glam::Vec3,
    up: glam::Vec3,
    radius_scale: f32,
    near: f32,
    facing_full: f32,
    roll: f32,
) -> Option<(glam::Mat4, [f32; 4])> {
    let (mut m, radial) = super::mist::stock_sphere_quad(
        center,
        eye,
        forward,
        up,
        glam::Vec3::splat(radius_scale),
        near,
        facing_full,
    )?;
    let (s, c) = roll.sin_cos();
    let (x, y) = (m.x_axis, m.y_axis);
    m.x_axis = c * x + s * y;
    m.y_axis = -s * x + c * y;
    m.is_finite().then_some((m, radial))
}

#[test]
fn spray_projection_roll_and_near_cap_match_original_spu() {
    use glam::Vec3;
    for (p, roll, expected) in [
        (
            [0., 0., -8.],
            0.5,
            [
                [0.36858466, 0.20135872, 0., 0.],
                [-0.20135872, 0.36858466, 0., 0.],
                [0., 0., 0.41999999, 0.],
                [0., 0., -7.78999996, 1.],
            ],
        ),
        (
            [2., -3., -9.],
            0.5,
            [
                [0.37175873, 0.19494228, 0.01389118, 0.],
                [-0.18242405, 0.35683945, -0.12564659, 0.],
                [-0.06931151, 0.10396726, 0.39590177, 0.],
                [1.96266663, -2.94400001, -8.78999996, 1.],
            ],
        ),
        (
            [1., 2., -0.2],
            1.0,
            [
                [0.22692692, 0.35341781, 0., 0.],
                [-0.35341781, 0.22692692, 0., 0.],
                [0., 0., 0.41999999, 0.],
                [1., 2., -0.10000000, 1.],
            ],
        ),
    ] {
        let (quad, radial) = stock_rolled_sphere(
            p.into(),
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::Y,
            0.42,
            0.1,
            10.,
            roll,
        )
        .unwrap();
        for (a, b) in quad
            .to_cols_array()
            .into_iter()
            .zip(expected.into_iter().flatten())
        {
            assert!((a - b).abs() < 2e-6, "SPU geometry {b}, host {a}");
        }
        assert_eq!(radial[..3], [0.21; 3]);
    }
}

/// Only the attested fixed-descriptor stationary waterfall variant is
/// installed. Movable or burst-mode emitters have different SPU paths.
#[derive(Clone, Debug)]
pub(crate) struct Profile {
    distance: [f32; 2],
    rate: f32,
    faces_at: f32,
    visibility: super::ShaftDistance,
    curves: [[f32; 24]; 2],
}
impl Profile {
    pub(crate) fn read(m: &crate::dc::Memory, group: u32, e: u32) -> Result<Self> {
        ensure!(
            m.u32(group + 0x10)? == 2
                && m.u32(group + 0x14)? == 4
                && m.u32(e + 4)? == 0
                && m.u32(e + 16)? == 1
                && m.u32(e + 20)? == 0
                && m.u32(e + 24)? == 0x30001
                && m.u32(e + 28)? == LIMIT as u32,
            "UC1 splash fixed-descriptor profile"
        );
        let table = m.u32(group + 0x24)?;
        ensure!(
            m.u32(table + 20)? == 0x07000000,
            "UC1 spray rate descriptor"
        );
        let rate = m.f32(table + 4)?;
        let distance = [m.f32(e + 8)?, m.f32(e + 12)?];
        let faces_at = m.f32(e + 0xe8)?;
        ensure!(
            (distance, rate, faces_at) == ([30., 80.], 1., 10.),
            "UC1 spray distance/interval/geometry profile"
        );
        let read = |off| m.f32(e + off);
        let visibility =
            super::ShaftDistance::new([read(0xc0u32)?, read(0xc4)?, read(0xc8)?, read(0xcc)?])
                .context("UC1 spray authored visibility")?;
        let at = m.u32(group + 0x20)?;
        let mut curves = [[0.; 24]; 2];
        for (i, v) in curves.iter_mut().flatten().enumerate() {
            *v = m.f32(at + i as u32 * 4)?;
            ensure!(v.is_finite(), "UC1 spray original curve nonfinite");
        }
        Ok(Self {
            rate,
            distance,
            faces_at,
            visibility,
            curves,
        })
    }
    /// particle_update 0xfe40..10110: separable distance ramp times the
    /// original fixed descriptor, then reciprocal and unsigned phase.
    fn stride_q8(&self, distance: f32) -> Option<i64> {
        let [near, far] = self.distance;
        let rate = self.rate * ((far - distance) / (far - near)).clamp(0., 1.);
        (rate > 0.00001).then(|| (256. / rate + 0.5) as i64)
    }
}

#[derive(Debug)]
pub(crate) struct Live {
    owner: [u32; 32],
    seed: u16,
    birth_second: f64,
    last_birth: Option<i64>,
    last_tick: Option<i64>,
    particles: Vec<([u32; 32], u16)>,
}
impl Live {
    pub(crate) fn new(s: &crate::scene::SpawnerRecord, now: f64, seed: u16) -> Self {
        let mut owner = [0; 32];
        owner[..4].copy_from_slice(&s.rotation.map(f32::to_bits));
        owner[4..7].copy_from_slice(&s.position.map(f32::to_bits));
        let scale = s
            .properties
            .iter()
            .find_map(|(id, p)| match p {
                crate::ss::Property::Vec4(v) if *id == super::LOCATOR_SCALE => {
                    Some([v[0], v[1], v[2]])
                }
                _ => None,
            })
            .unwrap_or([1.; 3]);
        owner[8..11].copy_from_slice(&scale.map(f32::to_bits));
        Self {
            owner,
            seed,
            birth_second: now,
            last_birth: None,
            last_tick: None,
            particles: Vec::with_capacity(LIMIT),
        }
    }
    pub(crate) fn count(&self) -> usize {
        self.particles.len()
    }
    pub(crate) fn sample(
        &mut self,
        group: &super::Group,
        eye: glam::Vec3,
        origin: glam::Vec3,
        now: f64,
    ) -> Result<()> {
        let Some(profile) = group.splash.as_ref() else {
            return Ok(());
        };
        let e = group
            .emitters
            .iter()
            .find(|e| e.name == "part-jungle-falls-splash4" && e.variant == 0x200)
            .context("UC1 splash dispatch emitter")?;
        ensure!(
            e.dispatch[0].len() == 22 && e.dispatch[1].len() == 30 && e.pivot_factors == [0.; 3],
            "UC1 stock splash dispatch shape"
        );
        let tick = ((now - self.birth_second).max(0.) * 60.0 * 256. + 0.5) as i64;
        if self.last_tick == Some(tick) {
            return Ok(());
        }
        let owner_position = glam::Vec3::from_array(
            [self.owner[4], self.owner[5], self.owner[6]].map(f32::from_bits),
        ) - origin;
        let stride = profile.stride_q8(eye.distance(owner_position));
        let begin = self
            .last_tick
            .unwrap_or(0)
            .max(tick.saturating_sub(90 * 256));
        let phase_wrap = 209715.1875f32;
        let time = |q8: i64| (q8 as f64 / 256.).rem_euclid(f64::from(phase_wrap)) as f32;
        let clock = time(tick);
        let mut vm = SprayVm {
            particle: [0; 32],
            owner: &self.owner,
            scratch: group.constants.clone(),
            curves: &profile.curves,
            seed: 0,
            clock,
            phase_origin: 0.,
        };
        self.particles.retain_mut(|(p, _)| {
            let age = clock - f32::from_bits(p[24]);
            let age = if age < 0. { age + phase_wrap } else { age };
            age < f32::from_bits(p[25])
        });
        if let Some(stride) = stride {
            let mut next = self
                .last_birth
                .map_or(begin, |last| last + stride)
                .max(begin);
            while (next < tick || self.last_birth.is_none() && next == tick)
                && self.particles.len() < LIMIT
            {
                vm.particle = [0; 32];
                vm.particle[..4].copy_from_slice(&self.owner[..4]);
                vm.particle[8..11].copy_from_slice(&self.owner[8..11]);
                vm.particle[24] = time(next).to_bits();
                // The allocation stream is distinct from each particle's
                // VM stream: 0x10594..0x105e4 hands out the old word and
                // advances it by 7853*seed+13849; the VM uses 25173.
                vm.seed = self.seed;
                self.seed = self.seed.wrapping_mul(7853).wrapping_add(13849);
                vm.scratch.copy_from_slice(&group.constants);
                vm.execute(&e.dispatch[0])?;
                self.particles.push((vm.particle, vm.seed));
                self.last_birth = Some(next);
                next += stride;
            }
        }
        for (p, seed) in &mut self.particles {
            vm.particle = *p;
            vm.seed = *seed;
            vm.scratch.copy_from_slice(&group.constants);
            vm.execute(&e.dispatch[1])?;
            *p = vm.particle;
            *seed = vm.seed;
        }
        self.last_tick = Some(tick);
        Ok(())
    }

    pub(crate) fn draw(
        &self,
        profile: &Profile,
        frame: &Frame<'_>,
        origin: glam::Vec3,
    ) -> Result<Option<crysirror_scene::program::ProgramSpec>> {
        let mut vertex = Vec::with_capacity(4 * (7 + 6 * LIMIT));
        vertex.extend(frame.vp.to_cols_array());
        vertex.extend(frame.sun);
        vertex.extend(frame.bank.light_scale);
        vertex.extend(frame.bank.tint);
        let mut visible = 0;
        for (p, _) in &self.particles {
            let f = |i: usize| f32::from_bits(p[i]);
            let size = glam::Vec3::new(f(8), f(9), f(10));
            let center = glam::Vec3::new(f(4), f(5), f(6)) - origin;
            let Some((matrix, radial)) = stock_rolled_sphere(
                center,
                frame.eye,
                frame.forward,
                frame.up,
                size.x,
                frame.camera.near,
                profile.faces_at,
                f(23),
            ) else {
                continue;
            };
            if !super::stock_sphere_in_planes(
                frame.planes,
                matrix.w_axis.truncate().to_array(),
                0.5 * size.z,
            )
            .unwrap_or(false)
            {
                continue;
            }
            let Some(visibility) = profile
                .visibility
                .from_points(frame.eye.to_array(), center.to_array())
            else {
                continue;
            };
            let Some(color) =
                super::shaft::stock_constant_color([f(12), f(13), f(14), f(15)], visibility)
            else {
                continue;
            };
            if color[3] == 0. {
                continue;
            }
            vertex.extend(matrix.to_cols_array());
            vertex.extend(radial);
            vertex.extend(color);
            visible += 1;
        }
        if visible == 0 {
            return Ok(None);
        }
        vertex.resize(4 * (7 + 6 * LIMIT), 0.);
        Ok(Some(frame.spec(vertex)?))
    }
}

pub(crate) struct Frame<'a> {
    pub(crate) package: &'a str,
    pub(crate) files: &'a [String; 2],
    camera: &'a crysirror_scene::Camera,
    eye: glam::Vec3,
    up: glam::Vec3,
    forward: glam::Vec3,
    vp: glam::Mat4,
    projection: glam::Mat4,
    planes: [[f32; 4]; 5],
    canvas: [u32; 2],
    bank: crate::render_settings::Uc1MistRegisters,
    sun: [f32; 4],
}
impl<'a> Frame<'a> {
    pub(crate) fn new(
        package: &'a str,
        files: &'a [String; 2],
        camera: &'a crysirror_scene::Camera,
        canvas: [u32; 2],
        bank: crate::render_settings::Uc1MistRegisters,
        sun: [f32; 4],
    ) -> Option<Self> {
        use glam::{Mat4, Vec3};
        if canvas.contains(&0) || camera.orthographic.is_some() {
            return None;
        }
        let eye = Vec3::from_array(camera.eye);
        let target = Vec3::from_array(camera.target);
        let forward = (target - eye).try_normalize()?;
        let right = forward.cross(Vec3::from_array(camera.up)).try_normalize()?;
        let up = right.cross(forward);
        let projection = camera.projection(canvas[0] as f32 / canvas[1] as f32);
        let vp = projection * Mat4::look_at_rh(eye, target, up);
        let clip = vp.transpose();
        let planes = [
            clip.w_axis + clip.x_axis,
            clip.w_axis - clip.x_axis,
            clip.w_axis + clip.y_axis,
            clip.w_axis - clip.y_axis,
            clip.z_axis,
        ]
        .map(|v| (v / v.truncate().length()).to_array());
        Some(Self {
            package,
            files,
            camera,
            eye,
            up,
            forward,
            vp,
            projection,
            planes,
            canvas,
            bank,
            sun,
        })
    }
    fn spec(&self, vertex: Vec<f32>) -> Result<crysirror_scene::program::ProgramSpec> {
        use crysirror_scene::program::*;
        let [w, h] = self.canvas.map(|n| n as f32);
        let p = self.projection;
        let constants = [
            [1. / w, 1. / h, -1. / w, -1. / h],
            self.bank.ambient,
            self.bank.fog_range,
            self.bank.fog_color,
            self.bank.fog_density,
            [
                -p.z_axis.z,
                p.w_axis.z,
                p.x_axis.x.recip(),
                p.y_axis.y.recip(),
            ],
            [1., -1., 0., h],
        ];
        ensure!(
            vertex
                .iter()
                .chain(constants.iter().flatten())
                .all(|f| f.is_finite()),
            "UC1 splash finite uniform bank"
        );
        let uniforms = vec![
            UniformData {
                group: 0,
                binding: 0,
                words: vertex.into_iter().map(f32::to_bits).collect(),
            },
            UniformData {
                group: 1,
                binding: 0,
                words: constants.into_iter().flatten().map(f32::to_bits).collect(),
            },
        ];
        let mut textures = Vec::new();
        let mut samplers = Vec::new();
        for (unit, image, scene) in [
            (0, Some(self.files[0].clone()), None),
            (1, Some(self.files[1].clone()), None),
            (11, None, Some(SceneTexture::NativePackedDepth)),
        ] {
            textures.push(TextureData {
                group: 1,
                binding: 1 + 2 * unit,
                image,
                srgb: unit == 1,
                fallback: [0.; 4],
                scene,
                bottom_up: unit < 2,
            });
            let edge = if unit == 11 {
                Address::Clamp
            } else {
                Address::Repeat
            };
            let filter = if unit == 11 {
                Filter::Nearest
            } else {
                Filter::Linear
            };
            samplers.push(SamplerSpec {
                group: 1,
                binding: 2 + 2 * unit,
                mag: filter,
                min: filter,
                mip: filter,
                address: [edge; 3],
                compare: None,
                anisotropy: 1,
            });
        }
        Ok(ProgramSpec {
            package: self.package.into(),
            uniforms,
            textures,
            samplers,
            state: super::mist::fixed_state([
                0x7a800000, 0x02070203, 0, 0x80068006, 0x03020303, 0x00010303,
            ])?,
            queue: 3000,
            shared: Vec::new(), skin: None,
        })
    }
}
