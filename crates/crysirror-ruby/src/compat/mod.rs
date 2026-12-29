// SPDX-License-Identifier: MPL-2.0
//! The standard library pieces MRI 1.8 / 1.9 programs expect and mruby lacks: Zlib, string
//! encodings and transcoding, and the methods each generation had (or still had). Installed
//! once per VM after [`Vm::dialect`] is set.

use alloc::{format, string::String, vec, vec::Vec};

use crate::error::VmResult;
use crate::value::Value;
use crate::vm::{Dialect, Vm};

mod transcode;
mod zlib;

const COMMON: &str = include_str!("common.rb");
const RUBY18: &str = include_str!("ruby18.rb");
const RUBY19: &str = include_str!("ruby19.rb");
const THREAD: &str = include_str!("thread.rb");

fn run(vm: &mut Vm, name: &str, src: &str) -> VmResult<()> {
    let opts = crate::compile::Options { filename: name, ..Default::default() };
    let bin = crate::compile::compile(src.as_bytes(), &opts)
        .map_err(|e| crate::error::VmError::Rite(format!("{name}: {e}")))?;
    vm.load_and_run(&bin)?;
    Ok(())
}

fn arg_bytes(vm: &Vm, a: &[Value], i: usize) -> Vec<u8> {
    a.get(i).and_then(|v| vm.str_bytes(*v)).map(|b| b.to_vec()).unwrap_or_default()
}

fn arg_str(vm: &Vm, a: &[Value], i: usize) -> String {
    String::from_utf8_lossy(&arg_bytes(vm, a, i)).into_owned()
}

fn binary(vm: &mut Vm, bytes: &[u8]) -> Value {
    let v = vm.str_new(bytes);
    vm.str_set_binary(v, true);
    v
}

/// `[status, value]`: status 0 is success, otherwise value is the error message.
fn outcome(vm: &mut Vm, r: Result<Vec<u8>, (i64, String)>) -> Value {
    match r {
        Ok(b) => {
            let s = binary(vm, &b);
            vm.ary_new(vec![Value::Int(0), s])
        }
        Err((code, msg)) => {
            let s = vm.str_new(msg.as_bytes());
            vm.ary_new(vec![Value::Int(code), s])
        }
    }
}

/// Installs the dialect's library into `vm`.
pub fn install(vm: &mut Vm) -> VmResult<()> {
    let kernel = vm.core.kernel;
    vm.define_method(kernel, "__cr_zlib", |vm, _s, a, _b| {
        let op = arg_str(vm, a, 0);
        let data = arg_bytes(vm, a, 1);
        let n = match a.get(2) {
            Some(Value::Int(i)) => *i,
            _ => 0,
        };
        let r = zlib::run(&op, &data, n);
        Ok(match r {
            zlib::Out::Bytes(b) => outcome(vm, Ok(b)),
            zlib::Out::Int(i) => vm.ary_new(vec![Value::Int(0), Value::Int(i)]),
            zlib::Out::Err(m) => outcome(vm, Err((1, m))),
        })
    });
    vm.define_method(kernel, "__cr_transcode", |vm, _s, a, _b| {
        let data = arg_bytes(vm, a, 0);
        let from = arg_str(vm, a, 1);
        let to = arg_str(vm, a, 2);
        let invalid = a.get(3).map(|v| v.truthy()).unwrap_or(false);
        let undef = a.get(4).map(|v| v.truthy()).unwrap_or(false);
        let replace = a.get(5).and_then(|v| vm.str_bytes(*v)).map(|b| b.to_vec());
        let r = transcode::transcode(&data, &from, &to, invalid, undef, replace.as_deref());
        Ok(outcome(vm, r))
    });
    vm.define_method(kernel, "__cr_valid_encoding", |vm, _s, a, _b| {
        let data = arg_bytes(vm, a, 0);
        let enc = arg_str(vm, a, 1);
        Ok(Value::bool(transcode::valid(&data, &enc)))
    });
    vm.define_method(kernel, "__cr_set_binary", |vm, _s, a, _b| {
        let v = a.first().copied().unwrap_or(Value::Nil);
        let flag = a.get(1).map(|f| f.truthy()).unwrap_or(true);
        vm.str_set_binary(v, flag);
        Ok(v)
    });
    vm.define_method(kernel, "__cr_str_enc", |vm, _s, a, _b| {
        let Some(o) = a.first().and_then(|v| v.obj()) else { return Ok(Value::Int(0)) };
        if let Some(Value::Int(i)) = a.get(1) {
            vm.heap.get_mut(o).enc = (*i).clamp(0, 255) as u8;
        }
        Ok(Value::Int(vm.heap.get(o).enc as i64))
    });
    vm.define_method(kernel, "__cr_binary?", |vm, _s, a, _b| {
        let v = a.first().copied().unwrap_or(Value::Nil);
        Ok(Value::bool(vm.str_binary(v)))
    });
    run(vm, "(compat)", COMMON)?;
    match vm.dialect {
        Dialect::Ruby18 => run(vm, "(ruby18)", RUBY18)?,
        Dialect::Ruby19 => run(vm, "(ruby19)", RUBY19)?,
        Dialect::Mruby => return Ok(()),
    }
    run(vm, "(thread)", THREAD)
}
