// SPDX-License-Identifier: MPL-2.0
//! SM5 control flow, work-group storage and barriers. Synchronizing
//! invocations resume only after every lane reaches the same sync_t.
use super::*;

#[derive(Default)]
pub(super) struct Plan {
    jumps: Vec<usize>,
    cases: BTreeMap<(usize, u32), usize>,
    barriers: bool,
    slots: BTreeMap<u32, (u32, usize)>,
    words: usize,
}

enum Scope {
    If(usize, bool),
    Loop(usize, Vec<usize>),
    Switch(usize, Vec<usize>, Option<usize>),
}

impl Plan {
    pub(super) fn stride(&self, slot: u32) -> Result<u32> {
        Ok(self.slots.get(&slot).context("undeclared shared memory")?.0)
    }
    pub(super) fn decode(program: &Program) -> Result<Self> {
        let mut plan = Self {
            jumps: vec![0; program.instructions.len()],
            ..Default::default()
        };
        let mut stack = Vec::new();

        for (pc, ins) in program.instructions.iter().enumerate() {
            ensure!(stack.len() <= 64, "compute block nesting");
            match ins.opcode {
                76 => stack.push(Scope::Switch(pc, Vec::new(), None)),
                6 | 10 => {
                    let Some(Scope::Switch(start, _, fallback)) = stack.last_mut() else {
                        bail!("case or default outside switch")
                    };
                    if ins.opcode == 10 {
                        ensure!(fallback.replace(pc + 1).is_none(), "duplicate default");
                    } else {
                        let label = ins.operands.first().context("missing case label")?;
                        ensure!(
                            label.ty == Reg::Immediate32
                                && label.imm.len() == 1
                                && !label.neg
                                && !label.abs,
                            "invalid case label"
                        );
                        ensure!(
                            plan.cases.insert((*start, label.imm[0]), pc + 1).is_none(),
                            "duplicate case"
                        );
                    }
                }
                23 => {
                    let Some(Scope::Switch(start, exits, fallback)) = stack.pop() else {
                        bail!("unmatched endswitch")
                    };
                    plan.jumps[start] = fallback.unwrap_or(pc + 1);
                    for exit in exits {
                        plan.jumps[exit] = pc + 1;
                    }
                }
                31 => stack.push(Scope::If(pc, false)),
                18 => {
                    let Some(Scope::If(start, false)) = stack.pop() else {
                        bail!("unexpected else")
                    };
                    plan.jumps[start] = pc + 1;
                    stack.push(Scope::If(pc, true));
                }
                21 => {
                    let Some(Scope::If(start, _)) = stack.pop() else {
                        bail!("unmatched endif")
                    };
                    plan.jumps[start] = pc + 1;
                }
                48 => {
                    stack.push(Scope::Loop(pc, Vec::new()));
                }
                22 => {
                    let Some(Scope::Loop(start, exits)) = stack.pop() else {
                        bail!("unmatched endloop")
                    };
                    for exit in exits {
                        plan.jumps[exit] = pc + 1;
                    }
                    plan.jumps[pc] = start + 1;
                }
                2 | 3 | 7 | 8 => {
                    // break exits the innermost loop or switch. continue
                    // always targets a loop, even from within a case.
                    if ins.opcode <= 3 {
                        let exits = stack
                            .iter_mut()
                            .rev()
                            .find_map(|s| match s {
                                Scope::Loop(_, exits) | Scope::Switch(_, exits, _) => Some(exits),
                                _ => None,
                            })
                            .context("break outside loop or switch")?;
                        exits.push(pc);
                    } else {
                        plan.jumps[pc] = stack
                            .iter()
                            .rev()
                            .find_map(|s| match s {
                                Scope::Loop(start, _) => Some(*start + 1),
                                _ => None,
                            })
                            .context("continue outside loop")?;
                    }
                }
                159 | 160 => {
                    let op = ins.operands.first().context("missing shared register")?;
                    ensure!(
                        op.ty == Reg::ThreadGroupSharedMemory && op.reg() < 8192,
                        "invalid shared register"
                    );
                    let (stride, bytes) = match (ins.opcode, ins.extra.as_slice()) {
                        (159, &[size]) => (0, size),
                        (160, &[s, n]) if s > 0 && s <= 2048 && s % 4 == 0 => {
                            (s, s.checked_mul(n).context("shared allocation overflow")?)
                        }
                        _ => bail!("invalid shared declaration"),
                    };
                    ensure!(
                        bytes > 0 && bytes % 4 == 0 && bytes <= 32768,
                        "invalid shared allocation"
                    );
                    let words = bytes as usize / 4;
                    plan.words += words;
                    ensure!(plan.words <= 8192, "shared storage exceeds 32 KiB");
                    ensure!(
                        plan.slots.insert(op.reg(), (stride, words)).is_none(),
                        "duplicate shared declaration"
                    );
                }
                190 => {
                    // Controls are the token's bits 11..23. Bit 0 is the
                    // execution barrier and bits 1..3 are memory scopes.
                    let c = ins.controls;
                    ensure!(
                        c & !15 == 0 && c & 14 != 0 && c & 12 != 12,
                        "invalid synchronization scope"
                    );
                    plan.barriers |= c & 1 != 0;
                }
                _ => {}
            }
        }
        ensure!(stack.is_empty(), "unclosed compute block");
        Ok(plan)
    }
}

