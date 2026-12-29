// SPDX-License-Identifier: MPL-2.0
//! Owner-side clocks for the Win64 presentation dispatcher (0x189E40,
//! 0x19A9F0 and 0x1F30D0). Counters use 60 Hz. WAIT_TIME uses milliseconds.
use super::*;

#[derive(Default)]
pub(super) struct Timing {
    origin_ms: u64,
    counter: (u64, i16),
    pending: Option<(Event, Gate)>,
    // A press inside a scope latches skip until SKIP_SCOPE_END.
    scope: Option<bool>,
}

enum Gate {
    Count { end: u64, mode: i16 },
    Time(u64),
    Counter(u64),
    Text,
}

fn frames(n: i32) -> u64 {
    (n.max(0) as u64 * 1000).div_ceil(60)
}

fn pair(args: &[u8]) -> Result<(i16, i16)> {
    Ok(match args {
        [] => (0, 0),
        &[a, b] => (i16::from_le_bytes([a, b]), 0),
        &[a, b, c, d] => (i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])),
        _ => bail!("invalid LUCA counter operands"),
    })
}

impl Timing {
    pub(super) fn skipping(&mut self, held: bool, pressed: bool) -> bool {
        if let Some(skip) = &mut self.scope {
            *skip |= held || pressed;
            return *skip;
        }
        held
    }
    pub(super) fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn begin(
        &mut self,
        vm: &mut Scenario,
        event: Event,
        now: u64,
        skipping: bool,
    ) -> Result<()> {
        ensure!(vm.owns(&event) && !self.waiting(), "stale LUCA timer");
        let Operation::Native { opcode, operands } = &event.operation else {
            bail!("expected LUCA timer")
        };
        let args = operands.as_slice();
        let gate = match *opcode {
            0x30 | 0x49 => {
                let (ticks, mode) = pair(args)?;
                // -1 disables the script task. It cannot be treated as a zero delay.
                ensure!(ticks >= 0, "unsupported LUCA script pause {ticks}");
                Gate::Count {
                    end: now.saturating_add(frames(i32::from(ticks))),
                    mode,
                }
            }
            0x31 => {
                ensure!(
                    matches!(args.len(), 0 | 4 | 5),
                    "invalid LUCA WAIT_TIME operands"
                );
                let ms = if args.is_empty() {
                    0
                } else {
                    u32::from_le_bytes(args[..4].try_into()?)
                };
                if ms == 0 {
                    self.origin_ms = now;
                    return vm.complete(event);
                }
                Gate::Time(self.origin_ms.saturating_add(ms.into()))
            }
            0x26 => {
                let (ticks, _) = pair(args)?;
                ensure!(ticks <= 0, "unsupported LUCA timed MESSAGE_WAIT");
                Gate::Text
            }
            0x32 if args.is_empty() => Gate::Text,
            0x33 => {
                let (mode, value) = pair(args)?;
                if mode == 0 {
                    self.counter = (now, value);
                    return vm.complete(event);
                }
                let (start, initial) = self.counter;
                Gate::Counter(start.saturating_add(frames(i32::from(value) - i32::from(initial))))
            }
            0x68 | 0x69 if args.is_empty() => {
                self.scope = (*opcode == 0x68).then_some(skipping);
                return vm.complete(event);
            }
            _ => bail!("invalid LUCA timing command {opcode:#x}"),
        };
        self.pending = Some((event, gate));
        Ok(())
    }

    pub(super) fn forced(&self) -> bool {
        matches!(self.pending, Some((_, Gate::Count { mode: ..=-1, .. })))
    }

    pub(super) fn poll(
        &mut self,
        vm: &mut Scenario,
        now: u64,
        advance: bool,
        skipping: bool,
        revealing: bool,
    ) -> Result<bool> {
        let Some((_, gate)) = &self.pending else {
            return Ok(true);
        };
        let allow = vm.assigned(26013).unwrap_or(0) == 0;
        let done = match *gate {
            Gate::Count { end, mode } => now >= end || (mode >= 0 && allow && advance),
            Gate::Time(end) => now >= end || (allow && advance),
            Gate::Counter(end) => now >= end || (allow && skipping),
            Gate::Text => !revealing,
        };
        if done {
            vm.complete(self.pending.take().unwrap().0)?;
        }
        Ok(done)
    }
}
