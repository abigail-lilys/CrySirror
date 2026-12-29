// SPDX-License-Identifier: MPL-2.0
//! Midori's action350 screens (action350_innerCall 0xeb4e0), reached with
//! a first argument of -1:
//!
//! - mode 0, the chapter selector: with S[S15+38] and S[S15+37] above
//!   zero it shows res/g/ev/23/2320 (lid 600), 2321 at (150, 16) (lid 601)
//!   with five row buttons 2322..2326 (ids 10..14, 110 px apart; rows past
//!   S[S15+37] − 1 disabled) and stores the picked row + 1 in the register
//!   named by the third argument. There is no cancel.
//! - mode 1, the hint chart on the lid named by the third argument:
//!   res/g/ev/22/2297 (2298 when S[S15+29] is set), sixteen node buttons
//!   2340..2355 (ids 0..15) and a return button 2369 (id 99). A node shows
//!   its preview 2370+k (2386 until its flag S[S15+n] is set) at (398, 16)
//!   until the next input; Escape, the right button or 99 close the chart.
//!
//! The progress marks, hover descriptions, node captions and the preview's
//! transform are not drawn.
use crate::registers::{Registers, Value};
use anyhow::{Result, bail};

pub(super) type Record = (u16, u8, Vec<i32>, Vec<Vec<u8>>);

/// Node positions of the hint chart (v79/v80).
const NODES: [[i32; 2]; 16] = [
    [737, 59], [447, 40], [407, 228], [528, 40], [487, 309], [487, 170], [567, 228], [807, 178],
    [667, 178], [237, 59], [167, 178], [737, 298], [237, 298], [307, 178], [737, 178], [237, 178],
];
/// The system flag offset of each node (v77).
const NODE_FLAGS: [i32; 16] = [23, 21, 22, 28, 30, 29, 31, 32, 33, 24, 25, 27, 34, 26, 36, 35];

fn image(lid: i32, path: &str, [x, y]: [i32; 2], ms: i32) -> Record {
    let effect = if ms > 0 { 9 } else { 255 };
    (0x5e, 0x41, vec![], vec![format!(
        "2,{lid},0,0,{x},{y},-1,-1,{ms},{effect},16,0,-2,0,0,0,0,-1,0,0,{path},0,0,-1,-1,-1,0,0,0,0,font").into_bytes()])
}

fn button(lid: i32, id: i32, [x, y]: [i32; 2], path: &str) -> Record {
    (0x5b, 0x31, vec![], vec![format!(
        "0,1,{lid},{id},{x},{y},1,{path},-2,1,0,-1,-1,-1,-1,0,0,0,0,0,0,0,0,0,0,0").into_bytes()])
}

fn remove(lid: i32, ms: i32) -> Record {
    (0x5f, 0x21, vec![], vec![format!("{lid},{ms},0,*").into_bytes()])
}

#[derive(Debug, PartialEq)]
pub(super) enum Step {
    /// Run these records, then re-enter.
    Run(Vec<Record>),
    /// Disable these (lid, id) buttons, then re-enter.
    Disable(Vec<(i32, i32)>),
    /// Wait for a select-item result (flags as cmdExecSelectItem).
    Select { flags: u32 },
    /// Wait for any input, then re-enter.
    Pause,
    /// Write `value` into `register` and finish.
    Store(i32, i32),
    Finished,
}

#[derive(Debug, PartialEq)]
enum Phase {
    Setup,
    Disable,
    Select,
    Picked,
    Preview,
    Close,
    Done,
}

pub(super) struct Chart {
    pub pc: usize,
    mode: i32,
    lid: i32,
    register: i32,
    locked: Vec<(i32, i32)>,
    phase: Phase,
}

impl Chart {
    /// action350 with first argument -1: mode and the register or layer.
    pub fn new(pc: usize, mode: i32, arg: i32) -> Result<Self> {
        if !matches!(mode, 0 | 1) {
            bail!("unsupported Midori chart mode {mode}");
        }
        let (lid, register) = if mode == 0 { (600, arg) } else { (arg, -1) };
        Ok(Self { pc, mode, lid, register, locked: Vec::new(), phase: Phase::Setup })
    }

    fn sreg(regs: &Registers, n: i32) -> Result<i32> {
        let base = regs.read(Value::System(15))?;
        regs.read(Value::System(base + n))
    }

