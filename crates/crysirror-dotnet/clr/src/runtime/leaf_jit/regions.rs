// SPDX-License-Identifier: MPL-2.0
//! Compile side-effect-free expressions inside ordinary managed methods.
//! The CLR retains all branch targets, handlers, field accesses and calls.
//! Region inputs are checked at execution, including in generic methods.
use super::*;
use interpreter::fast::FastOp;

#[derive(Clone, Copy, Debug)]
enum Input {
    Argument(u16),
    Local(u16),
    Literal(i32),
    Stack(u8),
}

#[derive(Debug)]
struct Region {
    start: u32,
    end: u32,
    last: u32,
    steps: u8,
    peak: u8,
    consumed: u8,
    inputs: [Input; 4],
    arity: u8,
    leaf: Arc<llvm::Leaf>,
}

#[derive(Debug)]
pub(in crate::runtime) struct Regions {
    mask: u64,
    sites: Vec<Region>,
}

impl Regions {
    #[inline(always)]
    pub(super) fn may_start(&self, pc: usize) -> bool {
        self.mask & (1u64 << (pc & 63)) != 0
    }
    pub(super) fn len(&self) -> usize {
        self.sites.len()
    }
    pub(super) fn installed(&self) -> usize {
        self.sites
            .iter()
            .filter(|r| r.leaf.ready_steps().is_some())
            .count()
    }

    #[inline]
    pub(in crate::runtime) fn execute(frame: &mut Frame, remaining: u64) -> Option<u64> {
        let regions = frame.regions.as_deref()?;
        if regions.mask & (1u64 << (frame.pc & 63)) == 0 {
            return None;
        }
        let i = regions
            .sites
            .binary_search_by_key(&frame.pc, |r| r.start as usize)
            .ok()?;
        let r = &regions.sites[i];
        let steps = u64::from(r.steps);
        if steps > remaining || frame.stack.len() + r.peak as usize > frame.body.max_stack as usize
        {
            return None;
        }
        let mut args = [0; 4];
        for (slot, src) in args.iter_mut().zip(&r.inputs[..r.arity as usize]) {
            let value = match *src {
                Input::Argument(n) => frame.args.get(n as usize)?,
                Input::Local(n) => frame.locals.get(n as usize)?,
                Input::Stack(n) => frame
                    .stack
                    .get(frame.stack.len().checked_sub(1 + n as usize)?)?,
                Input::Literal(i) => {
                    *slot = i;
                    continue;
                }
            };
            let Value::I32(x) = value else {
                return None;
            };
            *slot = *x;
        }
        let (result, _) = r.leaf.run_words(args)?;
        let (consumed, last, end) = (r.consumed as usize, r.last as usize, r.end as usize);
        // No mutation until the whole region can commit. A branch into
        // the middle still enters at the original IL instruction.
        frame.stack.truncate(frame.stack.len() - consumed);
        frame.stack.push(Value::I32(result));
        frame.last_pc = last;
        frame.pc = end;
        Some(steps)
    }
}

#[derive(Clone, Copy)]
struct Expression {
    code: [u8; 32],
    len: usize,
    end: u32,
    last: u32,
    peak: u8,
    consumed: u8,
    inputs: [Input; 4],
    arity: u8,
    steps: u8,
}

impl Expression {
    fn push(&mut self, input: Input) -> Option<()> {
        *self.inputs.get_mut(self.arity as usize)? = input;
        self.code[self.len] = 2 + self.arity;
        self.arity += 1;
        self.len += 1;
        Some(())
    }
}

fn expression(ops: &[FastOp], start: usize, consumed: u8) -> Option<Expression> {
    let mut e = Expression {
        code: [0; 32],
        len: 0,
        end: start as u32,
        last: 0,
        peak: 0,
        consumed,
        inputs: [Input::Literal(0); 4],
        arity: 0,
        steps: 0,
    };
    // Capture earlier call results from bottom to top, without moving
    // any value until all inputs and the scheduler quantum are checked.
    for offset in (0..consumed).rev() {
        e.push(Input::Stack(offset))?;
    }
    let mut depth = consumed;
    let mut arithmetic = 0;
    let mut best = None;
    while e.len < 30 {
        let Some(&op) = ops.get(e.end as usize) else {
            break;
        };
        let (input, next) = match op {
            FastOp::LdArg { index, next } => (Some(Input::Argument(index)), next),
            FastOp::LdLoc { index, next } => (Some(Input::Local(index)), next),
            FastOp::LdI4 { value, next } => (Some(Input::Literal(value)), next),
            FastOp::Binary {
                op: op @ (0x58..=0x5a | 0x5f..=0x64),
                next,
            } if depth >= 2 => {
                depth -= 1;
                arithmetic += 1;
                e.code[e.len] = op as u8;
                e.len += 1;
                (None, next)
            }
            FastOp::Unary {
                op: op @ (0x65 | 0x66),
                next,
            } if depth >= 1 => {
                arithmetic += 1;
                e.code[e.len] = op as u8;
                e.len += 1;
                (None, next)
            }
            _ => break,
        };
        if let Some(input) = input {
            if e.push(input).is_none() {
                break;
            }
            depth += 1;
            e.peak = e.peak.max(depth.saturating_sub(consumed));
        }
        e.last = e.end;
        e.end = next;
        e.steps += 1;
        if depth == 1 && arithmetic >= 2 && e.steps >= 3 {
            best = Some(e);
        }
    }
    best
}

pub(super) fn compile(
    body: &MethodBody,
    budget: usize,
    mut kernel: impl FnMut(&[u8], usize) -> Option<Arc<llvm::Leaf>>,
) -> Option<Regions> {
    // Avoid allocating tables for accessors and code without expressions.
    // Count bytes only as a negative filter. Only validated instructions
    // below can become native code.
    if budget == 0
        || body.code.len() > 16384
        || body
            .code
            .iter()
            .filter(|&&b| matches!(b,0x58..=0x5a | 0x5f..=0x66))
            .take(2)
            .count()
            < 2
    {
        return None;
    }
    let starts = interpreter::validate_code(body).ok()?;
    let (ops, _) = interpreter::fast::decode(&body.code, &starts);
    let mut mask = 0;
    let mut sites = Vec::new();
    let mut pc = 0;
    while pc < ops.len() && sites.len() < budget {
        if !matches!(
            ops[pc],
            FastOp::LdArg { .. }
                | FastOp::LdLoc { .. }
                | FastOp::LdI4 { .. }
                | FastOp::Binary { op: 0x58..=0x5a | 0x5f..=0x64, .. }
                | FastOp::Unary { .. }
        ) {
            pc += 1;
            continue;
        }
        let Some(mut e) = (0..=3)
            .filter_map(|n| expression(&ops, pc, n))
            .max_by_key(|e| e.steps)
        else {
            pc += 1;
            continue;
        };
        e.code[e.len] = 0x2a;
        if let Some(leaf) = kernel(&e.code[..=e.len], e.arity as usize) {
            mask |= 1u64 << (pc & 63);
            sites.push(Region {
                start: pc as u32,
                end: e.end,
                last: e.last,
                steps: e.steps,
                peak: e.peak,
                consumed: e.consumed,
                inputs: e.inputs,
                arity: e.arity,
                leaf,
            });
        }
        pc = e.end as usize;
    }
    (!sites.is_empty()).then_some(Regions { mask, sites })
}
