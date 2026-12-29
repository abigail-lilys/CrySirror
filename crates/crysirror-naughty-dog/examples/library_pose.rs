// SPDX-License-Identifier: MPL-2.0
//! The renderer's view of a clip: export the rig library as the player
//! does, load it as a PBR model and print world joint positions at time 0
//! (compare with `clip_pose`). `library_pose SKELETON_PAK CLIP_PAK CLIP [JOINT…]`
use anyhow::{Context, Result};
use crysirror_core::service::MemoryAssetReader;
use crysirror_naughty_dog::{anim, mesh::Loaded, scene, skeleton};

fn load(path: &str) -> Result<Loaded> {
    Loaded::read(&MemoryAssetReader(std::fs::read(path)?.into()), 1 << 30)
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let skel = skeleton::of_package(&load(args.first().context("SKELETON_PAK")?)?)?.context("no skeleton")?;
    let clips = load(args.get(1).context("CLIP_PAK")?)?;
    let name = args.get(2).context("CLIP")?;
    let (_, payload) = anim::items(&clips).find(|(n, _)| n == name).context("clip not found")?;
    let clip = anim::decode(&clips, payload, name, skel.animated)?;
    let clips = [clip];
    let doc = scene::animation_library(&scene::Rig { skeleton: &skel, clips: &clips });
    let model = crysirror_asset::pbr::load_pbr(&doc.to_glb()?, |_| anyhow::bail!("external"))?;
    let anim = model.animations.iter().find(|c| &c.name == name).context("exported clip")?;
    let layers = [crysirror_asset::anim::PoseLayer { clip: anim, time: 0., weight: 1., looping: true, layer: 0, additive: false }];
    let local = crysirror_asset::anim::local_pose_with_joint_deltas(&model, &layers, &[]);
    let global = crysirror_asset::anim::global_pose(&model, &local);
    if args.get(3).is_some_and(|a| a == "--rig-delta") {
        // Joint positions with the ICE programs against plain glTF composition.
        let plain = crysirror_asset::pbr::PbrModel { joint_rig: None, ..model.clone() };
        let g0 = crysirror_asset::anim::global_pose(&plain, &local);
        let mut rows: Vec<_> = skel.names.iter().enumerate().filter_map(|(j, name)| {
            let i = model.nodes.iter().position(|n| &n.name == name)?;
            let d = (global[i].w_axis - g0[i].w_axis).truncate().length();
            let a = (global[i].x_axis.truncate().normalize() - g0[i].x_axis.truncate().normalize()).length();
            Some((d.max(a * 0.1), j, name, d, a))
        }).collect();
        rows.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, j, name, d, a) in rows.iter().take(25) { println!("{j:4} {name:28} position {d:.4} m  x-axis {a:.4}"); }
        return Ok(());
    }
    let rest = crysirror_asset::anim::global_pose(&model, &crysirror_asset::anim::local_pose_with_joint_deltas(&model, &[], &[]));
    let r = |v: glam::Vec3| v.to_array().map(|v| (v * 1000.).round() / 1000.);
    for (j, name) in skel.names.iter().enumerate() {
        let i = model.nodes.iter().position(|n| &n.name == name).context("joint")?;
        let bind = glam::Mat4::from_cols_array(&skel.inverse_bind[j]).inverse().w_axis.truncate();
        let (posed, rest) = (global[i].w_axis.truncate(), rest[i].w_axis.truncate());
        if args[3..].contains(name) || args.get(3).is_some_and(|a| a == "--mismatch") && rest.distance(bind) > 0.01 {
            println!("{name:24} posed {:?} rest {:?} bind {:?}", r(posed), r(rest), r(bind));
        }
    }
    Ok(())
}
