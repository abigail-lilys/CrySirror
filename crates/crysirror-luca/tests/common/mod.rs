// SPDX-License-Identifier: MPL-2.0
use crysirror_core::service::MemoryAssetReader;
use std::sync::Arc;

pub fn pak(first: u32, names: &[String], data: &[u8]) -> Arc<MemoryAssetReader> {
    pak_rows(first, names, |_| data)
}

pub(super) fn pak_rows<'a>(
    first: u32,
    names: &[String],
    content: impl Fn(usize) -> &'a [u8],
) -> Arc<MemoryAssetReader> {
    let table = 44 + names.len() * 8;
    let mut b = vec![0; table];
    for name in names {
        b.extend(name.as_bytes());
        b.push(0);
    }
    let attrs = b.len();
    b.resize((attrs + 8 * names.len()).next_multiple_of(4), 0);
    let head = b.len();
    let mut set = |at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    set(0, head as u32);
    set(4, names.len() as u32);
    set(8, first);
    set(12, 4);
    set(36, attrs as u32);
    set(40, table as u32);
    b[32..36].copy_from_slice(&[1, 6, 10, 8]);
    for n in 0..names.len() {
        let data = content(n);
        let offset = (b.len() / 4) as u32;
        b[44 + 8 * n..48 + 8 * n].copy_from_slice(&offset.to_le_bytes());
        b[48 + 8 * n..52 + 8 * n].copy_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend(data);
        b.resize(b.len().next_multiple_of(4), 0);
    }
    Arc::new(MemoryAssetReader(b.into()))
}

use anyhow::Result;
use crysirror_luca::Harmonia;
use crysirror_resource::DecodeContext;
use crysirror_runtime::Runtime;

#[allow(dead_code)]
pub fn runtime(root: &std::path::Path) -> Result<Runtime> {
    let project = root.join("project.json");
    std::fs::write(
        &project,
        br#"{
        "schema":2,"name":"luca-media","content_revision":"1",
        "assets":"assets","canvas":[1920,1080],
        "clients":[{"name":"movies","adapter":"crysirror-script-v1","game":"movies"},
        {"name":"other","adapter":"crysirror-script-v1","game":"other"}]
    }"#,
    )?;
    Runtime::load(&project, &root.join("state"))
}

#[allow(dead_code)]
pub fn game(data: &[u8], cx: &DecodeContext) -> Result<Harmonia> {
    let (script, param) = game_paks(data);
    Harmonia::open(script, param, cx)
}

pub fn game_paks(data: &[u8]) -> (Arc<MemoryAssetReader>, Arc<MemoryAssetReader>) {
    let mut names: Vec<_> = (0..9).map(|i| format!("test_{i:02}章")).collect();
    names.extend(
        [
            "flags",
            "date",
            "ar",
            "str",
            "_varnum",
            "var",
            "col",
            "_scr_label",
            "_task",
        ]
        .map(str::to_owned),
    );
    (pak(1, &names, data), param_pak(None))
}

pub fn param_pak(voices: Option<&[u8]>) -> Arc<MemoryAssetReader> {
    let second = if voices.is_some() {
        "_voice_param"
    } else {
        "a"
    };
    let param = ["_cggallery", second, "_char_volume", "c", "_movie_adjust"].map(str::to_owned);
    let gallery: Vec<_> = [
        0u16, 0, 0, 1, 1, 1, 65535, 0, 1, 2, 101, 102, 101, 0, 2, 9, 10,
    ]
    .into_iter()
    .flat_map(u16::to_le_bytes)
    .collect();
    pak_rows(990, &param, |i| {
        if i == 1 {
            voices.unwrap_or(&gallery)
        } else if i == 2 {
            &[1, 0, 0, 0, 0, 0, 0, 0]
        } else {
            &gallery
        }
    })
}
