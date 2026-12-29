// SPDX-License-Identifier: MPL-2.0
//! Generated fixtures. No installation or existing user saves required.
use xxhash_rust::xxh64::xxh64;

pub fn info() -> Vec<u8> {
    let mut b = vec![0; 8];
    b.extend(3600u32.to_le_bytes());
    b.extend(3u16.to_le_bytes());
    for s in ["Harmonia", "設定", "", "System", "", "系统", ""] {
        b.extend((s.len() as u16).to_le_bytes());
        b.extend(s.as_bytes());
    }
    b.extend(
        [2024u16, 2, 29, 17, 30, 15, 12, 0]
            .into_iter()
            .flat_map(u16::to_le_bytes),
    );
    let hash = xxh64(&b[14..], 0);
    b[..8].copy_from_slice(&hash.to_le_bytes());
    b
}

pub fn wrap(b: &[u8]) -> Vec<u8> {
    let mut data = b"SAVEDATA\0".to_vec();
    data.extend(xxh64(b, 0).to_le_bytes());
    data.extend(b);
    data
}

pub fn data<'a>(names: impl Iterator<Item = &'a str>) -> Vec<u8> {
    fn field(b: &mut Vec<u8>, n: usize) {
        b.extend((n as u32).to_le_bytes());
        b.resize(b.len() + n, 0);
    }
    let mut b = vec![];
    for n in [0, 2, 0, 0, 0, 250, 125] {
        field(&mut b, n);
    }
    b[8] = 2;
    b[9] = 0xe0;
    b.extend(10u16.to_le_bytes());
    for (i, name) in names.take(10).enumerate() {
        b.extend(name.as_bytes());
        b.push(0);
        let points = [73usize, 1033, 763, 820, 932, 545, 563, 798, 397, 0][i];
        for n in [points.div_ceil(8), 0, 1, 0] {
            field(&mut b, n);
        }
    }
    field(&mut b, 6000);
    b.extend([0xa5; 6000]);
    b.extend([3, 2, 65, 0, 0, 0, 0, 0, 0]);
    field(&mut b, 250);
    b.extend(3u32.to_le_bytes());
    b.extend(b"opaque\0xyz");
    b.extend([0; 8]);
    wrap(&b)
}

pub fn script(code: Vec<u8>) -> anyhow::Result<(Vec<u8>, Vec<u8>)> {
    let mut names: Vec<_> = (0..9).map(|n| format!("test_{n:02}章")).collect();
    names.extend(
        [
            "vars",
            "_build_time",
            "_arflag",
            "strings",
            "_varnum",
            "names",
            "color",
            "_scr_label",
            "_task",
        ]
        .map(String::from),
    );
    let mut row = vec![];
    for (index, points) in [73, 1033, 763, 820, 932, 545, 563, 798, 397, 0]
        .into_iter()
        .enumerate()
    {
        row.extend(
            [
                16u16,
                287,
                0,
                index as u16 + 1,
                points,
                0,
                if index == 9 {
                    3
                } else if index == 8 {
                    2
                } else {
                    1
                },
                0,
            ]
            .into_iter()
            .flat_map(u16::to_le_bytes),
        );
    }
    let mut times = [0; 42];
    times[0] = 3;
    let vars: Vec<_> = [
        0u16, 2, 0, 1, 0, 0, 13, 0, 0, 0, 0, 10, 5, 41, 1, 32, 3, 30, 0, 0, 2000, 1000, 6000, 2000,
    ]
    .into_iter()
    .flat_map(u16::to_le_bytes)
    .collect();
    let pak = crate::common::pak_rows(1, &names, |index| match index {
        0 => &code,
        10 => &times,
        13 => &vars,
        17 => b"task::AllOut\0task::SandStorm\0task::SionaHorrorFlash\0task::CollapseNoise\0task::SoftFilter\0task::EndRoll\0",
        _ => &row,
    }).0.to_vec();
    Ok((pak, data(names.iter().map(String::as_str))))
}

#[allow(dead_code)]
pub fn slot(pc: u32, version: u8) -> Vec<u8> {
    slot_for(
        pc,
        version,
        crysirror_luca::save::ChapterIdentity { build: 0, tag: 0 },
    )
}
pub fn slot_for(pc: u32, version: u8, id: crysirror_luca::save::ChapterIdentity) -> Vec<u8> {
    let mut b = frame(pc, version, id);
    b.extend([0; 6]);
    container(b)
}

pub fn frame(pc: u32, version: u8, id: crysirror_luca::save::ChapterIdentity) -> Vec<u8> {
    let mut b = vec![0, 0, version];
    for n in [0, 4, 0, 0, 0, 1, 0, 6, 1, 64] {
        b.extend([n, 0]);
        b.resize(b.len() + n as usize, 0);
    }
    b.extend([4, 0]);
    b.extend([0; 20]);
    b.extend([1, 0]);
    b.extend(&pc.to_le_bytes()[..3]);
    b.extend([0, 0, 0, 0, 0, 8]);
    b.extend([0; 154]);
    b.extend([0, 96, 0, 140]); // Empty plane and image tables.
    b.extend([0, 0, 0, 0, 60, 0]); // Music off, unity gain, no SE.
    b.extend([0; 4]); // Window, flags, message mode, caption count.
    b.extend([0; 7]);
    b.extend(id.build.to_le_bytes());
    b.extend(id.tag.to_le_bytes());
    b.extend([0; 4]); // No selections.
    b.extend([0; 14]);
    b.extend([0; 3]); // No task flags except the initial bit.
    resize_frame(&mut b);
    b
}

pub fn resize_frame(b: &mut [u8]) {
    let n = b.len() as u16;
    b[..2].copy_from_slice(&n.to_le_bytes());
}

pub fn container(b: Vec<u8>) -> Vec<u8> {
    let size = b.len() as u32;
    let mut lzw = b"LZW\0".to_vec();
    lzw.extend([size, 1, size, size].into_iter().flat_map(u32::to_le_bytes));
    lzw.extend(b.into_iter().flat_map(|v| [v, 0]));
    wrap(&lzw)
}
