// SPDX-License-Identifier: MPL-2.0
//! Translate vector operands to checked CLR heap callbacks. Reference handles
//! remain distinct from integers even when the Windows ABI uses the same GPR.
use super::{
    Decoder, Emitter, Expression,
    class_access::{FieldOwner, Pointer, ReferenceValue},
};
use crate::{clr::MethodHandle, managed_objects::VectorOp};
use anyhow::{Context, Result, ensure};

impl Emitter<'_> {
    fn stack_value(&mut self, v: Expression) {
        self.body.depth = self.body.depth.max(v.depth + 2);
        self.body.code.extend(v.il);
    }
    pub(super) fn spill_scalar(&mut self) -> Result<u8> {
        let id = self.body.locals;
        self.body.locals = id.checked_add(1).context("vector local budget exhausted")?;
        self.body.code.extend([0x13, id]);
        Ok(id)
    }
    pub(super) fn reference_value(&mut self, v: ReferenceValue) {
        match v {
            ReferenceValue::Local(l) => self.body.code.extend([0x11, l]),
            ReferenceValue::Null => self.body.code.push(0x16),
        }
    }
    pub(super) fn vector_call_frame(&mut self, d: &mut Decoder<'_>) -> Result<()> {
        ensure!(
            d.stack_bytes % 16 == 8 && d.stack_bytes - d.saved.last().map_or(0, |s| s.0) >= 32,
            "invalid vector call frame"
        );
        for r in crate::class_init::VOLATILE {
            d.pointers[r] = None;
            d.regs[r] = None;
            d.low[r] = None;
        }
        d.clobber_outgoing(0);
        d.rip_argument = None;
        d.barrier_store = None;
        Ok(())
    }
    pub(super) fn linq_call(&mut self, d: &mut Decoder<'_>, target: u64) -> Result<bool> {
        for register in [8, 2] {
            let Some(Pointer::MethodInfo(slot)) = d.pointers[register] else {
                continue;
            };
            let Some((op, element)) = self.resolver.linq_method(target, slot)? else {
                continue;
            };
            let method = self.resolver.vector_method(element, op)?;
            match (op, register) {
                (VectorOp::Concat, 8) => {
                    let first = d.pointers[1]
                        .and_then(Pointer::reference)
                        .context("untyped first LINQ source")?;
                    let second = d.pointers[2]
                        .and_then(Pointer::reference)
                        .context("untyped second LINQ source")?;
                    self.reference_value(first);
                    self.reference_value(second);
                    self.body.depth = self.body.depth.max(2);
                    self.emit_method(&method);
                    self.vector_call_frame(d)?;
                    d.tag_pointer(
                        0,
                        Pointer::Concat {
                            first,
                            second,
                            element,
                        },
                    )?;
                }
                (VectorOp::MaterializeConcat, 2) => {
                    let Some(Pointer::Concat {
                        first,
                        second,
                        element: source_element,
                    }) = d.pointers[1]
                    else {
                        anyhow::bail!("unsupported LINQ ToArray source enumerator")
                    };
                    ensure!(source_element == element, "LINQ sequence type mismatch");
                    self.reference_value(first);
                    self.reference_value(second);
                    self.body.depth = self.body.depth.max(2);
                    self.vector_call(d, &method, element)?;
                }
                _ => anyhow::bail!("invalid generic LINQ call ABI"),
            }
            return Ok(true);
        }
        Ok(false)
    }
    pub(super) fn vector_call(
        &mut self,
        d: &mut Decoder<'_>,
        method: &MethodHandle,
        element: u32,
    ) -> Result<()> {
        self.emit_method(method);
        let local = self.spill_scalar()?;
        self.vector_call_frame(d)?;
        self.body.depth = self.body.depth.max(1);
        d.tag_pointer(0, Pointer::Vector { local, element })
    }
    // AMD64 cmp r32,[vector+18h] (or its inverse). Read the managed
    // array length once, leaving both registers intact for either path.
    pub(super) fn compare_vector_length(&mut self, d: &mut Decoder<'_>) -> Result<bool> {
        let bytes = &d.input[d.pc..];
        let rex = bytes.first().copied().filter(|n| (0x40..=0x47).contains(n));
        let prefix = usize::from(rex.is_some());
        let [op @ (0x39 | 0x3b), mode, 0x18, ..] = bytes[prefix..] else {
            return Ok(false);
        };
        if mode >> 6 != 1 || mode & 7 == 4 {
            return Ok(false);
        }
        let rex = rex.unwrap_or(0);
        let base = usize::from(mode & 7) + usize::from(rex & 1) * 8;
        let Some(Pointer::Vector { local, element }) = d.pointers[base] else {
            return Ok(false);
        };
        let reg = usize::from((mode >> 3) & 7) + usize::from(rex & 4) * 2;
        let index = d.read(reg)?;
        let length = self.resolver.vector_method(element, VectorOp::Length)?;
        self.body.depth = self.body.depth.max(2).max(index.depth + u16::from(op == 0x39));
        if op == 0x3b {
            self.body.code.extend_from_slice(&index.il);
        }
        self.body.code.extend([0x11, local]);
        self.emit_method(&length);
        if op == 0x39 {
            self.body.code.extend(index.il);
        }
        d.pc += prefix + 3;
        Ok(true)
    }

    pub(super) fn vector_access(&mut self, d: &mut Decoder<'_>) -> Result<bool> {
        let start = d.pc;
        let b = &d.input[start..];
        // Generated covariant store: optional null receiver check, skip IsInst
        // on a null value, unsigned bounds check, write, GC card marking.
        if b.starts_with(&[0x48, 0x85]) && b.len() >= 18 {
            let null_guard = b[3..5] == [0x0f, 0x84];
            let value_at = if null_guard { 9 } else { 0 };
            if b.get(value_at..value_at + 2) == Some(&[0x48, 0x85])
                && b.get(value_at + 3) == Some(&0x74)
                && b.get(value_at + 5..value_at + 7) == Some(&[0x48, 0x8b])
            {
                let array = usize::from(b[value_at + 7] & 7);
                let value = usize::from(b[value_at + 2] & 7);
                if let Some(Pointer::Vector { local, element }) = d.pointers[array] {
                    let v = d.pointers[value]
                        .and_then(Pointer::reference)
                        .context("untyped array store value")?;
                    let seq = self.resolver.vector_store(
                        self.rva + start as u32,
                        b,
                        array,
                        value,
                        null_guard,
                    )?;
                    let m = self.resolver.vector_method(element, VectorOp::Store)?;
                    self.body.code.extend([0x11, local]);
                    self.stack_value(Expression::constant(seq.index as i32));
                    self.reference_value(v);
                    self.body.depth = self.body.depth.max(3);
                    self.emit_method(&m);
                    self.vector_call_frame(d)?;
                    d.pc += seq.consumed;
                    return Ok(true);
                }
            }
        }

        let Some(&rex) = b.first() else {
            return Ok(false);
        };
        let p = usize::from((0x40..=0x4f).contains(&rex));
        let rex = if p == 1 { rex } else { 0 };
        let Some(&op) = b.get(p) else {
            return Ok(false);
        };
        if !matches!(op, 0x8b | 0x89 | 0x8d) {
            return Ok(false);
        }
        let Some(&modrm) = b.get(p + 1) else {
            return Ok(false);
        };
        if modrm >> 6 == 3 || (modrm >> 6 == 0 && modrm & 7 == 5) {
            return Ok(false);
        }
        let reg = usize::from(modrm >> 3 & 7) + usize::from((rex & 4) << 1);
        let mut pos = p + 2;
        let (base, idx) = if modrm & 7 == 4 {
            let sib = *b.get(pos).context("truncated vector SIB")?;
            pos += 1;
            let base = usize::from(sib & 7) + usize::from((rex & 1) << 3);
            if !matches!(
                d.pointers[base],
                Some(
                    Pointer::Vector { .. }
                        | Pointer::FieldAddress(super::class_access::Address {
                            owner: FieldOwner::Vector(_),
                            ..
                        })
                )
            ) {
                return Ok(false);
            }
            ensure!(modrm >> 6 != 0 || sib & 7 != 5, "absolute array addressing");
            let idx = usize::from(sib >> 3 & 7) + usize::from((rex & 2) << 2);
            if idx == 4 {
                (base, None)
            } else {
                ensure!(sib >> 6 == 3, "unsupported array index scale");
                (base, Some(idx))
            }
        } else {
            (usize::from(modrm & 7) + usize::from((rex & 1) << 3), None)
        };
        let Some(ptr) = d.pointers[base] else {
            return Ok(false);
        };
        let element = match ptr {
            Pointer::Vector { element, .. } => element,
            Pointer::FieldAddress(a) => match a.owner {
                FieldOwner::Vector(element) => element,
                _ => return Ok(false),
            },
            _ => return Ok(false),
        };
        let offset = match modrm >> 6 {
            0 => 0,
            1 => {
                pos += 1;
                i32::from(*b.get(pos - 1).context("truncated vector offset")? as i8)
            }
            _ => {
                pos += 4;
                i32::from_le_bytes(
                    b.get(pos - 4..pos)
                        .context("truncated vector offset")?
                        .try_into()?,
                )
            }
        };
        let mut address = ptr
            .address(offset.try_into().context("negative array offset")?)
            .context("missing vector address")?;
        let receiver = address.receiver.context("vector receiver")?;
        if op == 0x8b && address.offset == 0x18 && idx.is_none() && address.index.is_none() {
            let m = self.resolver.vector_method(element, VectorOp::Length)?;
            self.body.code.extend([0x11, receiver]);
            self.emit_method(&m);
            let local = self.spill_scalar()?;
            d.write(
                reg,
                Expression {
                    il: vec![0x11, local],
                    depth: 1,
                },
            )?;
            self.body.depth = self.body.depth.max(1);
            d.pc += pos;
            return Ok(true);
        }
        ensure!(
            address.offset >= 32 && address.offset % 8 == 0 && rex & 8 != 0,
            "unsupported SZ array access at {:#x}",
            address.offset
        );
        if let Some(i) = idx {
            ensure!(address.index.is_none(), "compound array index");
            self.stack_value(d.read(i)?);
            address.index = Some(self.spill_scalar()?);
        }
        if op == 0x8d {
            d.tag_pointer(reg, Pointer::FieldAddress(address))?;
            d.pc += pos;
            return Ok(true);
        }
        let write = op == 0x89;
        let m = self.resolver.vector_method(
            element,
            if write {
                VectorOp::Store
            } else {
                VectorOp::Load
            },
        )?;
        self.body.code.extend([0x11, receiver]);
        let fixed = ((address.offset - 32) / 8) as i32;
        if let Some(local) = address.index {
            ensure!(fixed == 0, "unsupported shifted indexed vector access");
            self.body.code.extend([0x11, local]);
        } else {
            self.stack_value(Expression::constant(fixed));
        }
        if write {
            let value = d.pointers[reg]
                .and_then(Pointer::reference)
                .context("untyped vector store")?;
            self.reference_value(value);
            self.emit_method(&m);
            d.barrier_store = Some((address, value));
        } else {
            self.emit_method(&m);
            let local = self.spill_scalar()?;
            let result = match self.resolver.vector_element_type(element)? {
                crate::UsageIdentity::Class { type_def } => Pointer::Object {
                    local,
                    owner: Some(type_def),
                },
                crate::UsageIdentity::VectorClass { element } => Pointer::Vector { local, element },
                _ => Pointer::Object { local, owner: None },
            };
            d.tag_pointer(reg, result)?;
        }
        self.body.depth = self.body.depth.max(3);
        d.pc += pos;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{lift_typed, Architecture, CallTarget, InstanceArgument, Primitive, Resolver, StaticSignature};
    use super::*;
    use crate::clr::Value;
    use std::sync::Arc;

    #[test]
    fn comparison_reads_only_a_registered_length_and_preserves_operand_order() -> Result<()> {
        struct Length(MethodHandle);
        impl Resolver for Length {
            fn call(&mut self, _: u64, _: Option<u64>) -> Result<CallTarget> {
                anyhow::bail!("unexpected direct call")
            }
            fn vector_method(&mut self, element: u32, op: VectorOp) -> Result<MethodHandle> {
                ensure!(element == 123 && matches!(op, VectorOp::Length), "unexpected array method");
                Ok(self.0.clone())
            }
        }
        let mut vm = super::super::ImageRuntime::new(Default::default());
        let length = vm.shared_runtime().lock()?.define_scalar_callback(1, true, Arc::new(|_, args| {
            assert_eq!(args, &[Value::I32(42)]);
            Ok(Some(Value::I32(3)))
        }))?;
        let mut resolver = Length(length);
        let sig = StaticSignature { parameters: vec![Primitive::I32; 2], result: Primitive::I32 };
        let tags = [InstanceArgument::Scalar, InstanceArgument::Vector(123)];
        for (op, condition, expected) in [(0x3b, 0x7d, [0, 0, 1, 1]), (0x3b, 0x73, [1, 0, 1, 1]), (0x39, 0x7d, [1, 1, 1, 0])] {
            // cmp ecx,[rdx+18h] or inverse, then jge / jae.
            let mut code = [op, 0x4a, 0x18, condition, 6, 0xb8,0,0,0,0,0xc3,0xb8,1,0,0,0,0xc3];
            let body = lift_typed(Architecture::Amd64, &code, 0, 0, &sig, &mut resolver, &tags, None)?;
            let method = vm.install(&sig, body, |_,_| anyhow::bail!("unexpected image access"))?;
            for (i, value) in [-1,2,3,4].into_iter().zip(expected) {
                assert_eq!(vm.invoke(method.clone(), &[Value::I32(i),Value::I32(42)])?,Some(Value::I32(value)));
            }
            assert!(lift_typed(Architecture::Amd64,&code,0,0,&sig,&mut resolver,&[],None).is_err());
            code[2] = 0x10;
            assert!(lift_typed(Architecture::Amd64,&code,0,0,&sig,&mut resolver,&tags,None).is_err());
        }
        Ok(())
    }
}
