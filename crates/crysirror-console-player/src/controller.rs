// SPDX-License-Identifier: MPL-2.0
//! Publish the physical device independently of keyboard navigation aliases.
use crysirror_core::service::{
    ControllerAxis as A, ControllerButton as B, ControllerInputSample as Sample,
};

fn buttons(pad: &mut Sample, held: u64, faces: [B; 4]) {
    let [a, b, x, y] = faces;
    for (index, button) in [
        a,
        b,
        x,
        y,
        B::LeftStick,
        B::RightStick,
        B::LeftShoulder,
        B::RightShoulder,
        B::LeftTrigger,
        B::RightTrigger,
        B::Start,
        B::Select,
        B::DpadLeft,
        B::DpadUp,
        B::DpadRight,
        B::DpadDown,
    ]
    .into_iter()
    .enumerate()
    {
        pad.buttons[button as usize] = f32::from(held & (1 << index) != 0);
    }
    pad.axes[A::LeftTrigger as usize] = pad.buttons[B::LeftTrigger as usize];
    pad.axes[A::RightTrigger as usize] = pad.buttons[B::RightTrigger as usize];
}

#[cfg(any(target_os = "horizon", test))]
pub(crate) fn switch(connected: bool, held: u64, sticks: [i32; 4]) -> Option<Sample> {
    let mut pad = crate::switch_pad::sample(connected, held, sticks)?;
    buttons(&mut pad, held, [B::East, B::South, B::North, B::West]);
    Some(pad)
}

#[cfg(any(target_os = "vita", test))]
pub(crate) fn vita((held, sticks): (u64, [u8; 4])) -> Sample {
    let mut pad = Sample::default();
    buttons(&mut pad, held, [B::South, B::East, B::West, B::North]);
    for (i, v) in sticks.into_iter().enumerate() {
        // Both adjacent midpoint codes are neutral. Vita stick Y increases down.
        let centered = if v < 128 {
            i16::from(v) - 127
        } else {
            i16::from(v) - 128
        };
        pad.axes[i] = f32::from(centered) / if i % 2 == 0 { 127. } else { -127. };
    }
    pad
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn physical_controls_do_not_duplicate_virtual_directions() {
        let s = switch(
            true,
            1 | 8 | (1 << 8) | (1 << 10) | (1 << 16),
            [-32767, 32767, 0, 0],
        )
        .unwrap();
        for b in [B::East, B::West, B::LeftTrigger, B::Start] {
            assert_eq!(s.buttons[b as usize], 1.);
        }
        assert_eq!(s.buttons[B::DpadLeft as usize], 0.);
        assert_eq!(&s.axes[..6], &[-1., 1., 0., 0., 1., 0.]);
        assert!(switch(false, 1, [0; 4]).is_none());
    }
    #[test]
    fn vita_buttons_and_dual_sticks() {
        let s = vita((1 | (1 << 11) | (1 << 15), [127, 128, 255, 0]));
        for b in [B::South, B::Select, B::DpadDown] {
            assert_eq!(s.buttons[b as usize], 1.);
        }
        assert_eq!(&s.axes[..4], &[0., 0., 1., 1.]);
        assert_eq!(
            &vita((0, [0, 255, 128, 127])).axes[..4],
            &[-1., -1., 0., 0.]
        );
    }
}
