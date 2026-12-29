// SPDX-License-Identifier: MPL-2.0
//! Evaluate the ICE programs of a dumped JH 1.10 block (see the
//! `joint_programs` example's `JH_OUT`) on a pose read from stdin:
//! little-endian f32 `{scale xyz, rotation xyzw, translation xyz}` per
//! joint. Writes each joint's column-major world matrix (NaN when no
//! hierarchy step composed it). Used to compare the port with
//! `tools/replay_nd_joint_program.py`.
use anyhow::{Context, Result};
use crysirror_asset::pbr::Trs;
use glam::{Quat, Vec3};
use std::io::{Read, Write};

fn main() -> Result<()> {
    let path = std::env::args().nth(1).context("usage: joint_rig_eval HIERARCHY.jh < pose")?;
    let jh = std::fs::read(path)?;
    let rig = crysirror_naughty_dog::joint_rig::from_hierarchy(&jh)?.context("hierarchy without programs")?;
    let mut raw = Vec::new();
    std::io::stdin().read_to_end(&mut raw)?;
    let f: Vec<f32> = raw.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    let pose: Vec<Trs> = f.chunks_exact(10).map(|v| Trs {
        scale: Vec3::new(v[0], v[1], v[2]),
        rotation: Quat::from_xyzw(v[3], v[4], v[5], v[6]),
        translation: Vec3::new(v[7], v[8], v[9]),
    }).collect();
    let mut out = std::io::stdout().lock();
    for m in rig.evaluate(&pose) {
        let a = m.map_or([f32::NAN; 16], |m| m.to_cols_array());
        for v in a { out.write_all(&v.to_le_bytes())?; }
    }
    Ok(())
}
