// SPDX-License-Identifier: MPL-2.0
//! 0x276BC0 and 0x276C30. LUCA uses arithmetic right shifts in both
//! the twist and output steps, unlike the unsigned MT19937 profiles.
pub(crate) struct Random {
    state: [u32; 624],
    cursor: usize,
}

impl Random {
    pub(crate) fn new(seed: u32) -> Self {
        let mut state = [seed; 624];
        for i in 1..624 {
            state[i] = state[i - 1].wrapping_mul(69069);
        }
        Self { state, cursor: 624 }
    }

    pub(crate) fn next(&mut self) -> u32 {
        if self.cursor == 624 {
            for i in 0..624 {
                let merged =
                    (self.state[i] & 0x80000000) | (self.state[(i + 1) % 624] & 0x7fffffff);
                self.state[i] = self.state[(i + 397) % 624]
                    ^ ((merged as i32) >> 1) as u32
                    ^ if merged & 1 != 0 { 0x9908b0df } else { 0 };
            }
            self.cursor = 0;
        }
        let mut x = self.state[self.cursor];
        self.cursor += 1;
        x ^= ((x as i32) >> 11) as u32;
        x ^= (x << 7) & 0x9d2c5680;
        x ^= (x << 15) & 0xefc60000;
        (x ^ ((x as i32) >> 18) as u32) & 0x7fffffff
    }
}
