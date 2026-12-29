use crate::native_vm::runtime::wait::{CounterOwner, VmWait};
use anyhow::Result;

use crate::native_vm::runtime::{CommandContext, Value, globals::Counter};

fn ensure_len(v: &mut Vec<Counter>, idx: usize) {
    if v.len() <= idx {
        v.resize(idx + 1, Counter::default());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CounterListOp {
    GetSize,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CounterOp {
    Set,
    Get,
    Reset,
    Start,
    StartReal,
    StartFrame,
    StartFrameReal,
    StartFrameLoop,
    StartFrameLoopReal,
    Stop,
    Resume,
    Wait,
    WaitKey,
    CheckValue,
    CheckActive,
    Unknown,
}

fn resolve_counter_list_op(op: i32) -> CounterListOp {
    if op == crate::native_vm::runtime::constants::COUNTERLIST_GET_SIZE {
        CounterListOp::GetSize
    } else {
        CounterListOp::Unknown
    }
}

fn resolve_counter_op(op: i32) -> CounterOp {
    match op {
        crate::native_vm::runtime::constants::COUNTER_SET => CounterOp::Set,
        crate::native_vm::runtime::constants::COUNTER_GET => CounterOp::Get,
        crate::native_vm::runtime::constants::COUNTER_RESET => CounterOp::Reset,
        crate::native_vm::runtime::constants::COUNTER_START => CounterOp::Start,
        crate::native_vm::runtime::constants::COUNTER_START_REAL => CounterOp::StartReal,
        crate::native_vm::runtime::constants::COUNTER_START_FRAME => CounterOp::StartFrame,
        crate::native_vm::runtime::constants::COUNTER_START_FRAME_REAL => CounterOp::StartFrameReal,
        crate::native_vm::runtime::constants::COUNTER_START_FRAME_LOOP => CounterOp::StartFrameLoop,
        crate::native_vm::runtime::constants::COUNTER_START_FRAME_LOOP_REAL => CounterOp::StartFrameLoopReal,
        crate::native_vm::runtime::constants::COUNTER_STOP => CounterOp::Stop,
        crate::native_vm::runtime::constants::COUNTER_RESUME => CounterOp::Resume,
        crate::native_vm::runtime::constants::COUNTER_WAIT => CounterOp::Wait,
        crate::native_vm::runtime::constants::COUNTER_WAIT_KEY => CounterOp::WaitKey,
        crate::native_vm::runtime::constants::COUNTER_CHECK_VALUE => CounterOp::CheckValue,
        crate::native_vm::runtime::constants::COUNTER_CHECK_ACTIVE => CounterOp::CheckActive,
        _ => CounterOp::Unknown,
    }
}

fn arg_int(args: &[Value], idx: usize) -> i64 {
    args.get(idx).and_then(Value::as_i64).unwrap_or(0)
}

pub(super) fn configured_count(tables: &crate::native_vm::runtime::tables::AssetTables) -> Result<usize> {
    let count = tables
        .gameexe
        .as_ref()
        .and_then(|cfg| cfg.get_usize("COUNTER.CNT"))
        .unwrap_or(16);
    anyhow::ensure!(
        count <= crate::native_vm::original_save::MAX_SNAPSHOT_COUNT,
        "invalid Siglus counter count {count}"
    );
    Ok(count)
}

pub fn dispatch(ctx: &mut CommandContext, form_id: u32, args: &[Value]) -> Result<bool> {
    let Some((chain_pos, chain_ref)) =
        crate::native_vm::runtime::forms::prop_access::parse_element_chain_ctx(ctx, form_id, args)
    else {
        return Ok(false);
    };
    let chain = chain_ref.to_vec();

    if chain.len() >= 2 && chain[1] != ctx.ids.elm_array {
        match resolve_counter_list_op(chain[1]) {
            CounterListOp::GetSize => {
                let size = ctx.globals.counter_lists.get(&form_id).map_or(0, Vec::len);
                // Only the ordinary list is lazy. EXCALL.ALLOC creates its own slots.
                let size = if form_id == super::codes::FORM_GLOBAL_COUNTER {
                    size.max(configured_count(&ctx.tables)?)
                } else {
                    size
                };
                ctx.push(Value::Int(size as i64));
                return Ok(true);
            }
            CounterListOp::Unknown => return Ok(false),
        }
    }

    if chain.len() < 3 || chain[1] != ctx.ids.elm_array {
        return Ok(false);
    }
    let idx = super::checked_index(i64::from(chain[2]))?;
    let params = crate::native_vm::runtime::forms::prop_access::script_args(args, chain_pos);

    let assignment = if chain.len() == 3 {
        let (al_id, _, rhs) = super::prop_access::infer_assign_and_ret_ctx(ctx, chain_pos, args);
        (al_id == Some(1)).then(|| rhs.as_ref().and_then(Value::as_i64).unwrap_or(0))
    } else {
        None
    };
    let counters = ctx.globals.counter_lists.entry(form_id).or_default();
    ensure_len(counters, idx);
    Ok(dispatch_one(
        &mut counters[idx],
        CounterOwner::List {
            form_id,
            index: idx,
        },
        &chain[3..],
        params,
        assignment,
        &mut ctx.wait,
        &mut ctx.stack,
    ))
}

// cmd_others.cpp routes both standalone counters and FRAMEACTION.COUNTER
// through tnm_command_proc_counter. Only the wait target depends on the owner.
pub(super) fn dispatch_one(
    counter: &mut Counter,
    owner: CounterOwner,
    tail: &[i32],
    params: &[Value],
    assignment: Option<i64>,
    wait: &mut VmWait,
    stack: &mut Vec<Value>,
) -> bool {
    let arg = |i| arg_int(params, i);
    let mut result = 0;
    let op = match tail.first() {
        Some(&code) => resolve_counter_op(code),
        None => {
            if let Some(value) = assignment {
                counter.set_count(value);
                stack.push(Value::Int(0));
            } else {
                stack.push(Value::Int(counter.get_count()));
            }
            return true;
        }
    };
    match op {
        CounterOp::Set => counter.set_count(arg(0)),
        CounterOp::Get => result = counter.get_count(),
        CounterOp::Reset => counter.reset(),
        CounterOp::Start => counter.start(),
        CounterOp::StartReal => counter.start_real(),
        CounterOp::StartFrame => counter.start_frame(arg(0), arg(1), arg(2)),
        CounterOp::StartFrameReal => counter.start_frame_real(arg(0), arg(1), arg(2)),
        CounterOp::StartFrameLoop => counter.start_frame_loop(arg(0), arg(1), arg(2)),
        CounterOp::StartFrameLoopReal => counter.start_frame_loop_real(arg(0), arg(1), arg(2)),
        CounterOp::Stop => counter.stop(),
        CounterOp::Resume => counter.resume(),
        CounterOp::Wait | CounterOp::WaitKey => {
            let key_skip = op == CounterOp::WaitKey;
            wait.wait_counter_owner(owner, arg(0), key_skip, key_skip);
            return true;
        }
        CounterOp::CheckValue => {
            let target = arg(0);
            let cur = counter.get_count();
            result = i64::from(cur >= target);
            if env_is_set!("SG_COUNTER_TRACE") {
                eprintln!(
                    "[SG_DEBUG][COUNTER] CHECK_VALUE owner={owner:?} cur={cur} target={target} ok={result}"
                );
            }
        }
        CounterOp::CheckActive => result = i64::from(counter.is_running()),
        CounterOp::Unknown => return false,
    }
    stack.push(Value::Int(result));
    true
}
