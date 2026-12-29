// SPDX-License-Identifier: MPL-2.0
//! The processor specification the emulator decodes instructions with.
use crate::machine::{Res, Stop};
use icicle_vm::{Vm, cpu::Config};

const FILES: &[(&str, &str)] = &[
    ("adx.sinc", include_str!("../spec/languages/adx.sinc")),
    ("avx.sinc", include_str!("../spec/languages/avx.sinc")),
    ("avx2.sinc", include_str!("../spec/languages/avx2.sinc")),
    (
        "avx2_manual.sinc",
        include_str!("../spec/languages/avx2_manual.sinc"),
    ),
    (
        "avx_manual.sinc",
        include_str!("../spec/languages/avx_manual.sinc"),
    ),
    ("bmi1.sinc", include_str!("../spec/languages/bmi1.sinc")),
    ("bmi2.sinc", include_str!("../spec/languages/bmi2.sinc")),
    ("cet.sinc", include_str!("../spec/languages/cet.sinc")),
    ("clwb.sinc", include_str!("../spec/languages/clwb.sinc")),
    ("fma.sinc", include_str!("../spec/languages/fma.sinc")),
    ("ia.sinc", include_str!("../spec/languages/ia.sinc")),
    (
        "lockable.sinc",
        include_str!("../spec/languages/lockable.sinc"),
    ),
    ("lzcnt.sinc", include_str!("../spec/languages/lzcnt.sinc")),
    ("macros.sinc", include_str!("../spec/languages/macros.sinc")),
    ("mpx.sinc", include_str!("../spec/languages/mpx.sinc")),
    (
        "pclmulqdq.sinc",
        include_str!("../spec/languages/pclmulqdq.sinc"),
    ),
    ("rdrand.sinc", include_str!("../spec/languages/rdrand.sinc")),
    ("sgx.sinc", include_str!("../spec/languages/sgx.sinc")),
    ("sha.sinc", include_str!("../spec/languages/sha.sinc")),
    ("smx.sinc", include_str!("../spec/languages/smx.sinc")),
    (
        "x86-64-gcc.cspec",
        include_str!("../spec/languages/x86-64-gcc.cspec"),
    ),
    (
        "x86-64-win.cspec",
        include_str!("../spec/languages/x86-64-win.cspec"),
    ),
    (
        "x86-64.pspec",
        include_str!("../spec/languages/x86-64.pspec"),
    ),
    (
        "x86-64.slaspec",
        include_str!("../spec/languages/x86-64.slaspec"),
    ),
    ("x86.ldefs", include_str!("../spec/languages/x86.ldefs")),
    ("x86.slaspec", include_str!("../spec/languages/x86.slaspec")),
];

/// The specification compiler only reads files, so it gets a private copy.
pub fn build(config: &Config) -> Res<Vm> {
    let io = |e: std::io::Error| Stop::Error(format!("processor specification: {e}"));
    let root = tempfile::tempdir().map_err(io)?;
    let dir = root.path().join("x86/data/languages");
    std::fs::create_dir_all(&dir).map_err(io)?;
    for (name, text) in FILES {
        std::fs::write(dir.join(name), text).map_err(io)?;
    }
    let mut vm =
        icicle_vm::build_with_path(config, root.path()).map_err(|e| Stop::Error(e.to_string()))?;
    for (op, helper) in [
        (
            "rcpps",
            packed_reciprocal as fn(&mut icicle_vm::cpu::Cpu, pcode::VarNode, [pcode::Value; 2]),
        ),
        ("rcpss", scalar_reciprocal),
        ("sqrtpd", square_roots::<8, false>),
        ("sqrtps", square_roots::<4, false>),
        ("rsqrtps", square_roots::<4, true>),
        ("rsqrtss", scalar_inverse_root),
        ("divps", packed_division::<4>),
        ("divpd", packed_division::<8>),
        ("movmskps", packed_signs),
        ("minps", packed_extremum::<false>),
        ("maxps", packed_extremum::<true>),
    ] {
        let id = vm
            .cpu
            .arch
            .sleigh
            .get_userop(op)
            .ok_or_else(|| Stop::Error(format!("missing x86 operation {op}")))?;
        vm.cpu.set_helper(id, helper);
    }
    Ok(vm)
}

// The estimate instruction ignores MXCSR rounding, treats denormal inputs
// as signed zero, and flushes tiny results. Use a full-precision reciprocal
// within the permitted error instead of matching one processor's table.
fn reciprocal(bits: u32) -> u32 {
    let input = f32::from_bits(bits);
    if input.is_nan() {
        return bits | 0x00400000;
    }
    if input.is_subnormal() {
        return f32::INFINITY.copysign(input).to_bits();
    }
    let value = input.recip();
    if value.is_subnormal() {
        return bits & 0x80000000;
    }
    value.to_bits()
}
fn packed_reciprocal(cpu: &mut icicle_vm::cpu::Cpu, dst: pcode::VarNode, args: [pcode::Value; 2]) {
    use icicle_vm::cpu::ValueSource;
    let src = cpu.read::<u128>(args[1]);
    let mut out = 0u128;
    for shift in [0, 32, 64, 96] {
        out |= u128::from(reciprocal((src >> shift) as u32)) << shift;
    }
    cpu.write_var(dst, out);
}
fn scalar_reciprocal(cpu: &mut icicle_vm::cpu::Cpu, dst: pcode::VarNode, args: [pcode::Value; 2]) {
    use icicle_vm::cpu::ValueSource;
    let old = cpu.read::<u128>(args[0]);
    let src: u32 = cpu.read_dynamic(args[1]).zxt();
    cpu.write_var(dst, (old & !0xffffffffu128) | u128::from(reciprocal(src)));
}

