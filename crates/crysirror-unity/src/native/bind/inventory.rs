// SPDX-License-Identifier: MPL-2.0
//! Test-only evidence about how candidates were installed. Preserve the
//! original inventory denominator and surface fallback registrations in a
//! separate file. Absence from this list is not evidence of correct behavior.
use crysirror_dotnet::clr::{Assembly, Runtime, metadata::MethodDef};
use std::{cell::RefCell, collections::BTreeSet};

type Rows = BTreeSet<(String, u32, &'static str)>;
thread_local! {
    static REPORT: RefCell<Option<Rows>> = const {RefCell::new(None)};
}

pub(crate) fn capture(f: impl FnOnce()) -> Rows {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            REPORT.set(None);
        }
    }
    let _reset = Reset;
    REPORT.set(Some(BTreeSet::new()));
    f();
    REPORT.take().unwrap_or_default()
}

pub(super) fn record(asm: &Assembly, m: &MethodDef, kind: &'static str) {
    REPORT.with_borrow_mut(|current| {
        let Some(rows) = current else { return };
        if m.body.is_none() && m.impl_flags & 0x1000 != 0 {
            rows.insert((asm.module_name.clone(), m.token, kind));
        }
    })
}

pub(super) fn accessor(
    vm: &Runtime,
    assembly: usize,
    owner: &str,
    name: &str,
    arity: usize,
    static_: bool,
    kind: &'static str,
) {
    if !REPORT.with_borrow(Option::is_some) {
        return;
    }
    let Ok(asm) = vm.assembly(assembly) else {
        return;
    };
    let Ok(ty) = vm
        .find_type(assembly, owner)
        .and_then(|t| asm.type_def(t.token))
    else {
        return;
    };
    for &token in &ty.methods {
        let Ok(m) = asm.method(token) else { continue };
        if m.name != name || m.signature.has_this == static_ || m.signature.params.len() != arity {
            continue;
        }
        let target = super::generated_wrappers::injected(asm, &ty.methods, m)
            .or_else(|| super::early_wrappers::callee(asm, m))
            .unwrap_or(m);
        record(asm, target, kind);
    }
}
