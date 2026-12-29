// Copyright (C) 2026 CrySirror contributors. MPL-2.0.
//! Thin native syscall policy over CrySirror's shared clock. No factory is
//! registered until resource bootstrap and useful presentation are implemented.
//! The optional Windows debug-log interface is explicitly absent; this does not
//! implement or pretend to buffer, persist, or connect a generic log service.
use crate::vm::{
    external::{Argument, HllReturn},
    ExternalCall, ExternalTarget, Machine,
};
use anyhow::{bail, ensure, Context, Result};
use crysirror_core::service::HostServices;
use sha2::{Digest, Sha256};
/// Verified original OutputLog.dll (2004-03-10), never loaded or executed.
#[derive(Clone, Debug)]
pub struct AbsentDebugLog {
    _verified: (),
}
impl AbsentDebugLog {
    pub fn verify_native_library(bytes: &[u8]) -> Result<Self> {
        const HASH: [u8; 32] = [
            0x8c, 0x02, 0x3f, 0x38, 0x77, 0x69, 0x94, 0xdb, 0x5c, 0x7c, 0xc3, 0x6a, 0x5c, 0xe4,
            0x09, 0xb4, 0x33, 0xef, 0xc2, 0x51, 0xa8, 0x79, 0xfc, 0xf8, 0x32, 0xb6, 0x07, 0xb6,
            0x2f, 0xee, 0x04, 0xc8,
        ];
        // The module is a debugging aid in every build. Another build is given the
        // same answers: no log window is there.
        if bytes.len() != 33280 || Sha256::digest(bytes)[..] != HASH {
            log::warn!("System4 OutputLog.dll is not the reviewed build; its log is discarded");
        }
        Ok(Self { _verified: () })
    }
}
#[derive(Clone, Debug, Default)]
pub struct Bridge {
    pub(crate) sprite_libraries: crate::library::SpriteLibraries,
    pub debug_log: Option<AbsentDebugLog>,
    sleep: Option<(u32, u64)>,
    pub absent_debug_calls: u64,
    pub clock_calls: u64,
    pub log_calls: u64,
    pub sact: Option<crate::sact::Sact>,
    pub input: crate::input::Input,
    pub assets: Option<std::sync::Arc<crate::assets::Assets>>,
    pub(crate) buffered_input: bool,
    /// Original System40.ini UseJoypad; None until bootstrap completes.
    pub(crate) joypad_enabled: Option<bool>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dispatch {
    Completed,
    WaitUntil(u64),
    Presented,
}
impl Bridge {
    pub fn dispatch(
        &mut self,
        m: &mut Machine,
        call: &ExternalCall,
        host: &mut dyn HostServices,
    ) -> Result<Dispatch> {
        self.dispatch_scoped(m, call, host, None)
    }
    pub fn dispatch_for(
        &mut self,
        client: crysirror_core::state::ClientId,
        m: &mut Machine,
        call: &ExternalCall,
        host: &mut dyn HostServices,
    ) -> Result<Dispatch> {
        self.dispatch_scoped(m, call, host, Some(client))
    }
    fn dispatch_scoped(
        &mut self,
        m: &mut Machine,
        call: &ExternalCall,
        host: &mut dyn HostServices,
        client: Option<crysirror_core::state::ClientId>,
    ) -> Result<Dispatch> {
        match call.target {
            ExternalTarget::Hll { library, function } => {
                let program = m.program.clone();
                let l = &program.libraries[library];
                let f = &l.functions[function];
                let args = m.hll_arguments(call)?;
                if std::env::var_os("SYSTEM4_TRACE").is_some() {
                    eprintln!("S4 HLL {}.{} {:?}", String::from_utf8_lossy(&l.name), String::from_utf8_lossy(&f.name), args);
                }
                if l.name == b"SACT2" && args.is_empty() && f.return_kind == 10 {
                    let value = match f.name.as_slice() {
                        b"GetScreenWidth" => Some(
                            self.sact
                                .as_ref()
                                .context("SACT2 native canvas absent")?
                                .canvas[0] as i32,
                        ),
                        b"GetScreenHeight" => Some(
                            self.sact
                                .as_ref()
                                .context("SACT2 native canvas absent")?
                                .canvas[1] as i32,
                        ),
                        b"GetMainSurfaceNumber" => Some(-1),
                        b"GAME_MSG_GetNumof" => Some(i32::try_from(m.program.messages.len())?),
                        b"Timer_Get" => {
                            self.clock_calls += 1;
                            Some(host.now_ms() as u32 as i32)
                        }
                        _ => None,
                    };
                    if let Some(value) = value {
                        m.complete_hll(call, HllReturn::Scalar(value))?;
                        return Ok(Dispatch::Completed);
                    }
                }
                if l.name == b"SACT2" && f.name == b"Init" {
                    // Chipmunk's pre-link hook selects Init(IMainSystem) or
                    // Init(IMainSystem, cache_size). The shared host owns caching.
                    let valid = match args.as_slice() {
                        [Argument::Scalar { kind: 26, .. }] => {
                            self.sprite_libraries.get(&library)
                                == Some(&crate::library::SpriteEngine::Chipmunk)
                        }
                        [_, Argument::Scalar { kind: 10, .. }] => true,
                        _ => false,
                    };
                    ensure!(f.return_kind == 10 && valid, "SACT2.Init ABI");
                    let client = client.context("SACT2.Init requires explicit client scope")?;
                    let sact = self
                        .sact
                        .as_mut()
                        .context("SACT2.Init requires native logical canvas metadata")?;
                    let result = sact.init(client, host)?;
                    m.complete_hll(call, HllReturn::Scalar(result))?;
                    return Ok(Dispatch::Completed);
                }
                if l.name == b"SACT2" {
                    let client = client.context("SACT2 requires explicit client scope")?;
                    if f.name.starts_with(b"Joypad") {
                        // UseJoypad=false: the original engine has no pad
                        // device, so there are no key states, sticks or
                        // vibration. The player's own mapping turns a pad into
                        // keys, so an enabled pad reads as one not plugged in.
                        if self.joypad_enabled == Some(true) {
                            log::info!("System4: UseJoypad is set; the pad acts through the player's key mapping");
                            self.joypad_enabled = Some(false);
                        }
                        ensure!(self.joypad_enabled.is_some(), "System4 joypad call before the configuration is read");
                        let returned = match (f.name.as_slice(), f.return_kind, args.as_slice()) {
                            (b"Joypad_ClearKeyDownFlag", 0, [Argument::Scalar { kind: 10, .. }]) => HllReturn::Void,
                            (b"Joypad_IsKeyDown", 10, [Argument::Scalar { kind: 10, .. }, Argument::Scalar { kind: 10, .. }]) => HllReturn::Scalar(0),
                            (b"Joypad_GetNumof", 10, []) => HllReturn::Scalar(0),
                            (b"Joypad_GetAnalogStickStatus", 47, [Argument::Scalar { kind: 10, .. }, Argument::Scalar { kind: 10, .. }, Argument::Reference { kind: 19, .. }, Argument::Reference { kind: 19, .. }]) => HllReturn::Scalar(0),
                            (b"Joypad_GetDigitalStickStatus", 47, [Argument::Scalar { kind: 10, .. }, Argument::Scalar { kind: 10, .. }, Argument::Reference { kind: 51, .. }, Argument::Reference { kind: 51, .. }, Argument::Reference { kind: 51, .. }, Argument::Reference { kind: 51, .. }]) => HllReturn::Scalar(0),
                            (b"JoypadQuake_Set", 0, [Argument::Scalar { kind: 10, .. }, Argument::Scalar { kind: 10, .. }, Argument::Scalar { kind: 10, .. }]) => HllReturn::Void,
                            _ => bail!("unsupported no-joypad SACT2 {} ABI", String::from_utf8_lossy(&f.name)),
                        };
                        m.complete_hll(call, returned)?;
                        return Ok(Dispatch::Completed);
                    }
                    if f.return_kind == 10 {
                        let scalars = args
                            .iter()
                            .map(|a| match a {
                                Argument::Scalar { kind: 10, bits } => Some(*bits),
                                _ => None,
                            })
                            .collect::<Option<Vec<_>>>();
                        if let Some(scalars) = scalars {
                            if f.name == b"Update" && scalars.is_empty() {
                                bail!("System4 Update requires the retained native scene presentation actor");
                            }
                            if let Some(sprites) =
                                self.sact.as_mut().and_then(|s| s.sprites.as_mut())
                            {
                                if let Some(value) =
                                    sprites.scalar_for_engine(client, &f.name, &scalars, host, self.sprite_libraries.contains_key(&library))?
                                {
                                    m.complete_hll(call, HllReturn::Scalar(value))?;
                                    return Ok(Dispatch::Completed);
                                }
                            }
                        }
                    }
                    if matches!(
                        f.name.as_slice(),
                        b"Key_IsDown"
                            | b"Key_ClearFlag"
                            | b"Key_ClearFlagNoCtrl"
                            | b"Key_ClearFlagOne"
                            | b"Mouse_GetPos"
                            | b"Mouse_GetWheel"
                            | b"Mouse_ClearWheel"
                    ) {
                        let observation = if !self.buffered_input || f.name == b"Mouse_GetPos" {
                            let observation = host.input_observation(client)?;
                            crate::input::Input::validate_scope(observation, client)?;
                            Some(observation)
                        } else {
                            None
                        };
                        let mut input = self.input.clone();
                        if !self.buffered_input {
                            input.observe(observation.unwrap());
                        }
                        let returned = match (f.name.as_slice(), f.return_kind, args.as_slice()) {
                            (b"Key_IsDown", 10, [Argument::Scalar { kind: 10, bits }]) => {
                                HllReturn::Scalar(input.key(*bits)?)
                            }
                            (b"Key_ClearFlag", 10, []) => {
                                input.clear(false);
                                HllReturn::Scalar(1)
                            }
                            (b"Key_ClearFlagNoCtrl", 0, []) => {
                                input.clear(true);
                                HllReturn::Void
                            }
                            (b"Key_ClearFlagOne", 0, [Argument::Scalar {kind:10,bits:key}]) => {
                                input.clear_one(*key)?;
                                HllReturn::Void
                            }
                            (b"Mouse_ClearWheel", 0, []) => {
                                input.clear_wheel();
                                HllReturn::Void
                            }
                            (
                                b"Mouse_GetPos",
                                10,
                                [Argument::Reference {
                                    kind: 18,
                                    page: xp,
                                    index: xi,
                                }, Argument::Reference {
                                    kind: 18,
                                    page: yp,
                                    index: yi,
                                }],
                            ) => {
                                let (pos, focused) =
                                    crate::input::Input::pointer(observation.unwrap())?;
                                m.heap.set(*xp, *xi, pos[0])?;
                                m.heap.set(*yp, *yi, pos[1])?;
                                HllReturn::Scalar(focused)
                            }
                            (
                                b"Mouse_GetWheel",
                                0,
                                [Argument::Reference {
                                    kind: 18,
                                    page: xp,
                                    index: xi,
                                }, Argument::Reference {
                                    kind: 18,
                                    page: yp,
                                    index: yi,
                                }],
                            ) => {
                                let [forward, back] = input.wheel();
                                m.heap.set(*xp, *xi, forward)?;
                                m.heap.set(*yp, *yi, back)?;
                                HllReturn::Void
                            }
                            _ => bail!("unsupported native SACT2 input ABI"),
                        };
                        if std::env::var_os("SYSTEM4_TRACE").is_some() {
                            eprintln!("S4 RET {} {:?} obs={:?}", String::from_utf8_lossy(&f.name), returned, observation.map(|o| (o.pointer, o.pointer_inside, o.focused, o.buttons_down, o.buttons_pressed, o.revision)));
                        }
                        m.complete_hll(call, returned)?;
                        self.input = input;
                        return Ok(Dispatch::Completed);
                    }
                }
                if l.name == b"OutputLog" && self.debug_log.is_some() {
                    // Original DLL Create RVA1000 tries GetModuleHandleA(DPLogViewer.ade),
                    // GetProcAddress(GetInterface), GUID, then vtable[0]. Without that module
                    // the exact native branch returns -1. Other disconnected exports have
                    // their own explicit behavior. No generic unknown-HLL no-op fallback.
                    let result = match (f.name.as_slice(), f.return_kind, args.as_slice()) {
                        (b"Create", 10, [Argument::String { .. }]) => HllReturn::Scalar(-1),
                        (
                            b"Output",
                            0,
                            [Argument::Scalar { kind: 10, .. }, Argument::String { .. }],
                        ) => HllReturn::Void,
                        (b"Clear", 0, [Argument::Scalar { kind: 10, .. }]) => HllReturn::Void,
                        (
                            b"Save",
                            10 | 47,
                            [Argument::Scalar { kind: 10, .. }, Argument::String { .. }],
                        ) => HllReturn::Scalar(0),
                        (
                            b"EnableAutoSave",
                            47,
                            [Argument::Scalar { kind: 10, .. }, Argument::String { .. }],
                        ) => HllReturn::Scalar(0),
                        (b"DisableAutoSave", 47, [Argument::Scalar { kind: 10, .. }]) => {
                            HllReturn::Scalar(0)
                        }
                        _ => bail!("unsupported reviewed OutputLog function/ABI"),
                    };
                    m.complete_hll(call, result)?;
                    self.absent_debug_calls += 1;
                    return Ok(Dispatch::Completed);
                }
                bail!(
                    "unsupported original System4 HLL {}.{} pc={:#x}; external call retained",
                    String::from_utf8_lossy(&l.name),
                    String::from_utf8_lossy(&f.name),
                    call.pc
                )
            }
            ExternalTarget::System(6) => {
                let client = client.context("System4 output requires explicit client scope")?;
                m.validate_system(call)?;
                let bytes = m.heap.string(m.stack_value(0)?)?;
                let text = m.program.code_page.text(&bytes, bytes.len()).context("System4 system.Output encoding")?;
                host.append_log(client, &text)?;
                // system.Output returns the same native string: the caller's
                // following S_POP remains responsible for releasing it.
                m.complete_system(call, 0, None)?;
                self.log_calls += 1;
                Ok(Dispatch::Completed)
            }
            ExternalTarget::System(0x0d) => {
                let now = host.now_ms() as u32 as i32;
                m.complete_system(call, 0, Some(now))?;
                self.clock_calls += 1;
                Ok(Dispatch::Completed)
            }
            ExternalTarget::System(0x15) => {
                let ms = m.stack_value(0)?;
                ensure!(ms >= 0, "System4 negative Sleep unsupported");
                let now = host.now_ms();
                let deadline = if let Some((pc, end)) = self.sleep {
                    ensure!(pc == call.pc, "stale System4 sleep continuation");
                    end
                } else {
                    let end = now
                        .checked_add(ms as u64)
                        .context("System4 sleep clock overflow")?;
                    self.sleep = Some((call.pc, end));
                    end
                };
                if now < deadline {
                    return Ok(Dispatch::WaitUntil(deadline));
                }
                m.complete_system(call, 1, None)?;
                self.sleep = None;
                self.clock_calls += 1;
                Ok(Dispatch::Completed)
            }
            _ => bail!(
                "unsupported original System4 syscall {:?} pc={:#x}; external call retained",
                call.target,
                call.pc
            ),
        }
    }
}