// Use default masked SSE exceptions. Explicit NaN encodings avoid depending
// on the host FP unit's choice of sign, quiet bit, or payload. RSQRT treats
// subnormals as signed zero and may return a full-precision estimate.
fn root32(bits: u32, inverse: bool) -> u32 {
    let x = f32::from_bits(bits);
    if x.is_nan() {
        return bits | 0x0040_0000;
    }
    if inverse && (x == 0.0 || x.is_subnormal()) {
        return f32::INFINITY.copysign(x).to_bits();
    }
    if x < 0.0 {
        return 0xffc0_0000;
    }
    if inverse {
        x.sqrt().recip().to_bits()
    } else {
        x.sqrt().to_bits()
    }
}

fn square_roots<const WIDTH: usize, const INVERSE: bool>(
    cpu: &mut icicle_vm::cpu::Cpu,
    dst: pcode::VarNode,
    args: [pcode::Value; 2],
) {
    use icicle_vm::cpu::ValueSource;
    let src = cpu.read::<u128>(args[1]);
    let mut out = 0u128;
    for shift in (0..128).step_by(8 * WIDTH) {
        let lane = if WIDTH == 4 {
            u128::from(root32((src >> shift) as u32, INVERSE))
        } else {
            let bits = (src >> shift) as u64;
            let x = f64::from_bits(bits);
            let result = if x.is_nan() {
                bits | 0x0008_0000_0000_0000
            } else if x < 0.0 {
                0xfff8_0000_0000_0000
            } else {
                x.sqrt().to_bits()
            };
            u128::from(result)
        };
        out |= lane << shift;
    }
    cpu.write_var(dst, out);
}

fn scalar_inverse_root(
    cpu: &mut icicle_vm::cpu::Cpu,
    dst: pcode::VarNode,
    args: [pcode::Value; 2],
) {
    use icicle_vm::cpu::ValueSource;
    let old = cpu.read::<u128>(args[0]);
    let src: u32 = cpu.read_dynamic(args[1]).zxt();
    cpu.write_var(
        dst,
        (old & !0xffff_ffffu128) | u128::from(root32(src, true)),
    );
}

fn packed_division<const WIDTH: usize>(
    cpu: &mut icicle_vm::cpu::Cpu,
    dst: pcode::VarNode,
    args: [pcode::Value; 2],
) {
    use icicle_vm::cpu::ValueSource;
    let [a, b] = args.map(|arg| cpu.read::<u128>(arg));
    let mut out = 0u128;
    for shift in (0..128).step_by(8 * WIDTH) {
        let lane = if WIDTH == 4 {
            let lhs = f32::from_bits((a >> shift) as u32);
            let rhs = f32::from_bits((b >> shift) as u32);
            u128::from((lhs / rhs).to_bits())
        } else {
            let lhs = f64::from_bits((a >> shift) as u64);
            let rhs = f64::from_bits((b >> shift) as u64);
            u128::from((lhs / rhs).to_bits())
        };
        out |= lane << shift;
    }
    cpu.write_var(dst, out);
}

fn packed_signs(cpu: &mut icicle_vm::cpu::Cpu, dst: pcode::VarNode, args: [pcode::Value; 2]) {
    use icicle_vm::cpu::ValueSource;
    let src = cpu.read::<u128>(args[1]);
    let mut mask = 0u32;
    for lane in 0..4 {
        mask |= (((src >> (31 + 32 * lane)) & 1) as u32) << lane;
    }
    cpu.write_var(dst, mask);
}

fn packed_extremum<const MAX: bool>(
    cpu: &mut icicle_vm::cpu::Cpu,
    dst: pcode::VarNode,
    args: [pcode::Value; 2],
) {
    use icicle_vm::cpu::ValueSource;
    let [a, b] = args.map(|v| cpu.read::<u128>(v));
    let mut result = 0u128;
    for shift in [0, 32, 64, 96] {
        let x = f32::from_bits((a >> shift) as u32);
        let y = f32::from_bits((b >> shift) as u32);
        // SSE selects the second operand on ties and unordered comparisons,
        // including signed zeros and NaNs with payloads.
        let left = if MAX { x > y } else { x < y };
        let bits = if left { a } else { b };
        result |= u128::from((bits >> shift) as u32) << shift;
    }
    cpu.write_var(dst, result);
}
