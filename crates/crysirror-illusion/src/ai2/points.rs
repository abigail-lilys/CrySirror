// SPDX-License-Identifier: MPL-2.0
//! AI2_08_02.pp. The 2004 scene owner (0x42f1e0) loads two hierarchies
//! per map. 0x5810b0 groups child transforms by the digits of their parent.
use super::Destination;
use crate::{
    GroundMap, Reader, objm,
    stage::{Controller, Place},
};
use anyhow::{Context, Result, ensure};
use crysirror_scene::milkshape::DirectXAsset;
use glam::{Mat4, Vec3};
use std::collections::BTreeMap;

type Frame = (String, Option<usize>, Mat4);

#[derive(Default)]
pub struct Points {
    groups: BTreeMap<Destination, Vec<Mat4>>,
    secondary: BTreeMap<Destination, Vec<Mat4>>,
}
fn binary(src: &mut Reader<'_>) -> Result<Vec<Frame>> {
    ensure!(src.take(12)?[4..] == [0; 8], "invalid point OBJM header");
    let mut frames = None;
    for _ in 0..32 {
        let tag = src.take(4)?;
        let len = src.word()? as usize;
        let data = src.take(len)?;
        if tag == b"FRAM" {
            ensure!(
                frames.is_none() && data.len() <= 512 * 396,
                "invalid point frames"
            );
            frames = Some(
                objm::frames(data)?
                    .into_iter()
                    .map(|(r, p, t)| {
                        let s = r[..64].split(|&c| c == 0).next().unwrap_or_default();
                        Ok((std::str::from_utf8(s)?.to_string(), p, t))
                    })
                    .collect::<Result<_>>()?,
            );
        }
        if tag == b"FOG " {
            return frames.context("missing point frames");
        }
    }
    anyhow::bail!("unterminated point OBJM")
}
impl Points {
    pub const MAX_BYTES: usize = 4 << 20;
    pub fn parse(data: &[u8]) -> Result<Self> {
        ensure!(data.len() <= Self::MAX_BYTES, "AI2 point table limit");
        let mut src = Reader(data);
        let mut result = Self::default();
        for letter in (b'A'..=b'K').chain(b'P'..=b'Z') {
            let frames = if src.0.starts_with(b"OBJM") {
                binary(&mut src)?
            } else {
                // Text .X ends immediately before the six-byte model filename.
                let size = src
                    .0
                    .iter()
                    .position(|&b| b == 0)
                    .and_then(|n| n.checked_sub(6))
                    .context("missing AI2 point model trailer")?;
                DirectXAsset::frames(src.take(size)?)?
            };
            let root = format!("{}000", letter as char);
            let trailer = src.take(20880)?;
            ensure!(
                trailer[..7].eq_ignore_ascii_case(format!("{root}.x\0").as_bytes()),
                "wrong AI2 point table for {root}"
            );
            let map = if letter < b'P' {
                letter - b'A'
            } else {
                letter - b'P'
            };
            result.insert(map, &root, &frames)?;
        }
        ensure!(src.0.is_empty(), "trailing AI2 point records");
        Ok(result)
    }
    fn insert(&mut self, map: u8, root: &str, frames: &[Frame]) -> Result<()> {
        let base = frames
            .iter()
            .position(|f| f.0 == root)
            .context("missing AI2 point root")?;
        // The two tables are distinct even when they use identical digits.
        let table = if root.as_bytes()[0] >= b'P' {
            &mut self.secondary
        } else {
            &mut self.groups
        };
        let before = table.len();
        for (i, (name, _, _)) in frames.iter().enumerate().filter(|(_, f)| f.1 == Some(base)) {
            let digits = name.as_bytes();
            ensure!(
                digits.len() == 5
                    && digits[0] == root.as_bytes()[0]
                    && digits[1..].iter().all(u8::is_ascii_digit),
                "invalid AI2 point group {name}"
            );
            let key = Destination::Object {
                map,
                group: digits[1] - b'0',
                kind: digits[2] - b'0',
            };
            let values: Vec<_> = frames
                .iter()
                .filter(|f| f.1 == Some(i))
                .map(|f| f.2)
                .collect();
            ensure!(
                (1..=255).contains(&values.len()) && !table.contains_key(&key),
                "empty or duplicate point group {name}"
            );
            table.insert(key, values);
        }
        ensure!(before < table.len(), "empty AI2 point hierarchy");
        Ok(())
    }
    pub fn transforms(&self, destination: Destination) -> &[Mat4] {
        self.groups.get(&destination).map_or(&[], Vec::as_slice)
    }
    pub fn secondary_transforms(&self, destination: Destination) -> &[Mat4] {
        self.secondary.get(&destination).map_or(&[], Vec::as_slice)
    }
    /// Only the primary A..K bank participates in the actor object search.
    pub fn bind(&self, controller: &mut Controller, map: &GroundMap, area: u8) -> Result<usize> {
        let mut count = 0;
        for (&key, transforms) in &self.groups {
            if !matches!(key,Destination::Object{map,..} if map==area) {
                continue;
            }
            for transform in transforms {
                let p = transform.w_axis.truncate() + Vec3::Y * 0.4;
                let node = map.nearest(p)?;
                let direction = transform.z_axis;
                controller.bind(
                    key,
                    Place {
                        node,
                        yaw: direction.x.atan2(direction.z),
                        motion: 0,
                    },
                )?;
                count += 1;
            }
        }
        ensure!(count > 0, "missing AI2 area locations");
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_points_inherit_parent_transforms() -> Result<()> {
        let x = b"xof 0303txt 0032\nFrame A000 { Frame A0200 { FrameTransformMatrix {1,0,0,0,0,1,0,0,0,0,1,0,5,0,0,1;;} Frame A0201 { FrameTransformMatrix {1,0,0,0,0,1,0,0,0,0,1,0,2,3,4,1;;} } } }";
        let frames = DirectXAsset::frames(x)?;
        let mut points = Points::default();
        points.insert(0, "A000", &frames)?;
        assert_eq!(
            points.transforms(Destination::Object {
                map: 0,
                group: 0,
                kind: 2
            })[0]
                .w_axis
                .truncate(),
            Vec3::new(7., 3., 4.)
        );
        assert!(points.insert(0, "A000", &frames).is_err());
        assert!(Points::parse(x).is_err());
        Ok(())
    }
    #[test]
    #[ignore = "requires local AI2 point pack and navigation maps"]
    fn installed_points() -> Result<()> {
        use std::{fs::read, sync::Arc};
        let dir = std::path::PathBuf::from(std::env::var_os("ILLUSION_GMAP_DIR").unwrap());
        let data = read(dir.join("AI2_08_02.pp"))?;
        let points = Points::parse(&data)?;
        assert!(Points::parse(&data[..data.len() - 1]).is_err());
        let mut total = 0;
        for id in 0..11 {
            let map = Arc::new(GroundMap::parse(&read(
                dir.join(format!("gmap{id:02}.dat")),
            )?)?);
            let mut c = Controller::new(map.clone(), id, 0, 24., Default::default())?;
            let n = points.bind(&mut c, &map, id)?;
            let secondary = points
                .secondary
                .iter()
                .filter(|(key, _)| matches!(key,Destination::Object {map,..} if *map==id))
                .map(|(_, v)| v.len())
                .sum::<usize>();
            assert!(secondary > 0);
            total += n + secondary;
            eprintln!("AI2 area {id} points {n} + {secondary}");
            assert!(n > 0);
        }
        assert_eq!(total, 771);
        Ok(())
    }
}
