// SPDX-License-Identifier: MPL-2.0
//! SVRAC Image and Sound 1. The optional guest is supplied by the owner of the image.
//! Only the scalar table generator and scalar codec routines are interpreted. The
//! guest cannot address host pointers, files, devices, PE imports or DLLs.
use anyhow::{Context, Result, bail, ensure};
use crysirror_x86::{Bus, Cpu, EAX, ESP, Stop};
use std::collections::BTreeMap;
const CODE: u32 = 0x44a000;
const TABLES_DONE: u32 = 0x44a29a;
const IMAGE: u32 = 0x473650;
const INPUT: u32 = 0x500000;
const STACK: u32 = 0x800000;
const OUTPUT: u32 = 0x800000;
const HEAP: u32 = 0xc00000;
const LIMIT: usize = 0x1800000;
const RETURN: u32 = u32::MAX;

/// The offsets below apply to the original i386 EGLD1 build only.
pub fn supported(loader: &[u8]) -> bool {
    loader.len() == 703488 && crc32fast::hash(loader) == 0x1ef6b95a
}
struct Memory(Vec<u8>);
impl Bus for Memory {
    fn read(&mut self, address: u32, dst: &mut [u8]) -> Result<(), ()> {
        let i = address.checked_sub(CODE).ok_or(())? as usize;
        dst.copy_from_slice(self.0.get(i..).and_then(|s| s.get(..dst.len())).ok_or(())?);
        Ok(())
    }
    fn write(&mut self, address: u32, src: &[u8]) -> Result<(), ()> {
        if address < 0x4a0000
            || (address < 0x780000 && address as usize + src.len() > INPUT as usize)
        {
            return Err(());
        }
        let i = (address - CODE) as usize;
        self.0
            .get_mut(i..)
            .and_then(|s| s.get_mut(..src.len()))
            .ok_or(())?
            .copy_from_slice(src);
        Ok(())
    }
}
fn start(mem: &mut Memory, entry: u32, args: &[u32]) -> Result<Cpu> {
    let mut cpu = Cpu::default();
    cpu.regs[ESP] = STACK;
    cpu.eip = entry;
    for &a in args.iter().rev().chain([&RETURN]) {
        cpu.push(mem, a)
            .map_err(|_| anyhow::anyhow!("SVRAC stack"))?;
    }
    Ok(cpu)
}
fn pop(cpu: &mut Cpu, mem: &mut Memory) -> Result<u32> {
    cpu.pop(mem)
        .map_err(|_| anyhow::anyhow!("SVRAC stack underflow"))
}
fn run(mem: &mut Memory, entry: u32, args: &[u32], check: &dyn Fn() -> Result<()>) -> Result<u32> {
    let mut cpu = start(mem, entry, args)?;
    let mut next = HEAP;
    let mut sizes = BTreeMap::new();
    for _ in 0..100_000 {
        check()?;
        ensure!(cpu.instructions < 400_000_000, "SVRAC instruction limit");
        let f = match cpu.run(mem, 250_000, &|p| !(CODE..0x483075).contains(&p)) {
            Stop::Trap(RETURN) => return Ok(cpu.regs[EAX]),
            Stop::Budget => continue,
            Stop::Trap(f) => f,
            Stop::Fault(f) => bail!("SVRAC guest fault at {:#x}", f.eip),
        };
        // EGLD1 allocator thunks. All allocations belong to this single frame.
        cpu.eip = pop(&mut cpu, mem)?;
        let n = match f {
            0x422c76 => 2,
            0x422c7c => 1,
            0x422c82 => 0,
            0x422c88 | 0x422c8e => 3,
            0x422c9a => 4,
            _ => bail!("unknown SVRAC guest call {f:#x}"),
        };
        let mut a = [0; 4];
        for arg in &mut a[..n] {
            *arg = pop(&mut cpu, mem)?;
        }
        cpu.regs[EAX] = match f {
            0x422c76 | 0x422c8e | 0x422c9a => {
                let size = a[n - 1];
                let p = next;
                ensure!(size <= LIMIT as u32 - next, "SVRAC scratch limit");
                next += (size + 15) & !15;
                if n == 4 {
                    let old = a[2];
                    let len = sizes.remove(&old).context("SVRAC unknown allocation")?;
                    let i = (old - CODE) as usize;
                    mem.0
                        .copy_within(i..i + size.min(len) as usize, (p - CODE) as usize);
                }
                sizes.insert(p, size);
                p
            }
            0x422c82 => 1,
            _ => {
                sizes.remove(&a[n - 1]);
                u32::from(n == 3)
            }
        };
    }
    bail!("SVRAC call limit")
}

