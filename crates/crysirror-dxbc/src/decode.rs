// SPDX-License-Identifier: MPL-2.0
//! SM4/SM5 token stream decoding (D3D10/11 shader bytecode tokens).
use anyhow::{Context, Result, bail, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Pixel,
    Vertex,
    Geometry,
    Hull,
    Domain,
    Compute,
}

/// Operand register file (D3D10_SB_OPERAND_TYPE).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegType {
    Temp,
    Input,
    Output,
    IndexableTemp,
    Immediate32,
    Immediate64,
    Sampler,
    Resource,
    ConstantBuffer,
    ImmediateConstantBuffer,
    Label,
    InputPrimitiveId,
    OutputDepth,
    Null,
    Rasterizer,
    OutputCoverageMask,
    Stream,
    FunctionBody,
    FunctionTable,
    Interface,
    FunctionInput,
    FunctionOutput,
    OutputControlPointId,
    InputForkInstanceId,
    InputJoinInstanceId,
    InputControlPoint,
    OutputControlPoint,
    InputPatchConstant,
    InputDomainPoint,
    ThisPointer,
    Uav,
    ThreadGroupSharedMemory,
    InputThreadId,
    InputThreadGroupId,
    InputThreadIdInGroup,
    InputCoverageMask,
    InputThreadIdInGroupFlattened,
    InputGsInstanceId,
    OutputDepthGreaterEqual,
    OutputDepthLessEqual,
    CycleCounter,
    OutputStencilRef,
    InnerCoverage,
}

impl RegType {
    fn from_code(code: u32) -> Result<Self> {
        use RegType::*;
        Ok(match code {
            0 => Temp,
            1 => Input,
            2 => Output,
            3 => IndexableTemp,
            4 => Immediate32,
            5 => Immediate64,
            6 => Sampler,
            7 => Resource,
            8 => ConstantBuffer,
            9 => ImmediateConstantBuffer,
            10 => Label,
            11 => InputPrimitiveId,
            12 => OutputDepth,
            13 => Null,
            14 => Rasterizer,
            15 => OutputCoverageMask,
            16 => Stream,
            17 => FunctionBody,
            18 => FunctionTable,
            19 => Interface,
            20 => FunctionInput,
            21 => FunctionOutput,
            22 => OutputControlPointId,
            23 => InputForkInstanceId,
            24 => InputJoinInstanceId,
            25 => InputControlPoint,
            26 => OutputControlPoint,
            27 => InputPatchConstant,
            28 => InputDomainPoint,
            29 => ThisPointer,
            30 => Uav,
            31 => ThreadGroupSharedMemory,
            32 => InputThreadId,
            33 => InputThreadGroupId,
            34 => InputThreadIdInGroup,
            35 => InputCoverageMask,
            36 => InputThreadIdInGroupFlattened,
            37 => InputGsInstanceId,
            38 => OutputDepthGreaterEqual,
            39 => OutputDepthLessEqual,
            40 => CycleCounter,
            41 => OutputStencilRef,
            42 => InnerCoverage,
            other => bail!("DXBC operand type {other}"),
        })
    }
}

