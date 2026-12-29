// SPDX-License-Identifier: MPL-2.0
//! Player-owned waypoint checkpoint. Deliberately separate from native AID,
//! whose actor, world and animation blocks cannot be recovered from a route.
use super::{
    opening::Profile,
    player::{PartnerState, Player},
};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug, PartialEq)]
pub struct Checkpoint {
    pub profile: Profile,
    pub area: u8,
    pub node: u8,
    pub partner: Option<PartnerState>,
    pub yaw: f32,
}
impl Checkpoint {
    pub fn capture(profile: &Profile, p: &Player) -> Self {
        Self {
            profile: profile.clone(),
            area: p.area(),
            node: p.node() as u8,
            partner: p.companion(),
            yaw: p.yaw(),
        }
    }
    pub fn encode(&self) -> Vec<u8> {
        let mut data = b"CSAI2\x03".to_vec();
        data.extend([self.area, self.node]);
        data.extend(self.yaw.to_le_bytes());
        data.extend(self.profile.selections);

        for name in &self.profile.names {
            data.push(name.len() as u8);
            data.extend_from_slice(name);
        }
        data.extend(self.profile.colors.into_iter().flatten());
        data.extend(self.profile.size.to_le_bytes());
        data.push(self.profile.outfit);
        if let Some(p) = self.partner {
            data[5] = 4;
            data.extend([p.node, p.bond, p.escort as u8]);
            data.extend(p.yaw.to_le_bytes());
        }
        data
    }
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut src = crate::Reader(bytes);
        ensure!(src.take(5)? == b"CSAI2", "unknown AI2 checkpoint");
        let version = src.take(1)?[0];
        ensure!(matches!(version, 1..=4), "unknown AI2 checkpoint version");
        let area = src.take(1)?[0];
        let node = src.take(1)?[0];
        ensure!(area < 10, "invalid AI2 area");
        let yaw = src.scalar()?;
        let mut profile = Profile {
            selections: src.take(11)?.try_into()?,
            ..Default::default()
        };
        for name in &mut profile.names {
            let len = src.take(1)?[0] as usize;
            ensure!((1..=6).contains(&len), "invalid AI2 checkpoint name");
            *name = src.take(len)?.to_vec();
        }
        profile.colors = [src.take(3)?.try_into()?, src.take(3)?.try_into()?];
        if version >= 2 {
            profile.size = u16::from_le_bytes(src.take(2)?.try_into()?);
        }
        if version >= 3 {
            profile.outfit = src.take(1)?[0];
        }
        let partner = if version >= 4 {
            let [node, bond, escort]: [u8; 3] = src.take(3)?.try_into()?;
            ensure!(bond <= 100 && escort <= 1, "invalid AI2 companion state");
            Some(PartnerState {
                node,
                bond,
                escort: escort == 1,
                yaw: src.scalar()?,
            })
        } else {
            None
        };
        profile.validate().context("invalid AI2 profile")?;
        ensure!(src.0.is_empty(), "trailing AI2 checkpoint data");
        Ok(Self {
            profile,
            area,
            node,
            partner,
            yaw,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checkpoint_bounds() -> Result<()> {
        let data = Checkpoint {
            area: 4,
            node: 5,
            partner: None,
            yaw: 2.5,
            profile: Profile {
                names: [vec![1, 2], vec![15]],
                size: 212,
                outfit: 2,
                ..Default::default()
            },
        };
        let mut bytes = data.encode();
        assert_eq!(Checkpoint::decode(&bytes)?, data);
        for n in 0..bytes.len() {
            assert!(Checkpoint::decode(&bytes[..n]).is_err());
        }
        let mut v2 = bytes[..bytes.len() - 1].to_vec();
        v2[5] = 2;
        assert_eq!(Checkpoint::decode(&v2)?.profile.outfit, 0);
        assert_eq!(Checkpoint::decode(&v2)?.profile.size, 212);
        let mut legacy = bytes[..bytes.len() - 3].to_vec();
        legacy[5] = 1;
        let mut expected = data.clone();
        expected.profile.size = 128;
        expected.profile.outfit = 0;
        assert_eq!(Checkpoint::decode(&legacy)?, expected);
        let mut invalid = legacy;
        invalid[5] = 2;
        invalid.extend(257u16.to_le_bytes());
        assert!(Checkpoint::decode(&invalid).is_err());
        let mut unknown_outfit = bytes.clone();
        *unknown_outfit.last_mut().unwrap() = crate::objm::wardrobe::STYLES;
        assert!(Checkpoint::decode(&unknown_outfit).is_err());
        bytes[12] = 255;
        assert!(Checkpoint::decode(&bytes).is_err());
        Ok(())
    }
}

/// Template-preserving projection of the fields usable by scene playback. In the
/// 2004 build 0x569fc0 writes these sections and 0x56a6e0 reads them.
/// Never load serialized addresses or use them to dispatch functions.
pub struct NativeSlot {
    pub profile: Profile,
    pub area: u8,
    position: glam::Vec3,
    yaw: f32,
}
impl NativeSlot {
    const CHOICES: [usize; 11] = [
        0x78, 0x7c, 0x80, 0x84, 0x88, 0x8c, 0x90, 0xa0, 0x9c, 0xa4, 0xa8,
    ];
    const ACTOR: usize = 0x15ff8;
    const PARTNER: usize = 0x106;
    const PLAYER: usize = Self::PARTNER + Self::ACTOR;
    const WORLD: usize = Self::PLAYER + Self::ACTOR;
    const SETUP: usize = Self::WORLD + Self::ACTOR + 6 * 452 + 108;
    pub const BYTES: usize = Self::SETUP + 356 + 64 * 88;
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() == Self::BYTES,
            "unexpected AI2 AID record length"
        );
        let word = |at: usize| crate::Reader(&bytes[at..]).word();
        let field = |at: usize| word(Self::SETUP + at);
        let mut profile = Profile::default();
        for (name, base) in profile.names.iter_mut().zip([0, 0xac]) {
            let n = field(base + 0x30)? as usize;
            ensure!((1..=6).contains(&n), "invalid AID name length");
            for i in 0..n {
                name.push(u8::try_from(field(base + 0x10 + 4 * i)?)?);
            }
        }
        for (choice, offset) in profile.selections.iter_mut().zip(Self::CHOICES) {
            *choice = u8::try_from(field(offset)?)?;
        }
        for (color, offset) in profile.colors.iter_mut().zip([0x74, 0x94]) {
            let [_, r, g, b] = field(offset)?.to_be_bytes();
            *color = [r, g, b];
        }
        let size = f32::from_bits(field(0x98)?);
        ensure!(size.is_finite(), "invalid AID size");
        profile.size = (size.clamp(0., 1.) * 256.).round() as u16;
        profile.validate()?;
        let area = u8::try_from(word(Self::WORLD + 0x11d14)?)?;
        ensure!(area < 10, "unbound AI2 AID area {area}");
        // The player matrix is copied into the second actor at +0x30.
        let position = crate::Reader(&bytes[Self::PLAYER + 0x60..]).xyz()?;
        let yaw = crate::Reader(&bytes[Self::PLAYER + 0x14..]).scalar()?;
        Ok(Self {
            profile,
            area,
            position,
            yaw,
        })
    }
    /// Patch only understood fields of the imported record. Never invent
    /// actor pointers, animation state or a native header for a new game.
    pub fn export(
        mut bytes: Vec<u8>,
        checkpoint: &Checkpoint,
        position: [f32; 3],
    ) -> Result<Vec<u8>> {
        let old = Self::parse(&bytes)?;
        let profile = &checkpoint.profile;
        profile.validate()?;
        ensure!(
            checkpoint.area < 10
                && checkpoint.yaw.is_finite()
                && position.iter().all(|v| v.is_finite()),
            "invalid AID location"
        );
        let mut put =
            |at: usize, value: u32| bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        for (name, base) in profile.names.iter().zip([0, 0xac]) {
            put(Self::SETUP + base + 0x30, name.len() as u32);
            for (i, &v) in name.iter().enumerate() {
                put(Self::SETUP + base + 0x10 + 4 * i, v.into());
            }
        }
        for (&choice, offset) in profile.selections.iter().zip(Self::CHOICES) {
            put(Self::SETUP + offset, choice.into());
        }
        if profile.size != old.profile.size {
            put(Self::SETUP + 0x98, (profile.size as f32 / 256.).to_bits());
        }
        put(Self::WORLD + 0x11d14, checkpoint.area.into());
        put(Self::PLAYER + 0x14, checkpoint.yaw.to_bits());
        for (i, v) in position.into_iter().enumerate() {
            put(Self::PLAYER + 0x60 + i * 4, v.to_bits());
        }
        for ([r, g, b], offset) in profile.colors.into_iter().zip([0x74, 0x94]) {
            let start = Self::SETUP + offset;
            bytes[start..start + 3].copy_from_slice(&[b, g, r]);
        }
        Ok(bytes)
    }
    pub fn waypoint(self, map: &crate::GroundMap) -> Result<Checkpoint> {
        let nearest = map.nearest(self.position)?;
        Ok(Checkpoint {
            profile: self.profile,
            area: self.area,
            node: u8::try_from(nearest)?,
            partner: None,
            yaw: self.yaw,
        })
    }
}
#[cfg(test)]
mod aid_tests {
    use super::*;
    fn synthetic_aid() -> Vec<u8> {
        let mut bytes = vec![0; NativeSlot::BYTES];
        bytes[NativeSlot::SETUP + 0x30] = 1;
        bytes[NativeSlot::SETUP + 0xdc] = 2;
        bytes[NativeSlot::SETUP + 0xbc] = 1;
        bytes[NativeSlot::WORLD + 0x11d14] = 4;
        bytes[NativeSlot::PLAYER + 0x60..NativeSlot::PLAYER + 0x64]
            .copy_from_slice(&14f32.to_le_bytes());
        bytes
    }
    #[test]
    fn preserve_native_template() -> Result<()> {
        let mut data = synthetic_aid();
        data[NativeSlot::PARTNER + 345] = 0xf7;
        data[NativeSlot::SETUP + 0x77] = 0xd5;
        let mut profile = NativeSlot::parse(&data)?.profile;
        profile.names[1] = vec![3, 1, 2];
        profile.selections[2] = 2;
        profile.colors[0] = [1, 2, 3];
        profile.size = 67;
        let save = Checkpoint {
            area: 3,
            node: 2,
            yaw: -1.2,
            partner: None,
            profile,
        };
        let out = NativeSlot::export(data.clone(), &save, [2., 1., 3.])?;
        assert_eq!(&out[..NativeSlot::PLAYER], &data[..NativeSlot::PLAYER]);
        assert_eq!(out[NativeSlot::SETUP + 0x77], 0xd5);
        let loaded = NativeSlot::parse(&out)?;
        assert_eq!(loaded.profile, save.profile);
        assert_eq!(
            (loaded.area, loaded.yaw, loaded.position.to_array()),
            (3, -1.2, [2., 1., 3.])
        );
        assert!(NativeSlot::export(vec![], &save, [0.; 3]).is_err());
        Ok(())
    }
    #[test]
    fn aid_sections() -> Result<()> {
        let mut bytes = synthetic_aid();
        let offset = NativeSlot::SETUP + 0x98;
        bytes[offset..offset + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(NativeSlot::parse(&bytes).is_err());
        bytes[offset..offset + 4].copy_from_slice(&0.75f32.to_le_bytes());
        let slot = NativeSlot::parse(&bytes)?;
        assert_eq!(slot.profile.size, 192);
        assert_eq!(slot.area, 4);
        assert_eq!(slot.profile.names(), ["あ", "いあ"]);
        assert_eq!(slot.position.x, 14.);
        assert!(NativeSlot::parse(&bytes[1..]).is_err());
        bytes[NativeSlot::SETUP + 0x78] = 30;
        assert!(NativeSlot::parse(&bytes).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "synthetic save with installed AI2 menu, map and scenery"]
    fn import_via_character_list() -> Result<()> {
        use crate::ai2::opening::Opening;
        use crysirror_core::service::{InputFrame, buttons};
        use std::time::Duration;
        let root = std::path::PathBuf::from(std::env::var_os("ILLUSION_GMAP_DIR").unwrap());
        let read = |name: &str| std::fs::read(root.join(name));
        let map = crate::GroundMap::parse(&read("gmap04.dat")?)?;
        let mut bytes = synthetic_aid();
        let target = map.nodes()[1].position;
        for (i, v) in target.to_array().into_iter().enumerate() {
            let at = NativeSlot::PLAYER + 0x60 + 4 * i;
            bytes[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        bytes[NativeSlot::PLAYER + 0x14..NativeSlot::PLAYER + 0x18]
            .copy_from_slice(&1.25f32.to_le_bytes());
        let mut boot = Opening::load(
            &read("AI2_07_00.pp")?,
            &read("AI2_03_01.pp")?,
            &read("AI2_03_00.pp")?,
        )?;
        boot.set_checkpoint(NativeSlot::parse(&bytes)?.waypoint(&map)?)?;
        let dt = Duration::from_millis(16);
        for (k, screen) in [
            (buttons::ESCAPE, "title"),
            (buttons::DOWN, "title"),
            (buttons::ENTER, "load"),
            (buttons::ENTER, "game"),
        ] {
            boot.step(
                InputFrame {
                    buttons_pressed: k,
                    ..Default::default()
                },
                dt,
            )?;
            assert_eq!(boot.screen(), screen);
        }
        let resume = boot.resume().context("missing AID resume")?;
        assert_eq!(boot.profile().names(), ["あ", "いあ"]);
        let mut player = Player::open(read("AI2_01.pp")?, resume.area, map)?;
        player.restore_waypoint(resume.node.into(), resume.yaw)?;
        assert_eq!(player.position(), target.to_array());
        assert_eq!(player.yaw(), 1.25);
        assert!(player.step(InputFrame::default(), dt)?.is_some());
        Ok(())
    }
}