fn initialize(loader: &[u8], src: &[u8]) -> Result<Memory> {
    let mut mem = Memory(vec![0; LIMIT - CODE as usize]);
    for (addr, offset, size) in [
        (CODE, 0x48600, 0x39200),
        (0x4a0000, 0x96e00, 0xe800),
        (0x4af000, 0xa5600, 512),
        (INPUT, 0, src.len()),
    ] {
        let i = (addr - CODE) as usize;
        let data = if addr == INPUT { src } else { loader };
        mem.0[i..i + size].copy_from_slice(&data[offset..offset + size]);
    }
    let mut cpu = start(&mut mem, CODE, &[0x10100])?;
    // The rest of the initializer installs an OS exception handler and
    // probes hardware. Keep the preselected scalar transform table.
    ensure!(
        cpu.run(&mut mem, 500_000, &|p| !(CODE..TABLES_DONE).contains(&p))
            == Stop::Trap(TABLES_DONE),
        "SVRAC table initialization failed"
    );
    Ok(mem)
}
fn expand(
    mem: &mut Memory,
    offset: usize,
    out: u32,
    length: u32,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    const CTX: u32 = 0x780000;
    mem.0[(HEAP - CODE) as usize..].fill(0);
    let handle = run(
        mem,
        0x4758d0,
        &[CTX, 32, INPUT + offset as u32, 3, u32::MAX, 0],
        check,
    )?;
    ensure!(
        (HEAP..LIMIT as u32).contains(&handle),
        "SVRAC plane initialization"
    );
    let count = run(mem, 0x475f60, &[handle, CTX, out, length], check)?;
    ensure!(
        count == length,
        "SVRAC plane length {count}, expected {length}"
    );
    Ok(())
}

/// Decode mono SVRAC Sound-1 blocks. Keep the inverse transform history
/// across blocks of one stream, never across different clips.
pub fn decode_sound(
    loader: &[u8],
    src: &[u8],
    check: &dyn Fn() -> Result<()>,
) -> Result<(u32, Vec<[f32; 2]>)> {
    check()?;
    ensure!(
        supported(loader)
            && (156..=0x200000).contains(&src.len())
            && &src[16..30] == b"SVRAC-Sound-1\0"
            && &src[64..72] == b"SoundInf"
            && &src[124..132] == b"SoundStm",
        "unsupported SVRAC voice"
    );
    let word = |i: usize| u32::from_le_bytes(src[i..i + 4].try_into().unwrap());
    ensure!(
        word(72) == 44
            && word(76) == 0
            && word(80) == 256
            && word(84) == 32
            && word(88) == 1
            && (8000..=48000).contains(&word(92))
            && word(96) == 128
            && word(100) == 9
            && word(120) == 0
            && word(132) as usize == src.len() - 140
            && word(136) == 0,
        "invalid SVRAC SoundInf"
    );
    let blocks = word(104) as usize;
    ensure!((1..=4096).contains(&blocks), "invalid voice length");
    let mut mem = initialize(loader, src)?;
    const STATE: u32 = 0x780000;
    const INFO: u32 = 0x782000;
    mem.0[(INFO - CODE) as usize..][..44].copy_from_slice(&src[80..124]);
    run(&mut mem, 0x4766c0, &[INFO, STATE], check)?;
    let mut frames = Vec::with_capacity(blocks * 512);
    let mut offset = 140;
    while offset < src.len() {
        check()?;
        ensure!(src.len() - offset >= 16, "truncated SVRAC block");
        let n = word(offset) as usize;
        let count = word(offset + 4) as usize;
        ensure!(
            (12..=src.len() - offset - 4).contains(&n)
                && (1..=128).contains(&count)
                && frames.len() / 512 + count <= blocks,
            "invalid SVRAC block"
        );
        let len = run(
            &mut mem,
            0x476ff0,
            &[
                INFO,
                STATE,
                OUTPUT,
                INPUT + offset as u32,
                0x10000,
                0x900000,
                0,
            ],
            check,
        )?;
        ensure!(
            len as usize == count * 512,
            "SVRAC decoded {len} samples, expected {}",
            count * 512
        );
        for sample in mem.0[(OUTPUT - CODE) as usize..][..2 * len as usize].chunks_exact(2) {
            frames.push([i16::from_le_bytes([sample[0], sample[1]]) as f32 / 32768.; 2]);
        }
        offset += n + 4;
    }
    ensure!(frames.len() == blocks * 512, "short SVRAC stream");
    Ok((word(92), frames))
}

