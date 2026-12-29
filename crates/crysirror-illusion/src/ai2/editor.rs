// SPDX-License-Identifier: MPL-2.0
//! October 2004 editor asset bindings. The tables at 0x63f4f0 and 0x63f6b0
//! use display order, which differs from the order in the hair packs.
use super::opening::Opening;
use crate::objm::Pack;
use anyhow::{Result, ensure};
use std::ops::Range;

#[derive(Clone, Copy)]
pub enum EditorAsset {
    Rear,
    Side,
    Extension,
    Brows,
    Wardrobe,
}
impl EditorAsset {
    pub const FILES: [(Self, &'static str); 5] = [
        (Self::Rear, "ai2_05_01.pp"),
        (Self::Side, "ai2_05_02.pp"),
        (Self::Extension, "aix_03_00.pp"),
        (Self::Brows, "ai2_00_01.pp"),
        (Self::Wardrobe, "ai2_08_00.pp"),
    ];
    // Read only the editor poses and their corresponding images. The rest of
    // the archive holds unrelated takes. Guard these offsets by the build's
    // record lengths, model names and matching texture headers.
    fn layout(self) -> (usize, &'static [Range<usize>]) {
        match self {
            Self::Rear => (234407496, &[0..2467196, 232510628..234407496]),
            Self::Side => (28563916, &[0..277308, 28498336..28563916]),
            Self::Extension => (
                81498348,
                &[
                    2760756..3629284,
                    77705724..77818676,
                    // X05 05/09, X06 03/04/06/10, X68 03/04/06/10
                    77839668..78364044,
                    78888420..79412796,
                    79674984..79937172,
                    80723736..80985924,
                    81313692..81387588,
                    81449140..81498348,
                ],
            ),
            Self::Wardrobe => (103664712, &[0..3144954, 26290046..29488342]),
            Self::Brows => (108291606, &[70866092..71128412]),
        }
    }
}
#[derive(Default)]
pub(super) struct Hair {
    pub fringe: Option<Pack>,
    pub rear: Option<Pack>,
    pub side: Option<Pack>,
    pub extra: Option<Pack>,
}
impl Opening {
    pub fn editor_asset(
        &mut self,
        asset: EditorAsset,
        size: u64,
        mut read: impl FnMut(u64, &mut [u8]) -> Result<()>,
    ) -> Result<()> {
        let (expected, regions) = asset.layout();
        ensure!(
            size == expected as u64,
            "unknown AI2 editor resource layout"
        );
        let mut data = Vec::new();
        for region in regions {
            let start = data.len();
            data.resize(start + region.len(), 0);
            read(region.start as u64, &mut data[start..])?;
        }
        match asset {
            EditorAsset::Brows => {
                self.models.brows(&data)?;
                self.fabric = Some(crate::objm::wardrobe::Fabric::read(&mut read)?);
            }
            EditorAsset::Wardrobe => {
                self.wardrobe = Some(crate::objm::wardrobe::Wardrobe::read(&data, &mut read)?)
            }
            EditorAsset::Rear => {
                self.hair.rear = Some(Pack::hair(
                    data,
                    &[
                        ('h', 1),
                        ('h', 2),
                        ('h', 5),
                        ('h', 7),
                        ('h', 8),
                        ('h', 9),
                        ('h', 12),
                    ],
                )?)
            }
            EditorAsset::Side => self.hair.side = Some(Pack::hair(data, &[('g', 1)])?),
            EditorAsset::Extension => {
                self.hair.extra = Some(Pack::hair(
                    data,
                    &[('h', 3), ('h', 4), ('h', 6), ('h', 10), ('k', 5), ('k', 9)],
                )?)
            }
        }
        self.preview = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Seek, SeekFrom};
    #[test]
    #[ignore = "installed AI2 base and editor extension packs"]
    fn installed_editor_assets() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var_os("ILLUSION_GMAP_DIR").unwrap());
        let read = |f: &str| std::fs::read(root.join(f));
        let mut opening = Opening::load(
            &read("AI2_07_00.pp")?,
            &read("AI2_03_01.pp")?,
            &read("AI2_03_00.pp")?,
        )?;
        opening.hair(read("AI2_05_00.pp")?)?;
        for (kind, file) in EditorAsset::FILES {
            let mut src =
                std::fs::File::open(root.join(file.to_ascii_uppercase().replace(".PP", ".pp")))?;
            let size = src.metadata()?.len();
            assert!(
                opening
                    .editor_asset(kind, size - 1, |_, _| panic!("unexpected read"))
                    .is_err()
            );
            let mut total = 0;
            opening
                .editor_asset(kind, size, |at, out| {
                    src.seek(SeekFrom::Start(at))?;
                    src.read_exact(out)?;
                    total += out.len();
                    Ok(())
                })
                .map_err(|e| anyhow::anyhow!("{file}: {e:#}"))?;
            eprintln!("{file}: read {total} of {size}");
            assert!(total < 8 << 20);
        }
        opening.check_variants()?;
        let actor = opening.into_character()?.unwrap();
        use crate::ai2::player::Player;
        use crysirror_core::service::{InputFrame, buttons as k};
        let dt = std::time::Duration::from_millis(90);
        let map =
            |area| -> Result<_> { crate::GroundMap::parse(&read(&format!("gmap{area:02}.dat"))?) };
        let mut player = Player::open(read("AI2_01.pp")?, 0, map(0)?)?;
        player.set_points(crate::ai2::points::Points::parse(&read("AI2_08_02.pp")?)?);
        player.attach(actor, None)?;
        for area in 0..10 {
            if area > 0 {
                player.switch(area, map(area)?)?;
            }
            let before = player.step(InputFrame::default(), dt)?.unwrap();
            let without = player.background()?;
            let changed = before
                .rgba
                .chunks_exact(4)
                .zip(without.rgba.chunks_exact(4))
                .filter(|(a, b)| a != b)
                .count();
            eprintln!("AI2 area {area}: {changed} visible companion pixels");
            assert!(changed > 100, "invisible actor in area {area}");
            assert_eq!(player.companion().unwrap().bond, 0);
        }
        player.switch(1, map(1)?)?;
        let start = player.companion_pose().unwrap().0;
        for _ in 0..55 {
            player.step(InputFrame::default(), dt)?;
        }
        assert_ne!(start, player.companion_pose().unwrap().0);
        player.switch(0, map(0)?)?;
        let press = |key| InputFrame {
            buttons_pressed: key,
            ..Default::default()
        };
        player.step(InputFrame::default(), dt)?;
        let observer = player.position();
        player.step(
            InputFrame {
                pointer_x: 640,
                pointer_y: 430,
                buttons_pressed: k::MOUSE_LEFT | k::KEY_T,
                buttons_down: k::MOUSE_LEFT,
            },
            dt,
        )?;
        assert_eq!(player.position(), observer);
        assert!(player.companion().unwrap().escort);
        assert_eq!(player.companion_pose().unwrap().1, "greet");
        let posed = player.step(press(k::KEY_Z), dt)?.unwrap();
        assert!(
            player
                .step(press(k::F5), std::time::Duration::ZERO)?
                .is_none()
        );
        let redraw = player
            .step(press(k::KEY_R), std::time::Duration::ZERO)?
            .unwrap();
        assert!(
            posed.rgba == redraw.rgba,
            "camera redraw changed the frozen pose"
        );
        assert_eq!(player.companion().unwrap().bond, 1);
        player.step(press(k::KEY_C), dt)?;
        assert!(player.call_sound());
        assert_eq!(player.reaction(), Some((89, 119)));
        let mut phases = std::collections::BTreeSet::new();
        for _ in 0..60 {
            player.step(InputFrame::default(), dt)?;
            assert!(!player.call_sound());
            if let Some((_, action)) = player.reaction() {
                phases.insert(action);
            }
        }
        assert!(phases.contains(&121), "{phases:?}");
        assert!(player.reaction().is_none());
        player.switch(2, map(2)?)?;
        assert_eq!(player.companion().unwrap().bond, 1);
        Ok(())
    }
}