/// One register index: immediate, relative (`r0.x + 3`) or both.
#[derive(Clone, Debug, PartialEq)]
pub struct Index {
    pub imm: u32,
    pub rel: Option<Box<Operand>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Components {
    /// Destination write mask (bit per component).
    Mask(u8),
    /// Source swizzle (component per lane).
    Swizzle([u8; 4]),
    /// Single selected component.
    Select(u8),
    Zero,
    One,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Operand {
    pub ty: RegType,
    pub components: Components,
    pub indices: Vec<Index>,
    /// Immediate values (1 or 4 dwords).
    pub imm: Vec<u32>,
    pub neg: bool,
    pub abs: bool,
}

impl Operand {
    pub fn reg(&self) -> u32 {
        self.indices.first().map_or(0, |i| i.imm)
    }
    /// The swizzle lanes a source reads.
    pub fn swizzle(&self) -> [u8; 4] {
        match self.components {
            Components::Swizzle(s) => s,
            Components::Select(c) => [c; 4],
            Components::Mask(m) => {
                // A masked source (declarations) reads its own lanes.
                let mut s = [0, 1, 2, 3];
                if m != 0 {
                    for (i, lane) in s.iter_mut().enumerate() {
                        if m & (1 << i) == 0 {
                            *lane = i as u8;
                        }
                    }
                }
                s
            }
            Components::Zero | Components::One => [0; 4],
        }
    }
    pub fn mask(&self) -> u8 {
        match self.components {
            Components::Mask(m) => m,
            Components::Select(c) => 1 << c,
            Components::Swizzle(_) => 0xf,
            Components::Zero => 0,
            Components::One => 1,
        }
    }
}

/// Sampling controls of an extended opcode (texel offsets).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SampleOffsets(pub [i8; 3]);

#[derive(Clone, Debug, PartialEq)]
pub struct Instruction {
    pub opcode: u32,
    /// Opcode-specific control bits (11..23).
    pub controls: u32,
    pub saturate: bool,
    /// Conditional instructions test for nonzero (true) or zero.
    pub test_nonzero: bool,
    pub offsets: SampleOffsets,
    pub operands: Vec<Operand>,
    /// Raw extra tokens of declarations (sizes, names, return types).
    pub extra: Vec<u32>,
}

pub struct Program {
    pub stage: Stage,
    pub major: u32,
    pub minor: u32,
    pub instructions: Vec<Instruction>,
}

struct Reader<'a> {
    tokens: &'a [u32],
    at: usize,
    end: usize,
}

impl Reader<'_> {
    fn next(&mut self) -> Result<u32> {
        ensure!(self.at < self.end, "DXBC instruction runs past its length");
        let t = self.tokens[self.at];
        self.at += 1;
        Ok(t)
    }
}

fn operand(r: &mut Reader<'_>) -> Result<Operand> {
    let t = r.next()?;
    let num = t & 3;
    let mode = (t >> 2) & 3;
    let components = match num {
        0 => Components::Zero,
        1 => Components::One,
        2 => match mode {
            0 => Components::Mask(((t >> 4) & 0xf) as u8),
            1 => Components::Swizzle(std::array::from_fn(|i| ((t >> (4 + 2 * i)) & 3) as u8)),
            2 => Components::Select(((t >> 4) & 3) as u8),
            _ => bail!("DXBC component selection mode 3"),
        },
        _ => bail!("DXBC N-component operand"),
    };
    let ty = RegType::from_code((t >> 12) & 0xff)?;
    let dims = (t >> 20) & 3;
    let reps = [(t >> 22) & 7, (t >> 25) & 7, (t >> 28) & 7];
    let (mut neg, mut abs) = (false, false);
    if t & 0x8000_0000 != 0 {
        let mut ext = r.next()?;
        loop {
            if ext & 0x3f == 1 {
                match (ext >> 6) & 0xff {
                    1 => neg = true,
                    2 => abs = true,
                    3 => {
                        neg = true;
                        abs = true;
                    }
                    _ => {}
                }
            }
            if ext & 0x8000_0000 == 0 {
                break;
            }
            ext = r.next()?;
        }
    }
    let mut imm = Vec::new();
    match ty {
        RegType::Immediate32 => {
            let n = if num == 1 { 1 } else { 4 };
            for _ in 0..n {
                imm.push(r.next()?);
            }
        }
        RegType::Immediate64 => {
            let n = if num == 1 { 2 } else { 8 };
            for _ in 0..n {
                imm.push(r.next()?);
            }
        }
        _ => {}
    }
    let mut indices = Vec::new();
    for &rep in reps.iter().take(dims as usize) {
        let index = match rep {
            0 => Index { imm: r.next()?, rel: None },
            1 => {
                let hi = r.next()?;
                let lo = r.next()?;
                ensure!(hi == 0, "64-bit DXBC register index");
                Index { imm: lo, rel: None }
            }
            2 => Index { imm: 0, rel: Some(Box::new(operand(r)?)) },
            3 => {
                let imm = r.next()?;
                Index { imm, rel: Some(Box::new(operand(r)?)) }
            }
            other => bail!("DXBC index representation {other}"),
        };
        indices.push(index);
    }
    Ok(Operand { ty, components, indices, imm, neg, abs })
}

