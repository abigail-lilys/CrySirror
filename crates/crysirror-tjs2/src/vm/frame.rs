use std::{collections::BTreeMap, sync::Arc};

use crate::bytecode::{BytecodeFile, CodeObject, Instruction};
use crate::error::{Result, TjsError};
use crate::runtime::{ObjectHandle, Variant};

use super::JumpTable;

pub(super) struct CallFrame {
    pub(super) file_id: usize,
    pub(super) file: Arc<BytecodeFile>,
    pub(super) code_handles: Arc<[ObjectHandle]>,
    pub(super) object_handle: ObjectHandle,
    pub(super) object: Arc<CodeObject>,
    pub(super) instructions: Arc<[Instruction]>,
    pub(super) offset_to_index: Arc<BTreeMap<usize, usize>>,
    pub(super) jump: Arc<JumpTable>,
    pub(super) frame: Frame,
    pub(super) pc: usize,
    pub(super) continuation: Continuation,
}

pub(crate) struct SuspendedCallStack {
    pub(crate) forward_return: bool,
    pub(super) stack: Vec<CallFrame>,
    pub(super) base_depth: usize,
    /// CrySirror addition: the caller register a suspending native call
    /// wrote, so the host can deliver the call's real result on resume
    /// (`Runtime::set_resume_value`).
    pub(super) resume_dest: Option<i16>,
}

impl SuspendedCallStack {
    /// Every value and handle a suspended stack keeps alive (collector roots).
    pub(crate) fn for_each_root(&self, value: &mut dyn FnMut(&Variant), handle: &mut dyn FnMut(ObjectHandle)) {
        fn continuation(c: &Continuation, value: &mut dyn FnMut(&Variant), handle: &mut dyn FnMut(ObjectHandle)) {
            match c {
                Continuation::Root | Continuation::CallerRegister { .. } | Continuation::NativeReals { .. } => {}
                Continuation::ReturnFixed { value: v, target } => {
                    value(v);
                    continuation(target, value, handle);
                }
                Continuation::ClassBody { instance, class_handle, constructor_args, target, .. } => {
                    handle(*instance);
                    handle(*class_handle);
                    constructor_args.iter().for_each(&mut *value);
                    continuation(target, value, handle);
                }
            }
        }
        for frame in &self.stack {
            frame.code_handles.iter().for_each(|h| handle(*h));
            handle(frame.object_handle);
            let f = &frame.frame;
            for pending in &f.invalidations {
                handle(pending.object);
                if let InvalidationPhase::Children(children) = &pending.phase {
                    children.as_slice().iter().copied().for_each(&mut *handle);
                }
            }
            f.regs.iter().chain(&f.negative).chain(&f.caller_args).for_each(&mut *value);
            value(&f.result);
            if let Some(h) = f.this_obj {
                handle(h);
            }
            handle(f.this_proxy);
            continuation(&frame.continuation, value, handle);
        }
    }
    pub(crate) fn resume_file_id(&self) -> Option<usize> {
        self.stack.last().map(|frame| frame.file_id)
    }
}

#[derive(Debug)]
pub(super) enum Continuation {
    Root,
    CallerRegister {
        dest: Option<i16>,
    },
    NativeReals {
        dest: Option<i16>,
        first: usize,
        values: Vec<f64>,
    },
    ReturnFixed {
        value: Variant,
        target: Box<Continuation>,
    },
    ClassBody {
        instance: ObjectHandle,
        class_handle: ObjectHandle,
        class_name: String,
        constructor_args: Vec<Variant>,
        run_constructor: bool,
        target: Box<Continuation>,
    },
}

pub(super) enum InvalidationPhase {
    CallFinalizer,
    TakeRegistered,
    Children(std::vec::IntoIter<ObjectHandle>),
}

pub(super) struct PendingInvalidation {
    pub object: ObjectHandle,
    pub phase: InvalidationPhase,
}

pub(crate) struct Frame {
    pub(super) invalidations: Vec<PendingInvalidation>,
    pub(super) regs: Vec<Variant>,
    pub(super) negative: Vec<Variant>,
    pub(super) caller_args: Vec<Variant>,
    pub(super) result: Variant,
    pub(super) flag: bool,
    pub(super) entries: Vec<ExceptionEntry>,
    pub(super) this_obj: Option<ObjectHandle>,
    pub(super) this_proxy: ObjectHandle,
}

impl Frame {
    pub(super) fn new(
        object: &CodeObject,
        max_register: u32,
        args: Vec<Variant>,
        this_obj: Option<ObjectHandle>,
        this_proxy: ObjectHandle,
    ) -> Self {
        let frame_len = max_register.saturating_add(1) as usize;
        let mut regs = vec![Variant::Void; frame_len];
        regs[0] = Variant::Void;

        let variable_slots =
            (object.max_variable_count + object.variable_reserve_count).saturating_sub(2) as usize;
        let negative_len = variable_slots.max(object.func_decl_arg_count as usize);
        let mut negative = vec![Variant::Void; negative_len.max(1)];
        for (index, slot) in negative
            .iter_mut()
            .enumerate()
            .take(object.func_decl_arg_count as usize)
        {
            *slot = args.get(index).cloned().unwrap_or_default();
        }
        Self {
            invalidations: Vec::new(),
            regs,
            negative,
            caller_args: args,
            result: Variant::Void,
            flag: false,
            entries: Vec::new(),
            this_obj,
            this_proxy,
        }
    }

