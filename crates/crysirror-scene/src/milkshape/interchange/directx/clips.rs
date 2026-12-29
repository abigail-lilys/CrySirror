// SPDX-License-Identifier: MPL-2.0
//! DirectX .X files with separately selectable AnimationSet blocks.
//! Selection is by ordinal so unnamed and duplicate names remain addressable.
//! https://learn.microsoft.com/windows/win32/direct3d9/animtickspersecond
use super::*;

struct Track {
    joint: usize,
    scales: Vec<(f32, Vec3)>,
    angles: Vec<(f32, Quat)>,
    positions: Vec<(f32, Vec3)>,
}

/// A named or anonymous native take. Timestamps are ticks, not frame indices.
pub struct DirectXClip {
    pub name: String,
    pub last_tick: usize,
    /// Missing on older exports. The caller then supplies its engine timebase.
    pub ticks_per_second: Option<u32>,
    tracks: Vec<Track>,
}

/// One bind mesh and independent animation channels, shared by all takes.
pub struct DirectXAsset {
    textures: Vec<Option<String>>,
    materials: Vec<Option<usize>>,
    rig: Model,
    clips: Vec<DirectXClip>,
}

impl DirectXAsset {
    /// Read a frame hierarchy without requiring any mesh. Each entry contains
    /// its name, the parent index and the composed bind transform in file space.
    pub fn frames(bytes: &[u8]) -> Result<Vec<(String, Option<usize>, Mat4)>> {
        let mut builder = Builder::default();
        document(bytes, &mut builder, &mut Vec::new(), false, true)?;
        let mut frames: Vec<(String, Option<usize>, Mat4)> = Vec::new();
        for joint in builder.joints {
            let transform = match joint.parent {
                Some(index) => frames.get(index).context("invalid X frame order")?.2 * joint.bind,
                None => joint.bind,
            };
            ensure!(transform.is_finite(), "invalid X frame transform");
            frames.push((joint.name, joint.parent, transform));
        }
        ensure!(!frames.is_empty(), "empty X frame hierarchy");
        Ok(frames)
    }

    /// Resolve animation targets only after reading all frames. Optional
    /// separate motion must reference joints in the supplied mesh.
    pub fn parse(mesh: &[u8], motion: Option<&[u8]>) -> Result<Self> {
        Self::load(mesh, motion, false)
    }
    /// Read static scenery without resolving animation targets.
    pub fn bind_mesh(mesh: &[u8]) -> Result<Self> {
        Self::load(mesh, None, true)
    }
    fn load(mesh: &[u8], motion: Option<&[u8]>, bind_only: bool) -> Result<Self> {
        let mut builder = Builder::default();
        let mut clips = Vec::new();
        document(mesh, &mut builder, &mut clips, false, bind_only)?;
        if let Some(bytes) = motion {
            let count = clips.len();
            document(bytes, &mut builder, &mut clips, true, false)?;
            ensure!(clips.len() > count, "X motion contains no animation sets");
        }
        Ok(Self {
            textures: std::mem::take(&mut builder.x_textures),
            materials: std::mem::take(&mut builder.x_materials),
            rig: builder.finish()?,
            clips,
        })
    }

    /// Inline texture reference for a triangle in skin output order.
    pub fn texture(&self, triangle: usize) -> Option<&str> {
        self.textures
            .get((*self.materials.get(triangle)?)?)?
            .as_deref()
    }
    pub fn clips(&self) -> &[DirectXClip] {
        &self.clips
    }
    pub fn joints(&self) -> &[Joint] {
        &self.rig.joints
    }

    /// Skin a selected clip at an absolute tick. Unkeyed channels retain
    /// their local bind transform. None explicitly requests the bind pose.
    pub fn skin(&self, clip: Option<usize>, tick: f32) -> Result<Vec<Triangle>> {
        ensure!(tick.is_finite() && tick >= 0., "invalid X time");
        let mut local: Vec<_> = self.rig.joints.iter().map(|j| j.bind).collect();
        if let Some(index) = clip {
            let take = self
                .clips
                .get(index)
                .context("X animation set out of range")?;
            for track in &take.tracks {
                let (s, q, p) = local[track.joint].to_scale_rotation_translation();
                local[track.joint] = Mat4::from_scale_rotation_translation(
                    keys(&track.scales, tick, s, Vec3::lerp),
                    keys(&track.angles, tick, q, Quat::slerp),
                    keys(&track.positions, tick, p, Vec3::lerp),
                );
            }
        }
        let triangles = self.rig.skin(&local)?;
        ensure!(
            triangles
                .iter()
                .flatten()
                .all(|(p, _)| p.iter().all(|v| v.is_finite())),
            "X skin overflow"
        );
        Ok(triangles)
    }
}

fn document(
    bytes: &[u8],
    b: &mut Builder,
    clips: &mut Vec<DirectXClip>,
    motion: bool,
    bind_only: bool,
) -> Result<()> {
    ensure!(
        bytes.starts_with(b"xof ") && bytes.len() <= 64 << 20,
        "invalid X document"
    );
    let bytes = expand(bytes)?;
    let tokens = lex(&bytes)?;
    let mut stream = Stream(&tokens);
    let mut sets = Vec::new();
    let mut rate = None;
    while !stream.0.is_empty() {
        let start = stream.0;
        let ty = stream.word()?;
        let name = stream.open()?.unwrap_or_default();
        match ty {
            b"AnimTicksPerSecond" => {
                let value = stream.index()? as u32;
                ensure!(
                    value > 0 && rate.is_none() && stream.closed(),
                    "invalid X tick rate"
                );
                rate = Some(value);
            }
            b"AnimationSet" => {
                ensure!(sets.len() + clips.len() < 256, "too many X animation sets");
                let body = stream.0;
                stream.skip()?;
                sets.push((name, &body[..body.len() - stream.0.len()]));
            }
            b"Frame" | b"Mesh" if !motion => {
                stream.skip()?;
                block(
                    &mut Stream(&start[..start.len() - stream.0.len()]),
                    b,
                    None,
                    0,
                )?;
                ensure!(b.samples == 0, "nested X animations are unsupported");
            }
            b"Animation" => bail!("X animation outside an AnimationSet"),
            _ => stream.skip()?,
        }
    }
    if bind_only {
        return Ok(());
    }
    for (name, body) in sets {
        let mut set = Stream(body);
        let joints = b.joints.len();
        let before = b.samples;
        b.last = 0;
        while !set.closed() {
            let kind = set.word()?;
            set.open()?;
            if kind == b"Animation" {
                animation(&mut set, b)?;
                ensure!(
                    b.joints.len() == joints,
                    "X motion targets an unknown frame"
                );
            } else {
                set.skip()?;
            }
        }
        ensure!(b.samples > before, "X animation set contains no keys");
        let mut tracks = Vec::new();
        for (joint, j) in b.joints.iter_mut().enumerate() {
            if j.positions.is_empty() && j.scales.is_empty() && j.angles.is_empty() {
                continue;
            }
            j.positions.sort_by(|a, b| a.0.total_cmp(&b.0));
            j.angles.sort_by(|a, b| a.0.total_cmp(&b.0));
            j.scales.sort_by(|a, b| a.0.total_cmp(&b.0));
            tracks.push(Track {
                joint,
                scales: std::mem::take(&mut j.scales),
                angles: std::mem::take(&mut j.angles),
                positions: std::mem::take(&mut j.positions),
            });
        }
        clips.push(DirectXClip {
            name: String::from_utf8_lossy(name).into_owned(),
            last_tick: b.last,
            ticks_per_second: rate,
            tracks,
        });
    }
    Ok(())
}