pub(super) fn execute(
    p: &Program,
    groups: [u32; 3],
    l: &Layout,
    b: &mut Bindings,
    images: &mut Images,
) -> Result<()> {
    let plan = &l.plan;
    let mut shared: BTreeMap<u32, Buffer> = plan
        .slots
        .iter()
        .map(|(&slot, &(stride, words))| {
            (
                slot,
                Buffer {
                    stride: stride as usize,
                    data: vec![0; words],
                },
            )
        })
        .collect();
    let [gx, gy, gz] = l.group;
    let lanes = (gx * gy * gz) as usize;
    let copies = if plan.barriers { lanes } else { 1 };
    let stride = l.temps + l.indexed;
    let mut scratch = vec![[0; 4]; copies * stride];
    let mut fuel = 128u64 * 1024 * 1024;
    for z in 0..groups[2] {
        for y in 0..groups[1] {
            for x in 0..groups[0] {
                // Charge clear work too. A one-thread group with a large
                // allocation must not make the dispatch bound ineffective.
                fuel = fuel
                    .checked_sub((plan.words + copies * stride) as u64)
                    .context("software dispatch work limit")?;
                for buf in shared.values_mut() {
                    buf.data.fill(0);
                }
                if plan.barriers {
                    scratch.fill([0; 4]);
                }
                let mut start = 0;
                loop {
                    let mut stop = None;
                    for flat in 0..lanes {
                        let temp = if plan.barriers { flat * stride } else { 0 };
                        let temps = &mut scratch[temp..temp + stride];
                        if !plan.barriers {
                            temps.fill([0; 4]);
                        }
                        let flat = flat as u32;
                        let local = [flat % gx, (flat / gx) % gy, flat / (gx * gy), 0];
                        let (temps, indexed) = temps.split_at_mut(l.temps);
                        let mut t = Thread {
                            indexed,
                            arrays: &l.arrays,
                            id: [x * gx + local[0], y * gy + local[1], z * gz + local[2], 0],
                            local,
                            group: [x, y, z, 0],
                            flat,
                            temps,
                            immediate: &l.immediate,
                            cb: &b.constants,
                        };
                        let mut pc = start;
                        let end = loop {
                            let i = p
                                .instructions
                                .get(pc)
                                .context("compute lane did not return")?;
                            fuel = fuel
                                .checked_sub(1)
                                .context("software dispatch work limit")?;
                            let index = pc;
                            pc += 1;
                            let o = &i.operands;
                            match i.opcode {
                                76 => {
                                    let key = t.read(&o[0])?[0];
                                    pc = plan
                                        .cases
                                        .get(&(index, key))
                                        .copied()
                                        .unwrap_or(plan.jumps[index]);
                                }
                                2 | 7 | 18 | 22 => pc = plan.jumps[index],
                                3 | 8 | 31 | 63 => {
                                    let test = (t.read(&o[0])?[0] != 0) == i.test_nonzero;
                                    if i.opcode == 63 {
                                        if test {
                                            break None;
                                        }
                                    } else if test != (i.opcode == 31) {
                                        pc = plan.jumps[index];
                                    }
                                }
                                62 => break None,
                                190 => {
                                    // Loads and stores run serially against shared
                                    // dispatch scratch, so a fence without _t
                                    // already observes all earlier writes.
                                    if i.controls & 1 != 0 {
                                        break Some(pc);
                                    }
                                }
                                6
                                | 10
                                | 21
                                | 23
                                | 48
                                | 53
                                | 88
                                | 89
                                | 90
                                | 95
                                | 104..=106
                                | 155..=162 => {}
                                72 | 109 => l.images.sample(&mut t, i, images)?,
                                45 | 163 | 164 => l.images.access(&mut t, i, images)?,
                                169..=189 => atomic::execute(
                                    &mut t,
                                    i.opcode,
                                    o,
                                    l,
                                    &mut b.outputs,
                                    &mut b.counters,
                                    &mut shared,
                                    images,
                                )?,
                                165..=168 => access(
                                    &mut t,
                                    i.opcode,
                                    o,
                                    l,
                                    &b.inputs,
                                    &mut b.outputs,
                                    &mut shared,
                                )?,
                                op if float_op(op) => floating(&mut t, i)?,
                                _ => alu(&mut t, i, o)?,
                            }
                        };
                        if let Some(prev) = stop {
                            ensure!(prev == end, "divergent compute barrier");
                        }
                        stop = Some(end);
                    }
                    match stop.flatten() {
                        Some(next) => start = next,
                        None => break,
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::decode;
    fn program(body: &[&[u32]]) -> Program {
        let mut code = vec![
            0x50050u32,
            0,
            4 << 24 | 155,
            2,
            1,
            1,
            2 << 24 | 104,
            3,
            4 << 24 | 158,
            0x11e002,
            0,
            4,
        ];
        for i in body {
            if i[0] & 0x7ff == 53 {
                code.push(i[0]);
                code.push(i.len() as u32 + 1);
            } else {
                code.push(((i.len() as u32) << 24) | i[0]);
            }
            code.extend_from_slice(&i[1..]);
        }
        code.push(1 << 24 | 62);
        code[1] = code.len() as u32;
        decode(
            &code
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>(),
        )
        .unwrap()
    }
    fn run(body: &[&[u32]]) -> Result<Vec<u32>> {
        let mut b = Bindings::default();
        b.outputs.insert(
            0,
            Buffer {
                stride: 4,
                data: vec![777; 4],
            },
        );
        Ok(dispatch(&program(body), [2, 1, 1], b)?
            .remove(&0)
            .unwrap()
            .data)
    }
    // r0.x, r0.x as a source, vThreadID.x, vThreadIDInGroup.x
    const DST: u32 = 0x100012;
    const R: u32 = 0x10000a;
    const ID: u32 = 0x2000a;
    const LOCAL: u32 = 0x2200a;
    const IMM: u32 = 0x4001;
    const SYNC: u32 = 190 | (3 << 11);
    const SAVE: &[u32] = &[168, 0x11e012, 0, ID, IMM, 0, R, 0];
    #[test]
    fn switch_labels_and_relative_immediate_rows() {
        let table = &[53 | (3 << 11), 10, 0, 0, 0, 20, 0, 0, 0];
        let read = &[54, DST, 0, 0x10900a | (2 << 22), R, 1];
        let cases: &[&[u32]] = &[
            table,
            &[54, DST, 1, LOCAL],
            &[76, ID],
            &[6, IMM, 1],
            &[6, IMM, 2],
            read,
            &[2],
            &[10],
            &[76, ID],
            &[6, IMM, 0],
            &[54, DST, 0, IMM, 8],
            &[2],
            &[10],
            &[54, DST, 0, IMM, 9],
            &[2],
            &[23],
            &[2],
            &[23],
            SAVE,
        ];
        assert_eq!(run(cases).unwrap(), [8, 20, 10, 9]);
        assert!(run(&[&[76, ID], &[10], &[10], &[23]]).is_err());
        assert!(run(&[&[76, ID], &[6, IMM, 0], &[6, IMM, 0], &[23]]).is_err());
        assert!(run(&[&[6, IMM, 0]]).is_err());
        assert!(run(&[table, table]).is_err());
        assert!(run(&[read]).is_err());
    }
    #[test]
    fn indexed_temporaries_are_private_across_barriers() {
        const XD: u32 = 0x203012;
        const XR: u32 = 0x20300a;
        const REL: u32 = 3 << 25;
        let decl = &[105, 0, 3, 1];
        let base = &[54, DST, 1, LOCAL];
        let store = &[54, XD | REL, 0, 1, R, 1, ID];
        let load = &[54, DST, 0, XR | REL, 0, 1, R, 1];
        assert_eq!(
            run(&[decl, base, store, &[SYNC], load, SAVE]).unwrap(),
            [0, 1, 2, 3]
        );
        assert!(run(&[decl, decl]).is_err());
        assert!(run(&[decl, &[54, XD, 0, 3, ID]]).is_err());
        assert!(run(&[decl, &[54, XD | 32, 0, 1, ID]]).is_err());
        assert!(run(&[decl, &[54, DST, 1, ID], load]).is_err());
        assert!(run(&[&[105, 0, 4094, 4]]).is_err());
    }
    #[test]
    fn shared_exchange_and_register_lifetime() {
        for raw in [false, true] {
            let decl: &[u32] = if raw {
                &[159, 0x11f000, 0, 8]
            } else {
                &[160, 0x11f000, 0, 4, 2]
            };
            let scale = if raw { 4 } else { 1 };
            let store: &[u32] = if raw {
                &[166, 0x11f012, 0, R, 1, ID]
            } else {
                &[168, 0x11f012, 0, R, 1, IMM, 0, ID]
            };
            let read: &[u32] = if raw {
                &[165, DST, 0, R, 2, 0x11f00a, 0]
            } else {
                &[167, DST, 0, R, 2, IMM, 0, 0x11f00a, 0]
            };
            assert_eq!(
                run(&[
                    decl,
                    &[35, DST, 1, LOCAL, IMM, scale, IMM, 0],
                    &[87, DST, 2, R, 1, IMM, scale],
                    store,
                    &[SYNC],
                    read,
                    &[SYNC],
                    SAVE
                ])
                .unwrap(),
                [1, 0, 3, 2]
            );
        }
    }
    #[test]
    fn scope_and_barrier_errors_are_not_skipped() {
        assert!(run(&[&[159, 0x11f000, 0, 32768], &[160, 0x11f000, 1, 4, 1]]).is_err());
        assert!(run(&[&[160, 0x11f000, 0, 4, u32::MAX]]).is_err());
        assert!(run(&[&[159, 0x11f000, 0, 8], &[159, 0x11f000, 0, 8]]).is_err());
        assert!(run(&[&[190]]).is_err());
        assert!(
            run(&[&[31 | (1 << 18), LOCAL], &[SYNC], &[21]])
                .unwrap_err()
                .to_string()
                .contains("divergent")
        );
        assert!(run(&[&[63 | (1 << 18), LOCAL], &[SYNC]]).is_err());
        assert!(run(&[&[3, LOCAL]]).is_err());
        assert!(run(&[&[48], &[31, LOCAL], &[22], &[21]]).is_err());
    }
    #[test]
    fn loop_iteration_continues_at_same_barrier() {
        let output = run(&[
            &[54, DST, 0, IMM, 0],
            &[48],
            &[30, DST, 0, R, 0, IMM, 1],
            &[SYNC],
            &[79, DST, 1, R, 0, IMM, 3],
            &[8 | (1 << 18), R, 1],
            &[2],
            &[22],
            SAVE,
        ])
        .unwrap();
        assert_eq!(output, [3; 4]);
    }
    #[test]
    fn shared_atomic_exchange_and_signed_extrema() {
        // Both lanes add one, then the whole group observes the reduced
        // count. The read/modify/write returns distinct old values.
        let g = 0x11f012;
        let body: &[&[u32]] = &[
            &[159, 0x11f000, 0, 4],
            &[31, LOCAL],
            &[166, g, 0, IMM, 0, IMM, 0],
            &[21],
            &[SYNC],
            &[180, DST, 0, g, 0, IMM, 0, IMM, 1],
            &[SYNC],
            &[165, DST, 1, IMM, 0, 0x11f00a, 0],
            &[30, DST, 0, R, 0, R, 1],
            SAVE,
        ];
        for pair in run(body).unwrap().chunks_exact_mut(2) {
            pair.sort_unstable();
            assert_eq!(pair, [2, 3]);
        }
        let word = |op, initial, x| {
            let raw = &[166, g, 0, IMM, 0, IMM, initial];
            let atom = &[op, g, 0, IMM, 0, IMM, x];
            run(&[
                &[159, 0x11f000, 0, 4],
                raw,
                atom,
                &[165, DST, 0, IMM, 0, 0x11f00a, 0],
                SAVE,
            ])
            .unwrap()
        };
        assert_eq!(word(174, u32::MAX, 1), [1; 4]);
        assert_eq!(word(176, u32::MAX, 1), [u32::MAX; 4]);
        assert_eq!(word(170, 2, 1), [3; 4]);
        assert!(run(&[&[159, 0x11f000, 0, 4], &[173, g, 0, IMM, 4, IMM, 1]]).is_err());
    }

    #[test]
    fn structured_compare_and_counter_are_independent() {
        let u = 0x11e012;
        let mut b = Bindings::default();
        b.outputs.insert(
            0,
            Buffer {
                stride: 4,
                data: vec![7; 4],
            },
        );
        b.counters.insert(0, 3);
        let p = program(&[
            &[178, DST, 0, u, 0],
            &[185, DST, 1, u, 0, IMM, 0, IMM, 7, IMM, 12],
            &[30, DST, 0, R, 0, R, 1],
            &[168, u, 0, ID, IMM, 0, R, 0],
        ]);
        let result = dispatch_resources(&p, [2, 1, 1], b, Images::default()).unwrap();
        assert_eq!(result.counters[&0], 7);
        assert_eq!(result.buffers[&0].data, [10, 14, 15, 16]);
        assert!(run(&[&[179, DST, 0, u, 0]]).is_err());
    }

    #[test]
    fn atomic_texture_returns_prior_value_across_groups() {
        let p = program(&[
            &[156 | (3 << 11), 0x11e000, 1, 0x4444],
            &[180, DST, 0, 0x11e012, 1, IMM, 0, IMM, 1],
            SAVE,
        ]);
        let invoke = |encoding| {
            let mut b = Bindings::default();
            b.outputs.insert(
                0,
                Buffer {
                    stride: 4,
                    data: vec![777; 4],
                },
            );
            let mut images = Images::default();
            images.outputs.insert(
                1,
                Image {
                    width: 1,
                    height: 1,
                    layers: None,
                    channels: 1,
                    encoding,
                    levels: vec![vec![[0; 4]]],
                },
            );
            dispatch_resources(&p, [2, 1, 1], b, images)
        };
        let mut result = invoke(Encoding::Uint).unwrap();
        let mut prior = result.buffers.remove(&0).unwrap().data;
        prior.sort_unstable();
        assert_eq!(prior, [0, 1, 2, 3]);
        assert_eq!(result.images[&1].levels[0][0][0], 4);
        assert!(invoke(Encoding::Float).is_err());
    }
    #[test]
    fn paired_destinations_use_inputs_before_writeback() {
        // r0 aliases the input. The cosine still reads the original angle.
        let out = run(&[
            &[54, DST, 0, IMM, 1.0_f32.to_bits()],
            &[77, DST, 0, DST, 1, R, 0],
            &[0, DST, 0, R, 0, R, 1],
            SAVE,
        ])
        .unwrap();
        assert!(
            out.iter()
                .all(|&v| (f32::from_bits(v) - 1.3817732).abs() < 1e-6)
        );
        let null = 0xd000;
        assert_eq!(
            run(&[&[77, DST, 0, null, IMM, 0x80000001], SAVE]).unwrap(),
            [0x80000000; 4]
        );
        assert_eq!(
            run(&[&[77, null, DST, 0, IMM, 0], SAVE]).unwrap(),
            [1.0_f32.to_bits(); 4]
        );
        assert_eq!(
            run(&[
                &[77 | (1 << 13), DST, 0, null, IMM, (-1.0_f32).to_bits()],
                SAVE
            ])
            .unwrap(),
            [0; 4]
        );
        let out = run(&[
            &[54, DST, 0, IMM, 3],
            &[54, DST, 1, IMM, 7],
            &[142, DST, 0, DST, 1, ID, R, 0, R, 1],
            &[35, DST, 0, R, 0, IMM, 10, R, 1],
            SAVE,
        ])
        .unwrap();
        assert_eq!(out, [37, 73, 73, 73]);
    }

    #[test]
    fn log_preserves_negative_input_domain_and_flushes_subnormals() {
        let log = |x| f32::from_bits(run(&[&[47, DST, 0, IMM, x], SAVE]).unwrap()[0]);
        assert!(log((-2.0_f32).to_bits()).is_nan());
        for bits in [0, 0x80000000, 1, 0x80000001] {
            assert_eq!(log(bits), f32::NEG_INFINITY);
        }
        assert_eq!(log(8.0f32.to_bits()), 3.);
    }
    #[test]
    fn bit_fields_float_roundtrip_and_dot() {
        assert_eq!(
            run(&[&[138, DST, 0, IMM, 7, IMM, 30, IMM, 0xc0000000], SAVE]).unwrap(),
            [3; 4]
        );
        assert_eq!(
            run(&[&[139, DST, 0, IMM, 7, IMM, 30, IMM, 0xc0000000], SAVE]).unwrap(),
            [u32::MAX; 4]
        );
        assert_eq!(
            run(&[&[140, DST, 0, IMM, 3, IMM, 5, IMM, 0, IMM, 255], SAVE]).unwrap(),
            [31; 4]
        );
        assert_eq!(
            run(&[
                &[43, DST, 0, ID],
                &[130, DST, 0, R, 0],
                &[131, DST, 0, R, 0],
                &[16, DST, 0, R, 0, R, 0],
                &[28, DST, 0, R, 0],
                SAVE
            ])
            .unwrap(),
            [0, 3, 12, 27]
        );
    }
}