/// Decode a packed Image-24 or indexed Image-08 chunk to top-down RGBA using a caller-owned
/// EGLD1 image. Poll cancellation between interpreter slices.
pub fn decode(
    loader: &[u8],
    src: &[u8],
    check: &dyn Fn() -> Result<()>,
) -> Result<([u32; 2], Vec<u8>)> {
    check()?;
    ensure!(supported(loader), "unsupported EGLD1 codec revision");
    ensure!(
        (164..=0x200000).contains(&src.len())
            && &src[16..30] == b"SVRAC-Image-1\0"
            && &src[64..72] == b"ImageInf"
            && matches!(&src[132..140], b"Image-24" | b"Palette8"),
        "expected SVRAC-Image-1"
    );
    let word = |i: usize| u32::from_le_bytes(src[i..i + 4].try_into().unwrap());
    let indexed = &src[132..140] == b"Palette8";
    let (w, h) = (word(88), word(92));
    ensure!(
        word(72) == 52
            && word(76) == 0
            && word(144) == 0
            && (16..=src.len() - 148).contains(&(word(140) as usize))
            && word(80) == 256
            && word(84) == 32
            && word(96) == if indexed { 8 } else { 24 }
            && matches!(word(100), 0x101010 | 0x100404)
            && (3..=5).contains(&word(104)),
        "invalid SVRAC image info or length"
    );
    ensure!(
        (1..=2048).contains(&w) && (1..=2048).contains(&h) && w * h <= 1024 * 1024,
        "invalid SVRAC dimensions"
    );
    let bpp = if indexed { 1 } else { 3 };
    let pitch = (bpp * w + 3) & !3;
    let mut mem = initialize(loader, src)?;
    if indexed {
        ensure!(
            word(140) == 1024
                && src.len() >= 1204
                && &src[1172..1180] == b"Image-08"
                && word(1184) == 0
                && (16..=src.len() - 1188).contains(&(word(1180) as usize)),
            "invalid SVRAC indexed stream"
        );
        expand(&mut mem, 1188, OUTPUT, pitch * h, check)?;
    } else {
        let result = run(
            &mut mem,
            IMAGE,
            &[INPUT + 80, OUTPUT, 24, pitch, INPUT + 148, 0, 0, 0xc000, 0],
            check,
        )?;
        ensure!(result == 0, "SVRAC decoder error {result}");
    }
    let tail = if indexed {
        1188 + word(1180) as usize
    } else {
        148 + word(140) as usize
    };
    let mono = src.get(tail..tail + 8) == Some(b"Alpha-01");
    let alpha_pitch = if mono {
        w.div_ceil(32) * 4
    } else {
        w.next_multiple_of(4)
    };

    if tail < src.len() {
        ensure!(
            src.len() - tail >= 32
                && (mono || &src[tail..tail + 8] == b"Alpha-08")
                && word(tail + 12) == 0
                && word(tail + 8) as usize == src.len() - tail - 16,
            "unsupported SVRAC alpha chunk"
        );
        // The mask is a separate byte stream with DWORD-aligned scan lines.
        expand(&mut mem, tail + 16, 0xb00000, alpha_pitch * h, check)?;
    }

    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    let start = (OUTPUT - CODE) as usize;
    for (y, row) in mem.0[start..start + (pitch * h) as usize]
        .chunks_exact(pitch as usize)
        .enumerate()
        .rev()
    {
        for (x, pixel) in row[..(w * bpp) as usize]
            .chunks_exact(bpp as usize)
            .enumerate()
        {
            let a = if tail == src.len() {
                255
            } else {
                let row = (0xb00000 - CODE) as usize + y * alpha_pitch as usize;
                if mono {
                    if mem.0[row + x / 8] & (0x80 >> (x % 8)) != 0 {
                        255
                    } else {
                        0
                    }
                } else {
                    mem.0[row + x]
                }
            };
            let pixel = if indexed {
                &src[148 + 4 * pixel[0] as usize..]
            } else {
                pixel
            };
            rgba.extend([pixel[2], pixel[1], pixel[0], a]);
        }
    }
    Ok(([w, h], rgba))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires owner-supplied EGLD1 codec and media"]
    fn local_svrac() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("GDS_SAMPLE")?);
        let loader = std::fs::read(root.join("Egld1.exe"))?;
        let data = std::fs::read(root.join("graphics/chips/plate00.svc"))?;
        let (size, rgba) = decode(&loader, &data, &|| Ok(()))?;
        assert_eq!(size, [147, 64]);
        assert!(rgba.chunks_exact(4).any(|p| p[3] > 0));
        let voice = std::fs::read(root.join("wavs/voice/isi0001.svc"))?;
        let (rate, frames) = decode_sound(&loader, &voice, &|| Ok(()))?;
        assert_eq!(rate, 22050);
        assert!(frames.iter().any(|f| f[0].abs() > 0.001));
        Ok(())
    }
}