    pub(crate) fn get(&self, reg: i16) -> Result<Variant> {
        if reg >= 0 {
            return self
                .regs
                .get(reg as usize)
                .cloned()
                .ok_or_else(|| TjsError::runtime(format!("register {reg} does not exist")));
        }
        match reg {
            // `ra[-1].SetObject(objthis, objthis)` (`tjsInterCodeExec.cpp:839`):
            // `this` is the reference's `tTJSVariant(dsp, dsp)`, so a value
            // derived from it (stored into a member or a local, passed on)
            // remembers the object it came from.
            -1 => Ok(self
                .this_obj
                .map(Variant::self_bound)
                .unwrap_or(Variant::Null)),
            -2 => Ok(Variant::Object(self.this_proxy)),
            value => {
                let index = usize::try_from((-3 - value) as i32).expect("nonnegative");
                Ok(self.negative.get(index).cloned().unwrap_or_default())
            }
        }
    }

    pub(crate) fn set(&mut self, reg: i16, value: Variant) -> Result<()> {
        if reg >= 0 {
            let slot = self
                .regs
                .get_mut(reg as usize)
                .ok_or_else(|| TjsError::runtime(format!("register {reg} does not exist")))?;
            *slot = value;
            return Ok(());
        }
        match reg {
            -1 | -2 => Err(TjsError::runtime(format!(
                "writing reserved register {reg} is not supported"
            ))),
            reg_value => {
                let index = usize::try_from((-3 - reg_value) as i32).expect("nonnegative");
                if index >= self.negative.len() {
                    self.negative.resize(index + 1, Variant::Void);
                }
                self.negative[index] = value;
                Ok(())
            }
        }
    }

    /// Enumerates every register for the debugger: `-1` = `this`, `-2` =
    /// this-proxy, `-3..` = locals/args, `0..` = temporaries.
    pub(crate) fn debug_registers(&self) -> Vec<(i16, Variant)> {
        let mut registers = Vec::with_capacity(self.negative.len() + self.regs.len() + 2);
        registers.push((
            -1,
            self.this_obj
                .map(Variant::self_bound)
                .unwrap_or(Variant::Null),
        ));
        registers.push((-2, Variant::Object(self.this_proxy)));
        for (index, value) in self.negative.iter().enumerate() {
            registers.push((-3 - index as i16, value.clone()));
        }
        for (index, value) in self.regs.iter().enumerate() {
            registers.push((index as i16, value.clone()));
        }
        registers
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ExceptionEntry {
    pub(super) catch_pc: usize,
    pub(super) exception_reg: i16,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytecode::{BytecodeContextType, CodeObject};

    #[test]
    fn minus_three_is_first_negative_variable_register() {
        let object = CodeObject {
            parent: None,
            name: 0,
            context_type: BytecodeContextType::TopLevel,
            max_variable_count: 0,
            variable_reserve_count: 0,
            max_frame_count: 0,
            func_decl_arg_count: 0,
            func_decl_unnamed_arg_array_base: 0,
            func_decl_collapse_base: None,
            prop_setter: None,
            prop_getter: None,
            super_class_getter: None,
            source_positions: Vec::new(),
            code_words: Vec::new(),
            data_slots: Vec::new(),
            super_class_getter_pointers: Vec::new(),
            properties: Vec::new(),
        };
        let max_register = object.effective_max_frame_count(&object.decode_instructions().unwrap());
        let mut frame = Frame::new(&object, max_register, Vec::new(), None, ObjectHandle(1));

        assert_eq!(frame.get(-3).expect("default"), Variant::Void);

        frame
            .set(-3, Variant::Integer(7))
            .expect("write first negative variable register");

        assert_eq!(frame.get(-3).expect("overridden"), Variant::Integer(7));
    }

    #[test]
    fn frame_allocates_underdeclared_positive_registers_used_by_krkr2_bytecode() {
        let object = CodeObject {
            parent: None,
            name: 0,
            context_type: BytecodeContextType::TopLevel,
            max_variable_count: 0,
            variable_reserve_count: 2,
            max_frame_count: 1,
            func_decl_arg_count: 0,
            func_decl_unnamed_arg_array_base: 0,
            func_decl_collapse_base: None,
            prop_setter: None,
            prop_getter: None,
            super_class_getter: None,
            source_positions: Vec::new(),
            code_words: vec![124, 1, 103, 2, 1, 0, 118, 2, 119],
            data_slots: Vec::new(),
            super_class_getter_pointers: Vec::new(),
            properties: Vec::new(),
        };
        let max_register = object.effective_max_frame_count(&object.decode_instructions().unwrap());
        let mut frame = Frame::new(&object, max_register, Vec::new(), None, ObjectHandle(1));

        frame
            .set(2, Variant::Integer(9))
            .expect("write scanned positive register");

        assert_eq!(frame.get(2).expect("read"), Variant::Integer(9));
    }
}
