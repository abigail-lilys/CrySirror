// SPDX-License-Identifier: MPL-2.0
//! Copy whole texels from a source canvas at signed horizontal offsets.
//! Geometry covers only the overlap. Equal neighboring offsets share a quad.
use anyhow::{Result, ensure};
use crysirror_puppet::{FramePart, PartBlend, PuppetFrame};

/// The texture represents the full logical canvas. Positive offsets move
/// pixels right. A caller can replace the source between draws and use the
/// same source for multiple passes without sampling their composite.
pub fn pack_rows(texture: &str, size: [u32; 2], offsets: &[i32]) -> Result<PuppetFrame> {
    ensure!(
        size.iter().all(|n| (1..=16384).contains(n)),
        "invalid row-copy canvas"
    );
    ensure!(
        offsets.len() == size[1] as usize,
        "row-copy displacement count"
    );
    let [width, height] = size.map(|n| n as f32);
    let mut part = FramePart {
        id: String::from("rows"),
        texture: 0,
        positions: Vec::new(),
        uvs: Vec::new(),
        colors: Vec::new(),
        screen: Vec::new(),
        indices: Vec::new(),
        masks: Vec::new(),
        blend: PartBlend::Normal,
        alpha_transfer: None,
        invert_mask: false,
        visible: true,
    };
    let mut first = 0;
    for rows in offsets.chunk_by(|a, b| a == b) {
        let end = first + rows.len();
        let dx = rows[0];
        if dx.unsigned_abs() < size[0] {
            let dx = dx as f32;
            let left = dx.max(0.);
            let right = width + dx.min(0.);
            let base = part.positions.len() as u32;
            for [x, y] in [
                [left, first as f32],
                [right, first as f32],
                [left, end as f32],
                [right, end as f32],
            ] {
                part.positions.push([x, y]);
                part.uvs.push([(x - dx) / width, y / height]);
                part.colors.push([1.; 4]);
            }
            part.indices.extend([0, 1, 2, 2, 1, 3].map(|i| base + i));
        }
        first = end;
    }
    let frame = PuppetFrame {
        size: [width, height],
        textures: vec![texture.into()],
        stored_rgb: true,
        coverage_masks: false,
        layers: Vec::new(),
        parts: if part.indices.is_empty() {
            vec![]
        } else {
            vec![part]
        },
    };
    frame.validate()?;
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_puppet::cpu_snapshot::{MeshSnapshot, SnapshotTexture};

    #[test]
    fn both_edges_clip_and_replaced_sources_are_independent() -> Result<()> {
        let offsets = [1, 1, -2, 0, i32::MIN, i32::MAX];
        let size = [8, offsets.len() as u32];
        let frame = pack_rows("fixture", size, &offsets)?;
        assert_eq!(frame.parts[0].positions.len(), 12);
        for seed in [13, 71] {
            let pixels: Vec<u8> = (0..48)
                .flat_map(|i| [i + seed, i * 2, 231 - i, 255])
                .collect();
            let texture = SnapshotTexture {
                size,
                rgba: pixels.clone().into(),
            };
            let image =
                MeshSnapshot::new(frame.clone(), vec![texture])?.render(size, &|| Ok(()))?;
            for (y, dx) in offsets.into_iter().enumerate() {
                for x in 0..8 {
                    let source_x = x as i64 - i64::from(dx);
                    let expected = if (0..8).contains(&source_x) {
                        let start = (8 * y + source_x as usize) * 4;
                        &pixels[start..start + 4]
                    } else {
                        &[0; 4][..]
                    };
                    let start = (8 * y + x) * 4;
                    assert_eq!(&image.rgba[start..start + 4], expected, "pixel {x},{y}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn checks_logical_extents_and_handles_fully_clipped_frames() {
        assert!(pack_rows("fixture", [0, 1], &[0]).is_err());
        assert!(pack_rows("fixture", [1, 2], &[0]).is_err());
        assert!(pack_rows("fixture", [2, 1], &[2]).unwrap().parts.is_empty());
    }
}
