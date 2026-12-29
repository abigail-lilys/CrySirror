// SPDX-License-Identifier: MPL-2.0
//! Stable CPU-helper ABI. No Rust enum layout or padding may enter generated
//! code. Keep the operator table exhaustive and bump the pack namespace when
//! the wire representation changes.
use pcode::{BranchHint, Inputs, Instruction, Op, Value, VarNode};

macro_rules! opcodes {
    ($($tag:literal => $op:ident), + ; $($id:literal => $arg:ident), + $(, )?) => {
        fn encode(op: Op) -> (u8, u16) {
            match op {
                $(Op::$op => ($tag, 0), )+
                $(Op::$arg(value) => ($id, value as u16), )+
                Op::Branch(hint) => (255, match hint {
                    BranchHint::Jump => 0, BranchHint::Call => 1, BranchHint::Return => 2,
                }),
            }
        }

        fn decode(tag:u8, value:u16) -> Op {
            match tag {
                $($tag => Op::$op, )+
                $($id => Op::$arg(value as _), )+
                255 => Op::Branch(match value {
                    0 => BranchHint::Jump, 1 => BranchHint::Call, 2 => BranchHint::Return,
                    _ => unreachable!("invalid branch hint"),
                }),
                _ => unreachable!("invalid JIT op"),
            }
        }

        #[cfg(test)]
        #[test]
        fn roundtrip_all_helper_formats() {
            let var = VarNode { id: -317, offset: 17, size: 16 };
            let values = [Value::Var(var), Value::Const(u64::MAX, 8), Value::Const(0, 1), Value::invalid()];
            for op in [$(Op::$op, )+ $(Op::$arg(!0), )+ Op::Branch(BranchHint::Jump), Op::Branch(BranchHint::Call), Op::Branch(BranchHint::Return)] {
                for a in values {
                    for b in values {
                        let i = Instruction { op, inputs: Inputs::new(a, b), output: var };
                        let packed = pack_instruction(i);
                        assert_eq!(unpack_instruction(packed), i);
                        assert_eq!(pack_instruction(unpack_instruction(packed)), packed);
                    }
                }
            }
        }
    }
}

opcodes! {
    0 => Copy, 1 => ZeroExtend, 2 => SignExtend, 3 => IntToFloat, 4 => UintToFloat, 5 => FloatToFloat,
    6 => FloatToInt, 7 => IntAdd, 8 => IntSub, 9 => IntXor, 10 => IntOr, 11 => IntAnd, 12 => IntMul, 13 => IntDiv,
    14 => IntSignedDiv, 15 => IntRem, 16 => IntSignedRem, 17 => IntLeft, 18 => IntRotateLeft, 19 => IntRight,
    20 => IntSignedRight, 21 => IntRotateRight, 22 => IntEqual, 23 => IntNotEqual, 24 => IntLess,
    25 => IntSignedLess, 26 => IntLessEqual, 27 => IntSignedLessEqual, 28 => IntCarry, 29 => IntSignedCarry,
    30 => IntSignedBorrow, 31 => IntNot, 32 => IntNegate, 33 => IntCountOnes, 34 => IntCountLeadingZeroes,
    35 => BoolAnd, 36 => BoolOr, 37 => BoolXor, 38 => BoolNot, 39 => FloatAdd, 40 => FloatSub, 41 => FloatMul,
    42 => FloatDiv, 43 => FloatNegate, 44 => FloatAbs, 45 => FloatSqrt, 46 => FloatCeil, 47 => FloatFloor,
    48 => FloatRound, 49 => FloatIsNan, 50 => FloatEqual, 51 => FloatNotEqual, 52 => FloatLess, 53 => FloatLessEqual,
    54 => MultiEqual, 55 => Indirect, 56 => Exception, 57 => InstructionMarker, 58 => Invalid;
    64 => Select, 65 => Subpiece, 66 => Load, 67 => Store, 68 => PcodeBranch, 69 => PcodeLabel, 70 => Arg,
    71 => PcodeOp, 72 => Hook, 73 => HookIf, 74 => TracerLoad, 75 => TracerStore,
}

fn var(v: VarNode) -> u64 {
    u64::from(v.id as u16) | (u64::from(v.offset) << 16) | (u64::from(v.size) << 24)
}

fn node(x: u64) -> VarNode {
    VarNode {
        id: x as i16,
        offset: (x >> 16) as u8,
        size: (x >> 24) as u8,
    }
}

fn operand(v: Value) -> (u64, u64) {
    match v {
        Value::Var(v) => (var(v), 0),
        Value::Const(x, n) => (x, 256 | u64::from(n)),
    }
}

fn value(bits: u64, kind: u64) -> Value {
    if kind & 256 == 0 {
        Value::Var(node(bits))
    } else {
        Value::Const(bits, kind as u8)
    }
}

pub fn pack_instruction(i: Instruction) -> [u64; 4] {
    let (tag, imm) = encode(i.op);
    let [a, b] = i.inputs.get();
    let (x, s) = operand(a);
    let (y, t) = operand(b);
    [
        x,
        y,
        var(i.output) | (u64::from(tag) << 32) | (u64::from(imm) << 40),
        s | (t << 9),
    ]
}

pub fn unpack_instruction([x, y, out, kind]: [u64; 4]) -> Instruction {
    Instruction {
        op: decode((out >> 32) as u8, (out >> 40) as u16),
        output: node(out),
        inputs: Inputs::new(value(x, kind), value(y, kind >> 9)),
    }
}
