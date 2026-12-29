// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! wamsoft plugins whose native work is a host-process boundary.
//!
//! - fpslimit.dll (wamsoft/fpslimit c6a456d7 Main.cpp): `System.fpslimit`;
//!   the native continuous hook sleeps until `1000 / fpslimit` ms have passed
//!   since the previous event-loop pass. Here the adapter does not begin the
//!   next frame pass before that tick; the host thread never sleeps.
//! - stdio.dll (wamsoft/stdio 8de3cfea main.cpp): `System.stdout/stderr`
//!   write to the engine log, which is this player's console. There is no
//!   console input, so `System.stdin()` answers "" (getline at end of input).
//! - console.dll (wamsoft/console 812ea608 main.cpp): the native attaches to
//!   a parent console and evaluates typed lines as TJS. A game has no parent
//!   console here, so it logs "attach console failed" as the native does.
//! - shellExecute.dll (wamsoft/shellExecute 6ed62d0b) and process.dll
//!   (wamsoft/process 5d9b785a): a game script does not launch host
//!   programs from this player, matching `System.shellExecute`. Each call
//!   answers the native failure value (`INVALID_HANDLE_VALUE`, false or an
//!   `error` status) and logs what was declined.
use crate::natives::{Rt, methods, native_class, this_of};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle, Variant},
};

/// The native's `fpsLimitValue`, 1000 by default; 0 is stored as 1000.
pub(crate) struct FpsLimit {
    pub(crate) linked: bool,
    pub(crate) value: i64,
    pub(crate) previous: Option<u64>,
}

impl Default for FpsLimit {
    fn default() -> Self {
        Self { linked: false, value: 1000, previous: None }
    }
}

/// Whether a new event-loop pass may begin at `now` (ms).
pub(crate) fn admit_pass(rt: &mut Rt, now: u64) -> bool {
    let limit = &mut rt.host_mut().fps_limit;
    if !limit.linked {
        return true;
    }
    // `(prevTime + 1000 / fpsLimitValue) - now` in the native's int math.
    let interval = 1000 / limit.value;
    if let Some(previous) = limit.previous
        && (previous as i64).saturating_add(interval) > now as i64
    {
        return false;
    }
    limit.previous = Some(now);
    true
}

pub(crate) fn install_fps_limit(rt: &mut Rt) {
    let Some(system) = rt.global_member("System").object_handle() else { return };
    let now = rt.host().now;
    let limit = &mut rt.host_mut().fps_limit;
    limit.linked = true;
    limit.previous = Some(now);
    rt.register_object_native_property(
        system,
        "fpslimit",
        |rt, _| Ok(Variant::Integer(rt.host().fps_limit.value)),
        |rt, _, v| {
            let value = v.to_integer()? as i32 as i64;
            rt.host_mut().fps_limit.value = if value == 0 { 1000 } else { value };
            Ok(())
        },
    );
}

fn log(rt: &mut Rt, line: String) {
    rt.host_mut().push_log(line);
}

pub(crate) fn install_stdio(rt: &mut Rt) {
    let Some(system) = rt.global_member("System").object_handle() else { return };
    // stdout and stderr reach the engine log; stdin has no source.
    rt.register_object_native_property_with_access(
        system,
        "stdioState",
        crysirror_tjs2::runtime::NativePropertyAccess::ReadOnly,
        |_, _| Ok(Variant::Integer(0x06)),
        |_, _, _| Ok(()),
    );
    methods(rt, system, &[
        ("attachConsole", |_, _, _| Ok(Variant::Integer(1))),
        ("allocConsole", |_, _, _| Ok(Variant::Integer(1))),
        ("freeConsole", |_, _, _| Ok(Variant::Integer(1))),
        ("stdin", |_, _, _| Ok(Variant::String(String::new().into()))),
        ("stdout", |rt, _, a| {
            if let Some(v) = a.first() {
                let text = v.to_tjs_string()?;
                log(rt, format!("[stdout] {text}"));
            }
            Ok(Variant::Void)
        }),
        ("stderr", |rt, _, a| {
            if let Some(v) = a.first() {
                let text = v.to_tjs_string()?;
                log(rt, format!("[stderr] {text}"));
            }
            Ok(Variant::Void)
        }),
        ("flush", |_, _, _| Ok(Variant::Void)),
    ]);
}

pub(crate) fn install_console(rt: &mut Rt) {
    log(rt, "attach console failed".into());
}

fn declined(rt: &mut Rt, what: &str, a: &[Variant]) -> Result<()> {
    let target = a.first().map(Variant::to_tjs_string).transpose()?.unwrap_or_default();
    let param = a.get(1).map(Variant::to_tjs_string).transpose()?.unwrap_or_default();
    log(rt, format!("{what}({target:?}, {param:?}) declined by the player"));
    Ok(())
}

fn command_execute(rt: &mut Rt, _: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    if a.is_empty() {
        return Err(TjsError::bad_param_count());
    }
    if !matches!(a[0], Variant::String(_)) {
        return Err(TjsError::invalid_param());
    }
    declined(rt, "System.commandExecute", &a)?;
    let stdout = rt.alloc_array_object(vec![]);
    let d = rt.alloc_dictionary_object();
    rt.set_object_member(d, "stdout", Variant::Object(stdout));
    rt.set_object_member(d, "status", Variant::String("error".to_string().into()));
    rt.set_object_member(d, "message", Variant::String("The player does not launch host programs.".to_string().into()));
    Ok(Variant::Object(d))
}

pub(crate) fn install_shell_execute(rt: &mut Rt) {
    if let Some(window) = rt.global_member("Window").object_handle() {
        methods(rt, window, &[
            ("shellExecute", |rt, t, a| {
                this_of(rt, t, "Window.shellExecute")?;
                declined(rt, "Window.shellExecute", &a)?;
                Ok(Variant::Integer(-1))
            }),
            ("commandExecute", |rt, t, a| {
                this_of(rt, t, "Window.commandExecute")?;
                declined(rt, "Window.commandExecute", &a)?;
                Ok(Variant::Integer(-1))
            }),
            ("terminateProcess", |_, _, _| Ok(Variant::Void)),
            ("commandSendSignal", |_, _, _| Ok(Variant::Integer(0))),
        ]);
    }
    if let Some(system) = rt.global_member("System").object_handle() {
        methods(rt, system, &[("commandExecute", command_execute)]);
    }
}

pub(crate) fn install_process(rt: &mut Rt) {
    let class = native_class(rt, "Process", |_, _, _| Ok(Variant::Void));
    methods(rt, class, &[
        ("execute", |rt, _, a| {
            declined(rt, "Process.execute", &a)?;
            Ok(Variant::Integer(0))
        }),
        ("commandExecute", |rt, _, a| {
            declined(rt, "Process.commandExecute", &a)?;
            Ok(Variant::Integer(0))
        }),
        ("terminate", |_, _, _| Ok(Variant::Void)),
        ("sendSignal", |_, _, _| Ok(Variant::Integer(0))),
    ]);
    rt.register_object_native_property_with_access(
        class,
        "status",
        crysirror_tjs2::runtime::NativePropertyAccess::ReadOnly,
        |_, _| Ok(Variant::Integer(0)),
        |_, _, _| Ok(()),
    );
    if let Some(system) = rt.global_member("System").object_handle() {
        methods(rt, system, &[("commandExecute", command_execute)]);
    }
}
