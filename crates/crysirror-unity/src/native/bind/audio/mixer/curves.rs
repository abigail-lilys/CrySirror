// SPDX-License-Identifier: MPL-2.0
//! Per-parameter AudioMixer snapshot interpolation. Windows x64 2021.3.33f1
//! UnityPlayer RVA 9d2740 and Linux 6000.7.0f1 1e166be/1e16ac0 use the same
//! seven modes. The weighted target path is separate and always linear.
use super::{Fields, R, host, words};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Curve {
    #[default]
    Linear,
    Smooth,
    Square,
    Root,
    Start,
    End,
    Attenuation,
}

pub(super) fn read(row: &Fields, count: usize) -> R<Vec<Curve>> {
    let types = words(row, "transitionTypes")?;
    let indices = words(row, "transitionIndices")?;
    if types.len() != indices.len() {
        return Err(host("mixer transition index and type counts differ"));
    }
    if types.is_empty() {
        return Ok(Vec::new());
    }
    // Overrides are applied in file order. For repeated indices the last wins.
    let mut curves = vec![Curve::Linear; count];
    for (index, kind) in indices.into_iter().zip(types) {
        let slot = curves
            .get_mut(index as usize)
            .ok_or_else(|| host("mixer transition index outside snapshot"))?;
        *slot = match kind {
            0 => Curve::Linear,
            1 => Curve::Smooth,
            2 => Curve::Square,
            3 => Curve::Root,
            4 => Curve::Start,
            5 => Curve::End,
            6 => Curve::Attenuation,
            _ => return Err(host("unknown mixer transition type")),
        };
    }
    Ok(curves)
}

// The player interpolates attenuation in linear amplitude. Preserve the
// single-precision log2/exp2 polynomials, including the zero-weight floor,
// since using powf/log10 changes the values scripts read through GetFloat.
fn log2(x: f32) -> f32 {
    let bits = x.to_bits();
    let exponent = (bits >> 23) as f32 - 127.;
    let m = f32::from_bits((bits & 0x007f_ffff) | 0x3f80_0000) - 1.;
    let first = exponent + m * 1.4379071;
    first + (m * m) * (m * 0.19438113 - 0.6322882)
}

fn weighted_gain(db: f32, weight: f32) -> f32 {
    let x = (log2(weight) + db * 0.1660964).max(-127.);
    let whole = x.floor();
    let frac = x - whole;
    let base = f32::from_bits(((whole as i32 + 127) as u32) << 23);
    base * ((1. + frac * 0.6822701) + (frac * frac) * 0.31772992)
}

impl Curve {
    pub(super) fn at(self, from: f32, to: f32, t: f32) -> f32 {
        if from == to {
            return to;
        }
        let w = match self {
            Self::Linear => t,
            Self::Smooth => (3. * t) * t - ((t + t) * t) * t,
            Self::Square => t * t,
            Self::Root => t.sqrt(),
            Self::Start => return if t > 1e-9 { to } else { from },
            Self::End => return if t >= 1. { to } else { from },
            Self::Attenuation => {
                return log2(weighted_gain(to, t) + weighted_gain(from, 1. - t)) * 6.0206003;
            }
        };
        from + (to - from) * w
    }
}

