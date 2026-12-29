// SPDX-License-Identifier: MPL-2.0
//! Build a compact GM fallback for all targets. Every waveform is synthesized
//! here. No recordings, platform MIDI services or external tools are required.
use std::{env, f64::consts::TAU, fs, path::PathBuf};

fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend(tag);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    if data.len() % 2 != 0 {
        out.push(0);
    }
}
fn name(out: &mut Vec<u8>, text: &str) {
    let mut field = [0; 20];
    field[..text.len()].copy_from_slice(text.as_bytes());
    out.extend(field);
}
fn words(out: &mut Vec<u8>, values: &[u16]) {
    out.extend(values.iter().flat_map(|x| x.to_le_bytes()));
}

// Eight periods at A3. Each GM family has a harmonic profile and each
// instrument its own brightness and harmonic emphasis.
fn tone(program: u16) -> Vec<i16> {
    let family = program / 8;
    let variant = f64::from(program % 8);
    let mut wave = [0.; 1024];
    for harmonic in 1..=20 {
        let h = f64::from(harmonic);
        let odd = harmonic % 2 != 0;
        let strength = match family {
            0 => h.powf(-1.55), // piano
            1 => {
                if matches!(harmonic, 1 | 3 | 7 | 12) {
                    h.powf(-0.65)
                } else {
                    0.
                }
            }
            2 => {
                if matches!(harmonic, 1 | 2 | 3 | 4 | 6 | 8) {
                    h.powf(-0.85)
                } else {
                    0.
                }
            }
            3 => (h * (0.32 + variant * 0.03)).sin().abs() / h,
            4 => h.powf(-1.9),
            5 | 6 => h.powf(-1.05),
            7 => (-(h - 2.3).abs() * 0.46).exp(),
            8 => {
                if odd {
                    1. / h
                } else {
                    0.16 / h
                }
            }
            9 => h.powf(-2.8),
            10 => {
                if odd || program % 2 == 1 {
                    1. / h
                } else {
                    0.
                }
            }
            11 => h.powf(-1.65),
            12 => {
                if matches!(harmonic, 1 | 2 | 5 | 9 | 13) {
                    h.powf(-0.7)
                } else {
                    0.
                }
            }
            13 => (h * 0.86).sin().abs() / h,
            14 => {
                if matches!(harmonic, 1 | 2 | 5) {
                    1. / h
                } else {
                    0.
                }
            }
            _ => h.powf(-0.6),
        };
        let gain = strength
            * (-(h - 1.) * (0.15 - 0.02 * variant)).exp()
            * if h == 2. + variant { 1.6 } else { 1. };
        for (i, value) in wave.iter_mut().enumerate() {
            *value += gain * (TAU * i as f64 * h / 128.).sin();
        }
    }
    let peak = wave.iter().map(|x| x.abs()).fold(0., f64::max);
    wave.map(|x| (x * 22000. / peak) as i16).to_vec()
}

