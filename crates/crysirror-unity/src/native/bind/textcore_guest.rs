// SPDX-License-Identifier: MPL-2.0
//! Linux x64 player mapping and runtime services for original TextCore tests.
use crysirror_guest_x64::{Files, Machine, Out, Stat};
use std::sync::Arc;
struct Empty;
impl Files for Empty {
    fn read(&self, _: &str) -> Option<Arc<Vec<u8>>> {
        None
    }
    fn stat(&self, _: &str) -> Option<Stat> {
        None
    }
}
pub(super) fn player_image() -> Result<(Machine, u64), Box<dyn std::error::Error>> {
    let mut m = Machine::new(Box::new(Empty), false)?;
    let base = 0x100000000;
    let player = std::fs::read(std::env::var("UNITY_TEXT_LINUX")?)?;

    assert!(player.starts_with(b"\x7fELF") && player.len() >= 0x3123be8);
    m.map(0, 4096)?;
    m.map(base, 0x3280000)?;
    m.write(base, &player[..0x809130])?;
    m.write(base + 0x80a130, &player[0x809130..0x3064880])?;
    m.write(base + 0x3066880, &player[0x3064880..0x3103bb8])?;
    m.write(base + 0x3106bb8, &player[0x3103bb8..0x3123be8])?;
    for row in player[0x3d38..0x1ae440].chunks_exact(24) {
        let get = |i: usize| u64::from_le_bytes(row[i..i + 8].try_into().unwrap());
        if get(8) == 8 {
            m.w64(base + get(0), base + get(16))?;
        }
    }
    for off in [0x30641d0, 0x3064850] {
        m.write(
            base + off,
            &[0x48, 0x89, 0xf8, 0x48, 0x89, 0xd1, 0xf3, 0xa4, 0xc3],
        )?;
    }
    m.write(
        base + 0x30641f0,
        &[0x57, 0x89, 0xf0, 0x48, 0x89, 0xd1, 0xf3, 0xaa, 0x58, 0xc3],
    )?;
    m.write(base + 0x3016f80, &[0xb0, 1, 0xc3])?;
    for off in [0x30641b0, 0x3064660, 0x3064670] {
        m.write(base + off, &[0x31, 0xc0, 0xc3])?;
    }
    let sizes = Arc::new(std::sync::Mutex::new(
        std::collections::BTreeMap::<u64, u64>::new(),
    ));
    for (off, reg) in [(0x301b5e0, 6usize), (0x301c290, 2usize)] {
        let allocs = sizes.clone();
        let h = m.provide(
            &format!("alloc{off}"),
            Arc::new(move |m| {
                let n = m.reg(reg);
                assert!(n < 0x100000, "alloc {n:x}");
                let ptr = m.alloc(n.max(24))?;
                let mut sizes = allocs.lock().unwrap();
                if reg == 2 {
                    let old = m.reg(6);
                    if old != 0 && old != 0xffffffff {
                        let l = sizes.get(&old).expect("known");
                        let buf = m.read(old, n.min(*l) as usize)?;
                        m.write(ptr, &buf)?;
                    }
                }
                sizes.insert(ptr, n);
                Ok(Out::Ret(ptr))
            }),
        );
        let mut jmp = vec![0x48, 0xb8];
        jmp.extend(h.to_le_bytes());
        jmp.extend([0xff, 0xe0]);
        m.write(base + off, &jmp)?;
    }
    let mut tls = vec![0x48, 0xb8];
    tls.extend((base + 0x3270000u64).to_le_bytes());
    tls.push(0xc3);
    m.write(base + 0x30655d0, &tls)?;
    m.write(base + 0x3065530, &[0x31, 0xc0, 0xc3])?;
    m.write(
        base + 0x3064140,
        &[
            0x31, 0xc0, 0x48, 0xc7, 0xc1, 255, 255, 255, 255, 0xf2, 0xae, 0x48, 0xf7, 0xd1, 0x48,
            0x8d, 0x41, 0xff, 0xc3,
        ],
    )?;
    m.executable(base + 0x80a000, 0x285c000)?;
    Ok((m, base))
}