#[test]
#[cfg(feature = "il2cpp-guest")]
#[ignore = "requires installed Windows 2021.3.33f1 x64 UnityPlayer.dll"]
fn original_guest_snapshot_curves() -> anyhow::Result<()> {
    use crysirror_guest_x64::{Files, Machine, Stat};
    use std::{fs, sync::Arc};
    struct Empty;
    impl Files for Empty {
        fn read(&self, _: &str) -> Option<Arc<Vec<u8>>> {
            None
        }
        fn stat(&self, _: &str) -> Option<Stat> {
            None
        }
    }
    let player = fs::read(std::env::var("UNITY_MIXER_PLAYER")?)?;
    let mut vm = Machine::new(Box::new(Empty), false)?;
    // Map just the snapshot routines, their branch tables and constants
    // into guest memory. No player initialization or host library loading.
    let base = 0x180000000;
    for (rva, size, delta) in [
        (0x9b7000, 0x1000, 0xc00),
        (0x31d000, 0x1000, 0xc00),
        (0x9d2000, 0x2000, 0xc00),
        (0x16e4000, 0x2000, 0x1600),
        (0x173c000, 0x1000, 0x1600),
        (0x17e5000, 0x1000, 0x1600),
        (0x17ed000, 0x1000, 0x1600),
    ] {
        let p = base + rva as u64;
        vm.map(p, size as u64)?;
        vm.write(
            p,
            player
                .get(rva - delta..rva - delta + size)
                .ok_or_else(|| anyhow::anyhow!("truncated player"))?,
        )?;
    }
    for (i, target) in [
        0x9d2d17, 0x9d2d35, 0x9d2d9d, 0x9d2dbf, 0x9d2e0c, 0x9d2e27, 0x9d2e4a,
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            vm.r32(base + 0x9d3074 + i as u64 * 4)?,
            target,
            "unknown player build"
        );
    }
    vm.executable(base + 0x9d2000, 0x2000)?;
    vm.executable(base + 0x9b7000, 0x1000)?;
    vm.executable(base + 0x31d000, 0x1000)?;
    vm.start()?;
    // Invoke the player's post-load fixup with null start PPtr. Check
    // independently that it leaves the status byte at +64 untouched.
    let mixer = vm.alloc(512)?;
    let list = mixer + 256;
    for (n, first, second) in [(0, 1, 9), (1, 23, 0), (2, 0, 1), (2, 72, 34), (2, 34, 72)] {
        vm.write(mixer, &[0; 512])?;
        vm.w32(mixer + 0x64, 0xab)?;
        vm.w64(mixer + 0x40, list)?;
        vm.w64(mixer + 0x50, n)?;
        vm.w32(list, first)?;
        vm.w32(list + 4, second)?;
        vm.call(base + 0x9b71a0, &[mixer])?;
        assert_eq!(vm.r32(mixer + 0x60)?, if n == 0 { 0 } else { first });
        assert_eq!(vm.r32(mixer + 0x64)?, 0xab);
    }
    let c = vm.alloc(0x300)?;
    let state = vm.alloc(0x100)?;
    vm.write(c, &[0; 0x300])?;
    vm.write(state, &[0; 0x100])?;
    let row = c + 0x80;
    vm.w64(c + 0x40, row - (c + 0x40))?;
    vm.w64(row + 8, c + 0x100 - (row + 8))?;
    vm.w32(row + 0x14, 7)?;
    vm.w64(row + 0x18, c + 0x140 - (row + 0x18))?;
    vm.w64(row + 0x20, c + 0x180 - (row + 0x20))?;
    vm.w64(state, 7)?;
    vm.w64(state + 8, c + 0x1c0)?;
    vm.w64(state + 0x10, c + 0x200)?;
    let modes = [
        Curve::Linear,
        Curve::Smooth,
        Curve::Square,
        Curve::Root,
        Curve::Start,
        Curve::End,
        Curve::Attenuation,
    ];
    for i in 0..7u64 {
        vm.w32(c + 0x140 + i * 4, i as u32)?;
        vm.w32(c + 0x180 + i * 4, i as u32)?;
    }
    for (from, to) in [
        (-80.0f32, 0.0f32),
        (0., -24.),
        (-3., -3.),
        (-50., 8.),
        (1., 2.),
    ] {
        for i in 0..7u64 {
            vm.w32(c + 0x1c0 + i * 4, from.to_bits())?;
            vm.w32(c + 0x100 + i * 4, to.to_bits())?;
        }
        for t in [
            0f32, 1e-10, 1e-9, 1e-8, 0.125, 0.25, 0.49, 0.5, 0.75, 0.9999, 1.,
        ] {
            vm.w32(state + 0x40, t.to_bits())?;
            vm.call(base + 0x9d2740, &[c, state])?;
            for (i, mode) in modes.iter().enumerate() {
                let actual = mode.at(from, to, t);
                let original = f32::from_bits(vm.r32(c + 0x200 + i as u64 * 4)?);
                assert_eq!(
                    actual.to_bits(),
                    original.to_bits(),
                    "{mode:?} {from} to {to} t={t}: {actual} vs original {original}"
                );
            }
        }
    }
    Ok(())
}