/// Opcodes whose payload is not a list of operands.
const DCL_TEMPS: u32 = 104;
const DCL_INDEXABLE_TEMP: u32 = 105;
const DCL_GLOBAL_FLAGS: u32 = 106;
const CUSTOMDATA: u32 = 53;

pub fn decode(code: &[u8]) -> Result<Program> {
    ensure!(code.len() % 4 == 0 && code.len() >= 8, "DXBC bytecode length");
    let tokens: Vec<u32> = code.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
    let version = tokens[0];
    let stage = match (version >> 16) & 0xffff {
        0 => Stage::Pixel,
        1 => Stage::Vertex,
        2 => Stage::Geometry,
        3 => Stage::Hull,
        4 => Stage::Domain,
        5 => Stage::Compute,
        other => bail!("DXBC program type {other}"),
    };
    let length = (tokens[1] as usize).min(tokens.len());
    let mut at = 2;
    let mut instructions = Vec::new();
    while at < length {
        let t = tokens[at];
        let opcode = t & 0x7ff;
        if opcode == CUSTOMDATA {
            let len = *tokens.get(at + 1).context("DXBC customdata length")? as usize;
            ensure!(len >= 2 && at + len <= length, "DXBC customdata extent");
            instructions.push(Instruction {
                opcode,
                controls: t >> 11,
                saturate: false,
                test_nonzero: false,
                offsets: SampleOffsets::default(),
                operands: Vec::new(),
                extra: tokens[at + 2..at + len].to_vec(),
            });
            at += len;
            continue;
        }
        let len = ((t >> 24) & 0x7f) as usize;
        ensure!(len > 0 && at + len <= length, "DXBC instruction length");
        let mut r = Reader { tokens: &tokens, at: at + 1, end: at + len };
        let mut offsets = SampleOffsets::default();
        if t & 0x8000_0000 != 0 {
            loop {
                let ext = r.next()?;
                if ext & 0x3f == 1 {
                    let signed = |v: u32| (((v & 0xf) as i8) << 4) >> 4;
                    offsets = SampleOffsets([signed(ext >> 9), signed(ext >> 13), signed(ext >> 17)]);
                }
                if ext & 0x8000_0000 == 0 {
                    break;
                }
            }
        }
        let mut operands = Vec::new();
        let mut extra = Vec::new();
        let read = (|| -> Result<()> {
        match opcode {
            DCL_TEMPS | DCL_GLOBAL_FLAGS | 147..=155 | 92..=94 | 143 | 206 => {
                while r.at < r.end {
                    extra.push(r.next()?);
                }
            }
            DCL_INDEXABLE_TEMP => {
                for _ in 0..3 {
                    extra.push(r.next()?);
                }
            }
            // dcl_input_sgv/siv, dcl_input_ps_sgv/siv, dcl_output_sgv/siv:
            // operand then system-value name.
            96 | 97 | 99 | 100 | 102 | 103 => {
                operands.push(operand(&mut r)?);
                extra.push(r.next()?);
            }
            // dcl_resource, dcl_uav_typed: operand then return-type token;
            // SM5.1 adds space.
            88 | 156 => {
                operands.push(operand(&mut r)?);
                while r.at < r.end {
                    extra.push(r.next()?);
                }
            }
            // dcl_resource_structured / dcl_uav_structured: operand, stride.
            162 | 158 | 159 | 160 => {
                operands.push(operand(&mut r)?);
                while r.at < r.end {
                    extra.push(r.next()?);
                }
            }
            _ => {
                while r.at < r.end {
                    operands.push(operand(&mut r)?);
                }
            }
        }
        Ok(())
        })();
        read.with_context(|| format!("opcode {opcode} tokens {:x?}", &tokens[at..at + len]))?;
        instructions.push(Instruction {
            opcode,
            controls: (t >> 11) & 0x1fff,
            saturate: t & (1 << 13) != 0,
            test_nonzero: t & (1 << 18) != 0,
            offsets,
            operands,
            extra,
        });
        at += len;
    }
    Ok(Program { stage, major: (version >> 4) & 0xf, minor: version & 0xf, instructions })
}
