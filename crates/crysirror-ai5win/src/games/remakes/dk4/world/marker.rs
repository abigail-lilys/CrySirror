//! AX program zero selects sprite regions in the matching MMO sheet.
//! 0x4d4780 attaches the marker to one linked object until selector 33.
use super::*;

#[derive(Clone)]
pub(super) struct Marker {
    texture: SnapshotTexture,
    frames: Vec<(u64, [f32; 4])>,
    start: u64,
    repeat: bool,
    offset: f32,
}

fn program(data: &[u8], size: [u32; 2]) -> R<(Vec<(u64, [f32; 4])>, bool)> {
    let bad = || error("invalid AX marker");
    if data.len() < 1280 || size.contains(&0) {
        return Err(bad());
    }
    let first = u(data, 0) as usize;
    let end = u(data, 4) as usize;
    let atlas = data.get(1280..first).ok_or_else(bad)?;
    let mut script = data.get(first..end).ok_or_else(bad)?;
    let mut frames = vec![];
    let mut tick = 0u64;
    let mut region = None;
    while let Some((&op, rest)) = script.split_first() {
        match op {
            1 | 9 => {
                let (v, next) = rest.split_first_chunk::<4>().ok_or_else(bad)?;
                script = next;
                let n = u32::from_le_bytes(*v);
                if op == 1 {
                    tick += u64::from(n);
                    frames.push((tick, region.take().ok_or_else(bad)?));
                } else {
                    let cell = atlas.chunks_exact(28).nth(n as usize).ok_or_else(bad)?;
                    let [x, y, w, h] = [4, 8, 12, 16].map(|at| u(cell, at));
                    if u(cell, 0) != 3
                        || w == 0
                        || h == 0
                        || w > size[0]
                        || h > size[1]
                        || x > size[0] - w
                        || y > size[1] - h
                    {
                        return Err(bad());
                    }
                    let [sw, sh] = size.map(|s| s as f32);
                    region = Some([
                        (x as f32 + 0.5) / sw,
                        (y as f32 + 0.5) / sh,
                        ((x + w) as f32 - 0.5) / sw,
                        ((y + h) as f32 - 0.5) / sh,
                    ]);
                }
            }
            3 | 4 | 255 => {
                if let Some(r) = region {
                    frames.push((tick + 1, r));
                }
                if frames.is_empty() || (op == 3 && tick == 0) {
                    return Err(bad());
                }
                return Ok((frames, op == 3));
            }
            _ => return Err(bad()),
        }
    }
    Err(bad())
}

impl Marker {
    pub(super) fn load(e: &Engine, stem: &[u8], offset: f32) -> R<Self> {
        let data = e
            .files
            .data(&[stem, b".ax"].concat())
            .ok_or_else(|| error("missing AX marker"))?;
        let texture = e.scene_texture(&[stem, b".mmo"].concat())?;
        let (frames, repeat) = program(&data, texture.size)?;
        Ok(Self {
            texture,
            frames,
            start: e.now(),
            repeat,
            offset,
        })
    }
    pub(super) fn place(&self, scene: &mut Scene, now: u64, [x, y, z]: [f32; 3], yaw: f32) {
        let ticks = now.saturating_sub(self.start) / 16;
        let last = self.frames.last().unwrap();
        let t = if self.repeat { ticks % last.0 } else { ticks };
        let [l, top, r, bottom] = self
            .frames
            .iter()
            .find(|(end, _)| t < *end)
            .unwrap_or(last)
            .1;
        let point = |u: f32, h: f32| {
            [
                x + u * yaw.cos(),
                y + 1.6 + self.offset + h,
                -z - u * yaw.sin(),
            ]
        };
        let [a, b, c, d] = [
            point(-0.4, 0.8),
            point(0.4, 0.8),
            point(0.4, 0.),
            point(-0.4, 0.),
        ];
        let faces = [
            [(a, [l, top]), (b, [r, top]), (c, [r, bottom])],
            [(a, [l, top]), (c, [r, bottom]), (d, [l, bottom])],
        ];
        scene.objects.push(Primitive {
            shape: Shape::Mesh(faces.into()),
            chain: vec![],
            lit: false,
            color: [255; 3],
            opacity: 1.,
            texture: Some(self.texture.clone()),
        });
    }
}
#[test]
fn rejects_frame_outside_sheet() {
    let mut ax = vec![0; 1308];
    for (at, v) in [(0, 1308u32), (4, 1314), (1280, 3), (1292, 64), (1296, 64)] {
        ax[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    ax.extend([9, 0, 0, 0, 0, 4]);
    assert!(program(&ax, [64, 64]).is_ok());
    assert!(program(&ax, [64, 63]).is_err());
}
