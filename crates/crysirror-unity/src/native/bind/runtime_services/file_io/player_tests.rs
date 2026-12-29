// SPDX-License-Identifier: MPL-2.0
// Compare the original Linux x64 producer, dispatcher and completion rows.
// Only libc file operations use the four-byte in-memory test data.
use crysirror_guest_x64::{Machine, Out};
use std::sync::Arc;

#[test]
#[ignore = "UNITY_TEXT_LINUX Linux 6000.7.0f1 UnityPlayer.so"]
fn linux_player_event_queue_protocol() -> Result<(), Box<dyn std::error::Error>> {
    let (mut m, base) = crate::native::bind::textcore_guest::player_image()?;
    for (offset, service) in [
        (0x3064b70, "snprintf"),
        (0x3064c10, "open64"),
        (0x3064d20, "fstat64"),
        (0x3065170, "pread64"),
        (0x3064430, "close"),
    ] {
        let handler = m.provide(
            &format!("file-test-{service}"),
            Arc::new(move |m| {
                // The guest import stub saves SysV RCX into R10 before SYSCALL.
                let (fd, buf, n, at) = (m.reg(7), m.reg(6), m.reg(2), m.reg(10));
                Ok(Out::Ret(match service {
                    "snprintf" => {
                        assert_eq!(m.cstr(n)?, "%s");
                        let mut bytes = m.cstr(at)?.into_bytes();
                        bytes.push(0);
                        assert_eq!(buf as usize, bytes.len());
                        m.write(fd, &bytes)?;
                        buf - 1
                    }
                    "open64" => {
                        assert_eq!(m.cstr(fd)?, "fixture");
                        7
                    }
                    "fstat64" => {
                        assert_eq!(fd, 7);
                        m.write(buf, &[0; 144])?;
                        m.w32(buf + 24, 0o100644)?;
                        m.w64(buf + 48, 4)?;
                        0
                    }
                    "pread64" => {
                        assert_eq!(fd, 7);
                        let data = b"keep".get(at as usize..).unwrap_or_default();
                        let count = data.len().min(n as usize);
                        m.write(buf, &data[..count])?;
                        count as u64
                    }
                    "close" => {
                        assert_eq!(fd, 7);
                        0
                    }
                    _ => unreachable!(),
                }))
            }),
        );
        let mut branch = vec![0x48, 0xb8];
        branch.extend(handler.to_le_bytes());
        branch.extend([0xff, 0xe0]);
        m.write(base + offset, &branch)?;
    }
    m.start()?;
    let queue = m.alloc(1024)?;
    let file = queue + 8;
    let path = queue + 32;
    let request = queue + 48;
    let dest = queue + 96;
    let row = queue + 128;
    let invoke = |m: &mut Machine, offset: u64, a: &[u64]| {
        for (reg, v) in [7, 6, 2, 1, 8, 9].into_iter().zip(a) {
            m.set(reg, *v);
        }
        m.call(base + offset, &[])
    };
    invoke(&mut m, 0x2c8ae60, &[queue])?;
    m.write(path, b"fixture\0")?;
    m.write(dest, &[0xaa; 16])?;
    invoke(&mut m, 0x2c8b300, &[queue, path, 99, 0, file])?;
    for (offset, cell, tag, priority) in [(2, dest, 33, 0), (0, dest + 8, 44, 1)] {
        m.w64(request, offset)?;
        m.w64(request + 8, cell)?;
        m.w64(request + 16, 5)?;
        invoke(&mut m, 0x2c8b580, &[file, request, 1, tag, priority])?;
    }
    invoke(&mut m, 0x2c8b690, &[file])?;
    invoke(&mut m, 0x2c8b690, &[file])?;
    let dequeue = |m: &mut Machine| invoke(m, 0x2c8afb0, &[queue, row, 6, 0]);
    assert_eq!(dequeue(&mut m)?, 3);
    let drive = |m: &mut Machine, i: u64| -> Result<(), Box<dyn std::error::Error>> {
        let p = row + 72 * i;
        assert_eq!(m.r32(p)?, 1);
        let tag = m.r64(p + 8)?;
        assert_eq!(tag, m.r64(queue)?);
        let callback = m.r64(p + 64)?;
        assert_eq!(callback, base + 0x305bb50);
        m.set(7, tag);
        m.call(callback, &[])?;
        Ok(())
    };
    drive(&mut m, 0)?;
    drive(&mut m, 1)?;
    assert_eq!(m.read(dest, 1)?, [0xaa]);
    assert_eq!(m.read(dest + 8, 5)?, b"keep\xaa");
    drive(&mut m, 2)?;
    assert_eq!(m.read(dest, 3)?, b"ep\xaa");
    assert_eq!(dequeue(&mut m)?, 4);
    for (i, expected) in [(0, (2, 99, 4)), (1, (3, 44, 4)), (2, (3, 33, 2))] {
        let p = row + 72 * i;
        assert_eq!((m.r32(p)?, m.r64(p + 8)?, m.r64(p + 64)?), expected);
        assert_eq!(m.r32(p + 56)?, 0);
    }
    drive(&mut m, 3)?;
    assert_eq!(dequeue(&mut m)?, 1);
    assert_eq!((m.r32(row)?, m.r64(row + 8)?, m.r32(row + 56)?), (4, 99, 0));
    invoke(&mut m, 0x2c8b220, &[queue, 1])?;
    let previous = m.read(row, 6 * 72)?;
    assert_eq!(dequeue(&mut m)?, 6);
    assert_eq!(m.read(row, 6 * 72)?, previous);
    invoke(&mut m, 0x2c8af60, &[queue])?;
    Ok(())
}