// One-shot percussion. Mix a swept resonator with filtered deterministic
// noise. Tune decay independently so a closed hat doesn't ring like a crash.
fn drum(key: u16) -> Vec<i16> {
    let (freq, noise, decay): (f64, f64, f64) = match key {
        35 | 36 => (50. + 6. * f64::from(key - 35), 0.05, 0.073),
        38..=40 => (185. + 13. * f64::from(key - 38), 0.72, 0.052),
        41 | 43 | 45 | 47 | 48 | 50 => (85. + 12. * f64::from(key - 41), 0.12, 0.075),
        42 | 44 => (5200., 0.94, 0.018),
        46 | 49 | 51..=53 | 55 | 57 | 59 => (3400. + f64::from(key) * 17., 0.89, 0.17),
        54 | 58 | 69 | 70 | 73 | 74 => (2100., 0.95, 0.041),
        80 | 81 => (3200., 0.12, if key == 81 { 0.16 } else { 0.02 }),
        _ => (300. + f64::from(key % 13) * 61., 0.22, 0.032),
    };
    let mut seed = u32::from(key);
    let mut last = 0.;
    (0..(decay * 6. * 22050.) as usize)
        .map(|i| {
            let t = i as f64 / 22050.;
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let white = f64::from(seed) / f64::from(u32::MAX) * 2. - 1.;
            let high = (white - last) * 0.5;
            last = white;
            let body = (TAU * (freq * t + 1.6 * (1. - (-t * 120.).exp()))).sin();
            let x = (1. - noise) * body + noise * if freq > 2000. { high } else { white };
            (x * 30000. * (-t / decay).exp()) as i16
        })
        .collect()
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let mut sf = b"sfbk".to_vec();
    let mut info = b"INFO".to_vec();
    chunk(&mut info, b"ifil", &[2, 0, 1, 0]);
    chunk(&mut info, b"isng", b"EMU8000\0");
    chunk(&mut info, b"INAM", b"CrySirror GM\0\0");
    chunk(&mut sf, b"LIST", &info);
    let [
        mut phdr,
        mut pbag,
        mut pgen,
        mut inst,
        mut ibag,
        mut igen,
        mut shdr,
        mut pcm,
    ] = std::array::from_fn(|_| Vec::new());
    for i in 0..=128u16 {
        let label = if i == 128 {
            "Standard".into()
        } else {
            format!("Program {i}")
        };
        name(&mut phdr, &label);
        words(&mut phdr, &[i % 128, if i == 128 { 128 } else { 0 }, i]);
        phdr.extend([0; 12]);
        words(&mut pbag, &[i, 0]);
        words(&mut pgen, &[41, i]); // instrument
        name(&mut inst, &label);
        words(&mut inst, &[i]);
    }
    const ZONES: u16 = 128 + 47;
    for i in 0..ZONES {
        words(&mut ibag, &[(igen.len() / 4) as u16, 0]);
        let (samples, rate, root) = if i < 128 {
            // SoundFont volume envelope in timecents and centibels.
            let (attack, decay, sustain, release): (i16, i16, u16, i16) = match i / 8 {
                0 | 3 | 4 | 13 => (-11500, 2700, 960, -3400),
                1 | 14 => (-12000, 1200, 960, -1800),
                5 | 6 => (-5600, 900, 25, -2600),
                11 | 12 => (-3700, 1500, 35, -1000),
                _ => (-8900, 800, 18, -3800),
            };
            words(
                &mut igen,
                &[
                    34,
                    attack as u16,
                    36,
                    decay as u16,
                    37,
                    sustain,
                    38,
                    release as u16,
                    54,
                    1,
                ],
            );
            (tone(i), 28160u32, 57u8)
        } else {
            let key = i - 128 + 35;
            words(&mut igen, &[43, key | (key << 8), 38, 0]); // key range, release
            (drum(key), 22050, key as u8)
        };
        words(&mut igen, &[53, i]); // sample ID must be last
        let start = (pcm.len() / 2) as u32;
        let end = start + samples.len() as u32;
        name(&mut shdr, &format!("Wave {i}"));
        for n in [start, end, start + 128, end - 128, rate] {
            shdr.extend(n.to_le_bytes());
        }
        shdr.extend([root, 0, 0, 0, 1, 0]);
        pcm.extend(samples.into_iter().flat_map(i16::to_le_bytes));
        pcm.extend([0; 92]); // 46 guard samples
    }
    let mut sdta = b"sdta".to_vec();
    chunk(&mut sdta, b"smpl", &pcm);
    chunk(&mut sf, b"LIST", &sdta);
    name(&mut phdr, "EOP");
    words(&mut phdr, &[0, 0, 129]);
    phdr.extend([0; 12]);
    words(&mut pbag, &[129, 0]);
    pgen.extend([0; 4]);
    name(&mut inst, "EOI");
    words(&mut inst, &[ZONES]);
    words(&mut ibag, &[(igen.len() / 4) as u16, 0]);
    igen.extend([0; 4]);
    name(&mut shdr, "EOS");
    shdr.extend([0; 26]);
    let mut pdta = b"pdta".to_vec();
    for (tag, bytes) in [
        (b"phdr", &phdr[..]),
        (b"pbag", &pbag),
        (b"pmod", &[0; 10]),
        (b"pgen", &pgen),
        (b"inst", &inst),
        (b"ibag", &ibag),
        (b"imod", &[0; 10]),
        (b"igen", &igen),
        (b"shdr", &shdr),
    ] {
        chunk(&mut pdta, tag, bytes);
    }
    chunk(&mut sf, b"LIST", &pdta);
    let mut riff = Vec::new();
    chunk(&mut riff, b"RIFF", &sf);
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("gm.sf2"),
        riff,
    )
    .unwrap();
}
