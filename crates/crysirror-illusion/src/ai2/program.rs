// SPDX-License-Identifier: MPL-2.0
//! AI2 (2004-10-22), actor sequence builder at 0x485320.
use anyhow::{Context, Result, bail, ensure};
use std::sync::Arc;

#[derive(Clone, Copy, Default)]
pub struct Selection {
    /// +0x437c survives selectors which leave the timeout alone.
    pub previous_timeout: f32,
    /// Next native rand() result, consumed only by selector 92.
    pub random: Option<u16>,
    /// Selector 42 restores a count, the first slot and a timeout.
    pub saved: Option<(usize, u32, f32)>,
}

/// A native plan. Building a plan does not imply all its actions can execute.
#[derive(Clone, Debug)]
pub struct Program {
    selector: Option<u32>,
    slots: Arc<[u32]>,
    timeout: f32,
}

impl Program {
    /// Decoded, active slots. Never executes untrusted addresses or file bytes.
    pub fn new(slots: &[u32], timeout: f32) -> Result<Self> {
        ensure!((1..=256).contains(&slots.len()), "invalid AI2 slot count");
        ensure!(slots.iter().all(|&op| op <= 155), "invalid AI2 action ID");
        ensure!(timeout.is_finite() && timeout >= 0., "invalid AI2 timeout");
        Ok(Self {
            selector: None,
            slots: slots.into(),
            timeout,
        })
    }

    pub fn select(id: u32, input: Selection) -> Result<Self> {
        // 0x485320 clears 0x400 bytes before filling this array. Selector 5
        // writes three IDs but sets count=4. Selector 45 writes six but uses five.
        let mut dynamic = [0; 256];
        let (slots, seconds): (&[u32], f32) = match id {
            1 | 78 => (&[9, 23, 24], 3.),
            5 => (&[141, 142, 143, 0], input.previous_timeout),
            6 => (&[7, 5, 1], 3.),
            7 => (&[0, 1], 8.),
            11 => (&[1], 2.),
            17 => (&[29], 0.),
            18 => (&[0, 36, 0, 115, 37, 0, 36, 38], 20.),
            19 => (&[44, 114, 42], 10.5),
            21 => (&[94, 96, 99], 2.),
            22 => (&[90, 91, 92], 10.),
            23 | 41 => (&[0, 32, 33], 20.),
            24 | 25 => (&[44, 45, 114, 42], 10.),
            26 => (&[46], 10.),
            27 => (
                &[
                    47, 48, 49, 50, 47, 48, 49, 50, 47, 48, 49, 50, 51, 52, 49, 50, 54,
                ],
                6.,
            ),
            30 => (&[58], 10.),
            31 => (&[63, 66], 10.),
            32 | 33 | 35 => (&[64], 10.),
            34 | 75 => (&[5], 4.),
            36 => (&[66], 6.),
            37 | 39 | 40 => (&[60], 6.),
            38 => (&[61], 6.),
            42 => {
                if let Some((count, first, timeout)) = input.saved {
                    ensure!((1..=256).contains(&count), "invalid AI2 saved count");
                    dynamic[0] = first;
                    (&dynamic[..count], timeout)
                } else {
                    (&[70], 0.)
                }
            }
            44 => (&[83], 0.),
            45 => (&[106, 107, 108, 109, 110], 10.),
            46 => (&[85], 0.),
            47 => (&[86, 87, 88], 10.),
            52 => (&[0, 1], 10.),
            55 => (&[94, 97], 4.),
            56 => (&[94, 114, 35], 14.),
            57 => (&[94, 97], 8.),
            61 => (&[128, 129, 130], 5.),
            77 => (&[67], 2.),
            81 => (&[101], 4.),
            82 => (&[102, 126, 127], 6.),
            87 => (&[116], 6.),
            88 => (&[94, 114, 117, 118], 8.),
            89 => (&[119, 120, 121, 125, 23], 5.),
            90 => (&[122, 123, 124, 125, 23], 5.),
            91 => (&[131, 132, 133, 134], 8.),
            92 => {
                let n = usize::from(
                    input
                        .random
                        .context("AI2 selector 92 needs a random sample")?
                        % 4,
                ) + 1;
                dynamic[..n].fill(151);
                dynamic[n] = 152;
                (&dynamic[..=n], input.previous_timeout)
            }
            93 => (&[153, 154], input.previous_timeout),
            94 => (&[155], 10.),
            _ => bail!("AI2 selector {id} has no sequence builder"),
        };
        let mut program = Self::new(slots, seconds)?;
        program.selector = Some(id);
        Ok(program)
    }
    pub fn selector(&self) -> Option<u32> {
        self.selector
    }
    pub fn slots(&self) -> &[u32] {
        &self.slots
    }
    pub fn timeout(&self) -> f32 {
        self.timeout
    }
}

impl Program {
    // Map 4 splices its three extra slots either before the return walk
    // or after the return transition. Only mutate this actor's copy.
    pub(super) fn insert_detour(&mut self, at: usize, first: u32) -> Result<()> {
        ensure!(
            self.selector == Some(18) && self.slots.len() == 8 && matches!(at, 5 | 7),
            "invalid AI2 map 4 insertion"
        );
        let mut slots = self.slots.to_vec();
        slots.splice(at..at, [first, first + 1, first + 2]);
        self.slots = slots.into();
        Ok(())
    }
}

impl Program {
    pub(super) fn append(&mut self, tail: &[u32]) -> Result<()> {
        ensure!(
            self.slots.len() + tail.len() <= 256,
            "AI2 dynamic slot overflow"
        );
        let mut slots = self.slots.to_vec();
        slots.extend_from_slice(tail);
        self.slots = slots.into();
        Ok(())
    }
}
