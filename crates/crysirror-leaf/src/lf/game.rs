// SPDX-License-Identifier: MPL-2.0
//! A game of the older generation: its files by the names that scripts use, and what its
//! program knows.

use super::{program::Program, tables::Tables, text::Names};
use crate::{
    animation::Animation,
    engine::Voice,
    files::{Files, Store},
    image::{self, Curves, Image},
    reel::{Film, Reader},
    resources::{self, Sound},
    scene::Asset,
};
use anyhow::{Context, Result};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, OnceLock},
};

const SCRIPTS: &str = "sdt";

/// What a game keeps in its program instead of its archives.
pub struct Profile {
    pub name: &'static str,
    /// A script that only this game has.
    pub mark: &'static str,
    /// Places of characters, from the middle of the screen.
    pub places: &'static [i32],
    /// The names of the main character: family name, given name and nickname, each with
    /// its reading.
    pub names: [&'static str; 6],
    /// First letters of the scripts of scenes to see again.
    pub replays: &'static str,
    /// Backgrounds with cherry trees: the first and last of a group of four looks, and
    /// the one for early March.
    pub cherries: &'static [(i32, i32, i32)],
    /// Number that voices of side characters have, and from which character on.
    pub others: (i32, i32),
    /// Side characters with a number of their own.
    pub own: &'static [i32],
}

pub static TO_HEART_2: Profile = Profile {
    name: "ToHeart2",
    mark: "EV_0301MORNING",
    places: &[-200, 0, 200, -240, 240, -375, 375, -500, 500],
    names: ["河野", "こうの", "貴明", "たかあき", "たか", "タカ"],
    replays: "8000",
    cherries: &[(1, 4, 78), (5, 8, 79), (34, 37, 80), (48, 51, 81)],
    others: (99, 10),
    own: &[28],
};

impl Profile {
    pub fn default_names(&self) -> Names {
        let [
            family,
            family_reading,
            given,
            given_reading,
            nick,
            nick_reading,
        ] = self.names.map(str::to_owned);
        Names {
            family,
            family_reading,
            given,
            given_reading,
            nick,
            nick_reading,
        }
    }
}

pub struct Game {
    pub store: Store,
    profile: &'static Profile,
    programs: Mutex<BTreeMap<String, Arc<Program>>>,
    tables: OnceLock<Arc<Tables>>,
    // Native bitmap records need the original pixel dimensions. A save
    // must not read an archive or decode a texture on the caller's thread.
    dimensions: Mutex<BTreeMap<(String, String), [i32; 2]>>,
    /// The film that was shown last, with its name.
    film: Mutex<Option<(String, Reader)>>,
}

/// The game in a folder; nothing for an unknown one. Reads only indices and one script.
pub fn detect(files: Box<dyn Files + Send + Sync>) -> Result<Option<(&'static Profile, Store)>> {
    let scripts = |path: &String| {
        let path = path.to_ascii_lowercase();
        path.starts_with("sdt/") || path.rsplit('/').next() == Some("sdt.pak")
    };
    if !files.paths().iter().any(scripts) {
        return Ok(None);
    }
    let store = Store::open(files)?;
    let profile = &TO_HEART_2;
    let data = store.read(SCRIPTS, &format!("{}.sdt", profile.mark))?;
    let known = data.is_some_and(|data| Program::known(&data));
    Ok(known.then_some((profile, store)))
}

impl Game {
    pub fn open(files: Box<dyn Files + Send + Sync>) -> Result<Option<Self>> {
        Ok(detect(files)?.map(|(profile, store)| Self {
            store,
            profile,
            programs: Mutex::default(),
            tables: OnceLock::new(),
            dimensions: Mutex::default(),
            film: Mutex::default(),
        }))
    }

    pub(super) fn pieces(&self) -> Vec<i32> {
        let names = self.store.names("bgm").into_iter();
        let number = |name: &str| {
            let number = name.to_ascii_lowercase();
            let number = number.strip_prefix("bgm_")?.get(..3)?.parse().ok()?;
            Some(number)
        };
        let mut pieces: Vec<i32> = names.filter_map(number).collect();
        pieces.sort_unstable();
        pieces.dedup();
        pieces
    }

    // The standalone VM and the menu must agree on native system indices.
    pub(super) fn tables(&self) -> Arc<Tables> {
        self.tables
            .get_or_init(|| {
                let known = self
                    .scripts()
                    .iter()
                    .map(|name| super::engine::scenario(name))
                    .collect();
                let music = self.pieces().into_iter().collect();
                Arc::new(Tables::find(&self.store, &music, &known))
            })
            .clone()
    }

    pub fn profile(&self) -> &'static Profile {
        self.profile
    }

    /// Nothing when there is no such script.
    pub fn program(&self, name: &str) -> Result<Option<Arc<Program>>> {
        let key = name.to_ascii_uppercase();
        let mut programs = self.programs.lock().expect("no panic with the lock");
        if let Some(program) = programs.get(&key) {
            return Ok(Some(program.clone()));
        }
        let Some(data) = self.store.read(SCRIPTS, &format!("{key}.sdt"))? else {
            return Ok(None);
        };
        let program = Arc::new(Program::parse(&key, &data)?);
        programs.insert(key, program.clone());
        Ok(Some(program))
    }

    /// The names of all scripts, without their ending and in capital letters.
    pub fn scripts(&self) -> Vec<String> {
        let names = self.store.names(SCRIPTS).into_iter();
        let names = names.map(str::to_ascii_uppercase);
        let mut names: Vec<_> = names
            .filter_map(|name| name.strip_suffix(".SDT").map(str::to_owned))
            .collect();
        names.sort();
        names.dedup();
        names
    }

