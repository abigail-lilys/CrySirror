// SPDX-License-Identifier: MPL-2.0
//! Native data from the BCAS20097 01.00 disc build. retail runtime.
#![forbid(unsafe_code)]
#[cfg(feature = "runtime")]
pub use adapter::register;
pub use adapter::{Config, ENGINE_ID, Uc1Speech};
pub mod adapter;
pub mod anim;
pub mod anim_sets;
pub mod anim_state;
pub mod anim_tree;
mod camera_rail;
mod train_replay;
pub mod camera_settings;
pub mod characters;
pub mod collision;
pub mod prop_motion;
pub mod combat;
mod grenade_director;
mod journal;
pub mod combo;
mod paired;
pub mod dc;
pub mod cutscene;
pub mod follow;
pub mod game;
pub mod ground;
pub mod native_names;
pub mod script;
pub mod ss;
pub mod task;
pub mod uc1_anim;
mod uc1_player_graph;
mod uc1_idle_turn_pose;
pub mod uc1_npc;
mod uc3_npc_demeanor;
mod uc3_movement_profile;
mod uc2_script_turn;
mod uc2_script_walk;
mod uc1_weapons;
mod uc1_jungle_treasure;
mod uc1_low_treasure_action;
mod uc1_aimed_fire;
mod uc1_capsule;
mod uc1_aim_settings;
mod uc1_aim_camera;
pub mod uc1_encounter;
mod uc1_amazon_intro;
mod uc1_amazon_patrol;
mod uc1_flashlight;
mod uc1_temple_fire;
mod uc1_temple_light;
mod uc1_temple_props;
mod uc1_temple_scaffold;
mod uc1_temple_bat;
pub mod uc1_state_object;
mod uc1_region;
#[doc(hidden)]
pub mod uc1_camera;
pub mod geometry;
pub mod hud;
mod uc1_ammo_hud;
mod uc1_reticle;

pub mod menu;
mod menu_font;
mod subtitles;
pub mod mesh;
pub mod nav;
pub mod npc;
pub mod package;
pub mod pad;
pub mod particle;
mod uc1_particles;
pub mod player;
pub mod probes;
pub mod region;
pub mod render_settings;
pub mod title_glow;

pub mod rsx;
pub mod save;
pub mod scene;
pub mod joint_rig;
pub mod skeleton;
pub mod sound;
mod motion_sound;
mod soundtrack;
pub mod texture;
pub mod trigger;
pub mod vehicle;
mod vision;
pub mod title;
pub mod vox;
pub mod water;
mod water_program;
mod uc1_sky;
mod uc1_post_motion;
mod weather;
mod snow_contact;
mod gadget;
mod character_physics;
mod external_legs;
mod snow_surface;
mod precipitation;
mod precip_spu;
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Debug)]
pub struct Level {
    pub id: String,
    pub packages: Vec<String>,
    pub actors: Vec<String>,
    pub sound_banks: Vec<String>,
    pub caches: Vec<String>,
    /// UC3: particle DC modules the level loads.
    pub particle_modules: Vec<String>,
    /// UC3: DC modules (script symbols) the level loads.
    pub symbols: Vec<String>,
}