    /// One pass; `picked` is the last selection's item result.
    pub fn step(&mut self, regs: &Registers, picked: i32) -> Result<Step> {
        let lid = self.lid;
        match self.phase {
            Phase::Setup if self.mode == 0 => {
                let rows = (Self::sreg(regs, 37)? - 1).min(5);
                let chapters = (Self::sreg(regs, 38)? - 1).min(2);
                if chapters < 0 || rows < 0 {
                    self.phase = Phase::Done;
                    return Ok(Step::Finished);
                }
                let mut r = vec![image(lid, r"res\g\ev\23\2320.gyu", [0, 0], 400), image(lid + 1, r"res\g\ev\23\2321.gyu", [150, 16], 400)];
                for k in 0..5 {
                    r.push(button(lid + 1, 10 + k, [0, 110 * k], &format!(r"res\g\ev\23\{}.gyu", 2322 + k)));
                    if k > rows {
                        self.locked.push((lid + 1, 10 + k));
                    }
                }
                self.phase = Phase::Disable;
                Ok(Step::Run(r))
            }
            Phase::Setup => {
                let map = if Self::sreg(regs, 29)? != 0 { 2298 } else { 2297 };
                let mut r = vec![image(lid, &format!(r"res\g\ev\22\{map}.gyu"), [0, 0], 400)];
                for (k, at) in NODES.iter().enumerate() {
                    r.push(button(lid, k as i32, *at, &format!(r"res\g\ev\23\{}.gyu", 2340 + k)));
                }
                r.push(button(lid, 99, [710, 546], r"res\g\ev\23\2369.gyu"));
                self.phase = Phase::Select;
                Ok(Step::Run(r))
            }
            Phase::Disable => {
                self.phase = Phase::Select;
                Ok(Step::Disable(std::mem::take(&mut self.locked)))
            }
            Phase::Select => {
                self.phase = Phase::Picked;
                // Mode 0 ends only on a row; the chart also on cancel keys.
                Ok(Step::Select { flags: if self.mode == 0 { 1 } else { 1 | 2 | 4 } })
            }
            Phase::Picked => {
                let id = picked;
                if self.mode == 0 {
                    self.phase = Phase::Close;
                    return Ok(Step::Store(self.register, id - 9));
                }
                if (0..16).contains(&id) {
                    let seen = Self::sreg(regs, NODE_FLAGS[id as usize])? != 0;
                    let preview = if seen { 2370 + id } else { 2386 };
                    self.phase = Phase::Preview;
                    return Ok(Step::Run(vec![image(lid + 3, &format!(r"res\g\ev\23\{preview}.gyu"), [398, 16], 300)]));
                }
                self.phase = Phase::Close;
                self.step(regs, picked)
            }
            Phase::Preview => {
                self.phase = Phase::Select;
                Ok(Step::Pause)
            }
            Phase::Close => {
                self.phase = Phase::Done;
                let mut r = vec![(0x5d, 0, vec![0], Vec::new())];
                let layers = if self.mode == 0 { vec![lid, lid + 1] } else { vec![lid, lid + 3] };
                r.extend(layers.into_iter().map(|l| remove(l, 400)));
                Ok(Step::Run(r))
            }
            Phase::Done => Ok(Step::Finished),
        }
    }

    /// After a pause the preview leaves before the next selection.
    pub fn leave_preview(&self) -> Option<Record> {
        (self.phase == Phase::Select && self.mode == 1).then(|| remove(self.lid + 3, 250))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_selector_skips_without_progress_and_builds_rows() -> Result<()> {
        let mut regs = crate::native_state_tests::fresh(3)?;
        let mut c = Chart::new(1, 0, 1300)?;
        assert_eq!(c.step(&regs, -1)?, Step::Finished);
        let base = regs.read(Value::System(15))?;
        regs.set_system(base + 37, 3)?;
        regs.set_system(base + 38, 1)?;
        let mut c = Chart::new(1, 0, 1300)?;
        let Step::Run(r) = c.step(&regs, -1)? else { panic!() };
        assert_eq!(r.iter().filter(|r| r.0 == 0x5b).count(), 5);
        assert_eq!(c.step(&regs, -1)?, Step::Disable(vec![(601, 13), (601, 14)]));
        assert_eq!(c.step(&regs, -1)?, Step::Select { flags: 1 });
        assert_eq!(c.step(&regs, 11)?, Step::Store(1300, 2));
        assert!(matches!(c.step(&regs, -1)?, Step::Run(_)));
        assert_eq!(c.step(&regs, -1)?, Step::Finished);
        Ok(())
    }

    #[test]
    fn hint_chart_previews_nodes_until_cancel() -> Result<()> {
        let mut regs = crate::native_state_tests::fresh(3)?;
        let mut c = Chart::new(1, 1, 850)?;
        let Step::Run(r) = c.step(&regs, -1)? else { panic!() };
        assert_eq!(r.len(), 18);
        assert!(matches!(c.step(&regs, -1)?, Step::Select { flags: 7, .. }));
        let Step::Run(r) = c.step(&regs, 3)? else { panic!() };
        assert!(String::from_utf8_lossy(&r[0].3[0]).contains("2386"));
        assert_eq!(c.step(&regs, -1)?, Step::Pause);
        assert!(c.leave_preview().is_some());
        assert!(matches!(c.step(&regs, -1)?, Step::Select { .. }));
        assert!(matches!(c.step(&regs, 99)?, Step::Run(_)));
        assert_eq!(c.step(&regs, -1)?, Step::Finished);
        Ok(())
    }
}