    pub fn has(&self, folder: &str, name: &str) -> bool {
        self.store.has(folder, name)
    }

    pub fn animation(&self, folder: &str, name: &str) -> Result<Option<Animation>> {
        let data = self.store.read(folder, name)?;
        data.map(|data| Animation::parse(&data)).transpose()
    }

    fn curves(&self, folder: &str, name: &str) -> Result<Option<Curves>> {
        // Those of a background, for characters in front of it.
        if let Some((folder, name)) = name.split_once('/') {
            return self.curves(folder, name);
        }
        for folder in [folder, "grp"] {
            if let Some(data) = self.store.read(folder, name)? {
                let curves = Curves::parse(&data);
                return curves.with_context(|| name.to_owned()).map(Some);
            }
        }
        Ok(None)
    }

    pub(super) fn dimensions(&self, picture: &crate::stage::Picture) -> Option<[i32; 2]> {
        let key = (picture.folder.clone(), picture.name.clone());
        self.dimensions.lock().ok()?.get(&key).copied()
    }

    /// Nothing when a file is not there.
    pub fn image(&self, asset: &Asset) -> Result<Option<Image>> {
        match asset {
            Asset::Picture {
                folder,
                name,
                curves,
                key,
            } => {
                let Some(data) = self.store.read(folder, name)? else {
                    return Ok(None);
                };
                let mut image = if data.starts_with(b"BM") {
                    image::bmp(&data)?
                } else {
                    image::tga(&data)?
                };
                if let Some(key) = key {
                    image.cut(*key);
                }
                for name in curves {
                    if let Some(curves) = self.curves(folder, name)? {
                        image.grade(&curves);
                    }
                }
                self.dimensions.lock().expect("image dimensions").insert(
                    (folder.clone(), name.clone()),
                    [image.width as i32, image.height as i32],
                );
                Ok(Some(image))
            }
            Asset::Pattern {
                name,
                bright_first,
                flip,
                curves,
            } => {
                let Some(data) = self.store.read("grp", name)? else {
                    return Ok(None);
                };
                let mut image = image::mask(&data)?;
                if let Some(name) = curves
                    && let Some(curves) = self.curves("grp", name)?
                {
                    image.grade(&curves);
                }
                Ok(Some(resources::pattern(image, *bright_first, *flip)))
            }
            Asset::Reel { name, frame, key } => self.still(name, *frame as usize, *key),
            Asset::Wipe(kind) => Ok(Some(resources::wipe(*kind))),
            Asset::Grain => Ok(Some(resources::grain())),
            Asset::Flake => Ok(Some(resources::flake())),
            // Others have these pictures, and there are no letters.
            Asset::Movie { .. } | Asset::Saved(_) | Asset::Letters(_) => Ok(None),
        }
    }

    /// A film of the engine's own format.
    pub fn film(&self, name: &str) -> Result<Option<Film>> {
        self.store.read("mov", name)?.map(Film::parse).transpose()
    }

    /// A picture of a film.
    fn still(&self, name: &str, frame: usize, key: Option<[u8; 3]>) -> Result<Option<Image>> {
        let mut last = self.film.lock().expect("no panic with the lock");
        if last.as_ref().is_none_or(|(old, _)| old != name) {
            let Some(film) = self.film(name)? else {
                return Ok(None);
            };
            *last = Some((name.to_owned(), Reader::new(film)));
        }
        let Some((_, reader)) = &mut *last else {
            return Ok(None);
        };
        let mut image = reader.picture(frame)?;
        if let Some(key) = key {
            image.cut(key);
        }
        Ok(Some(image))
    }

    /// The first of these files.
    fn first(&self, folder: &str, stem: &str) -> Result<Option<Vec<u8>>> {
        for ending in ["ogg", "wav"] {
            if let Some(data) = self.store.read(folder, &format!("{stem}.{ending}"))? {
                return Ok(Some(data));
            }
        }
        Ok(None)
    }

    pub fn music(&self, piece: i32) -> Result<Option<Sound>> {
        if let Some(data) = self.first("bgm", &format!("bgm_{piece:03}_b"))? {
            let intro = self.first("bgm", &format!("bgm_{piece:03}_a"))?;
            return Ok(Some(Sound { intro, data }));
        }
        let data = self.first("bgm", &format!("bgm_{piece:03}"))?;
        Ok(data.map(|data| Sound { intro: None, data }))
    }

    pub fn sound(&self, sound: i32) -> Result<Option<Sound>> {
        let data = self.first("se", &format!("se_{sound:04}"))?;
        Ok(data.map(|data| Sound { intro: None, data }))
    }

    /// Voices have two kinds of names; those of the second kind have a negative character.
    pub fn voice_name(voice: Voice) -> String {
        let Voice { scene, line, who } = voice;
        if who >= 0 {
            return format!("K{scene:09}_{line:03}{who:03}");
        }
        let who = -1 - who;
        match line {
            0.. => format!("{scene:04}_{who:03}_{line}"),
            _ => format!("{scene:04}_{who:03}"),
        }
    }

    pub fn voice(&self, voice: Voice) -> Result<Option<Sound>> {
        let data = self.first("voice", &Self::voice_name(voice))?;
        Ok(data.map(|data| Sound { intro: None, data }))
    }

    /// The path of a movie, by its name or the start of it; the largest if it is there in
    /// several sizes.
    pub fn movie(&self, name: &str) -> Option<&str> {
        self.store.path(name).or_else(|| self.store.largest(name))
    }
}