/// Read a level manifest (`pak19.txt`, `pak22.txt`, `pak23.txt`). Preserve the order and multiplicity of each resource list.
/// IDs identify levels independently of display names or paths in a host filesystem.
pub fn levels(text: &str) -> Result<BTreeMap<String, Level>> {
    ensure!(text.len() <= 4 * 1024 * 1024, "ND level manifest size");
    let mut result = BTreeMap::new();
    let mut ids = BTreeSet::new();
    let mut current = None;
    for line in text.lines() {
        ensure!(line.len() <= 1024, "ND level directive length");
        // UC3 separates some arguments with more than one space.
        let (directive, value) = line
            .split_once(' ')
            .map(|(d, v)| (d, v.trim_start_matches(' ')))
            .context("missing level directive argument")?;
        // UC3 has one `cache` line without a level.
        if directive == "cache" && value.is_empty() {
            continue;
        }
        // UC3 `symbol`s are DC names (`*air-rs-sunrise*`), never paths.
        let extra: &[u8] = if directive == "symbol" { b"-_.*" } else { b"-_." };
        ensure!(
            !value.is_empty()
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
                && value != "."
                && value != "..",
            "invalid level resource name"
        );
        if directive == "level-name" {
            ensure!(
                result.len() < 65536 && !result.contains_key(value),
                "duplicate or excessive ND levels"
            );
            result.insert(value.to_owned(), Level::default());
            current = Some(value);
            continue;
        }
        let level = result
            .get_mut(current.context("ND directive before level-name")?)
            .context("missing ND level")?;
        match directive {
            "level-id" => {
                ensure!(
                    level.id.is_empty() && ids.insert(value),
                    "duplicate ND level ID"
                );
                level.id = value.into();
            }
            "package" => level.packages.push(value.into()),
            "sound-bank" => level.sound_banks.push(value.into()),
            "actor" => level.actors.push(value.into()),
            "cache" => level.caches.push(value.into()),
            "particle-module" => level.particle_modules.push(value.into()),
            "symbol" => level.symbols.push(value.into()),
            _ => bail!("unknown ND level directive {directive}"),
        }
    }
    ensure!(
        !result.is_empty() && result.values().all(|s| !s.id.is_empty()),
        "missing ND level ID"
    );
    Ok(result)
}

/// Big-endian ID → UTF-8 string dictionary in text1.psarc. Offsets are
/// relative to the first string byte following the sorted eight-byte records.
pub struct Strings<'a> {
    entries: Vec<(u32, &'a str)>,
    first: &'a str,
}

impl<'a> Strings<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self> {
        ensure!(bytes.len() <= 8 * 1024 * 1024, "ND string table size");
        let count =
            u32::from_be_bytes(bytes.get(..4).context("short string table")?.try_into()?) as usize;
        ensure!(count <= 100_000, "ND string count");
        let end = 4 + 8 * count;
        let pool = bytes.get(end..).context("short ND string index")?;
        let pool = std::str::from_utf8(pool)?;
        ensure!(pool.ends_with('\0'), "unterminated ND string pool");
        // Cache only referenced offsets. A malicious pool of empty strings
        // must not allocate one index entry per byte.
        let mut resolved = BTreeMap::new();
        let mut entries = Vec::with_capacity(count);
        for row in bytes[4..end].chunks_exact(8) {
            let key = u32::from_be_bytes(row[..4].try_into()?);
            let at = u32::from_be_bytes(row[4..].try_into()?) as usize;
            ensure!(
                entries.last().is_none_or(|&(prev, _)| prev < key),
                "unsorted or duplicate ND string ID"
            );
            ensure!(
                at == 0 || pool.as_bytes().get(at - 1) == Some(&0),
                "invalid ND string boundary"
            );
            let text = match resolved.get(&at) {
                Some(&s) => s,
                None => {
                    let s = pool
                        .get(at..)
                        .and_then(|rest| rest.split_once('\0'))
                        .context("invalid ND string offset")?
                        .0;
                    resolved.insert(at, s);
                    s
                }
            };
            entries.push((key, text));
        }
        let first = pool.split_once('\0').context("unterminated ND pool head")?.0;
        Ok(Self {
            entries,
            first,
        })
    }
    /// Two BCUS98103 French catalogs mix otherwise valid UTF-8 with
    /// the game's ANSI œ byte. Translate only this invalid singleton;
    /// ordinary UTF-8 continuations with byte 0x9c stay untouched.
    pub(crate) fn normalize_uc1_french(bytes: &[u8]) -> Result<Option<Vec<u8>>> {
        ensure!(bytes.len() <= 8 * 1024 * 1024, "UC1 French catalog size");
        let count =
            u32::from_be_bytes(bytes.get(..4).context("short string table")?.try_into()?) as usize;
        ensure!(count <= 100_000, "UC1 French string count");
        let index_end = 4 + 8 * count;
        let pool = bytes.get(index_end..).context("short UC1 French string index")?;
        if std::str::from_utf8(pool).is_ok() {
            return Ok(None);
        }

        let mut out = bytes[..index_end].to_vec();
        let mut replacements = Vec::new();
        let mut start = 0;
        loop {
            match std::str::from_utf8(&pool[start..]) {
                Ok(tail) => {
                    out.extend_from_slice(tail.as_bytes());
                    break;
                }
                Err(err) => {
                    let at = start + err.valid_up_to();
                    ensure!(err.error_len() == Some(1) && pool.get(at) == Some(&0x9c),
                        "unknown UC1 French catalog byte at pool +{at}");
                    out.extend_from_slice(&pool[start..at]);
                    out.extend_from_slice("œ".as_bytes());
                    replacements.push(at);
                    start = at + 1;
                }
            }
        }
        for row in out[4..index_end].chunks_exact_mut(8) {
            let offset = u32::from_be_bytes(row[4..].try_into()?) as usize;
            ensure!(offset < pool.len(), "invalid UC1 French string offset");
            let added = replacements.partition_point(|&at| at < offset);
            row[4..].copy_from_slice(&u32::try_from(offset + added)?.to_be_bytes());
        }
        // Retain strict indexed boundaries/order and pool validation.
        Strings::parse(&out)?;
        Ok(Some(out))
    }

    pub fn entries(&self) -> &[(u32, &'a str)] {
        &self.entries
    }
    pub fn get(&self, id: u32) -> Option<&'a str> {
        self.entries
            .binary_search_by_key(&id, |entry| entry.0)
            .ok()
            .map(|i| self.entries[i].1)
    }

    /// Common catalog accessor 92949C. Callers decide whether a key
    /// should query at all; the raw accessor 9293B0 has no pool fallback.
    pub(crate) fn ui_string(&self, id: u32) -> &'a str {
        self.get(id).unwrap_or(self.first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn level_dependencies_preserve_repeated_cache_names() {
        let level = levels("level-name area\nlevel-id id\nactor hero\ncache a\ncache a\n")
            .unwrap()
            .remove("area")
            .unwrap();
        assert_eq!(level.id, "id");
        assert_eq!(level.caches, ["a", "a"]);
        assert!(levels("level-name area\nlevel-id id\npackage ../x").is_err());
        assert!(levels("level-name area\nlevel-id id\nlevel-name b\nlevel-id id").is_err());
        assert!(levels("other x").is_err());
    }
    #[test]
    fn uc1_french_reindexes_only_standalone_ansi_ligatures() -> Result<()> {
        let mut b = [3u32, 13, 0, 20, 2, 25, 2]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect::<Vec<_>>();
        b.extend_from_slice(b"\x9c\x00");
        // UTF-8 Ü contains a legal continuation byte 0x9c.
        b.extend_from_slice("Ü\0".as_bytes());
        assert!(Strings::parse(&b).is_err());
        let fixed = Strings::normalize_uc1_french(&b)?.context("ANSI byte")?;
        let s = Strings::parse(&fixed)?;
        assert_eq!(s.get(13), Some("œ"));
        assert_eq!(s.get(20), Some("Ü"));
        assert_eq!(s.get(25), Some("Ü")); // shared native pool location
        assert!(Strings::normalize_uc1_french(&fixed)?.is_none());
        b[28] = 0x9d;
        assert!(Strings::normalize_uc1_french(&b).is_err());
        Ok(())
    }

    #[test]
    fn localized_ids_address_exact_string_starts() {
        let mut b = [2u32, 13, 0, 20, 4]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect::<Vec<_>>();
        b.extend_from_slice("abc\0光\0".as_bytes());
        let s = Strings::parse(&b).unwrap();
        assert_eq!(s.get(20), Some("光"));
        assert_eq!(s.get(12), None);
        b[19] = 5;
        assert!(Strings::parse(&b).is_err());
        b[19] = 4;
        b[15] = 13;
        assert!(Strings::parse(&b).is_err());
    }
}
