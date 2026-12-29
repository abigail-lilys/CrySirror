// SPDX-License-Identifier: MPL-2.0
// Behaviour reference: wamsoft/richtext f5264691 FontManager, FontFace and TextStyle.
//! Registered faces, fallback collections and the text style. Faces are
//! engine font-library aliases; this module never reads font files itself.
use anyhow::{Result, bail, ensure};
use crysirror_core::{service::FontLibrary, vector_scene::PathCommand};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};

/// One face of a registered font, as published by the engine font library.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub alias: String,
    /// Family, full and PostScript names recorded by the font.
    pub names: Vec<String>,
    pub weight: u16,
    pub italic: bool,
    /// Instance coordinates of a registered variable face (`wght`, `ital`).
    pub variations: Vec<([u8; 4], f32)>,
    /// `wdth` axis range, when the face has one.
    pub width_axis: Option<(f32, f32)>,
}

/// One face of a family chosen for a style, with the synthesis the
/// original applies when the face is lighter or upright.
#[derive(Clone, Debug)]
pub struct Faked {
    pub face: Arc<Face>,
    pub fake_bold: bool,
    pub fake_italic: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Family(pub Vec<Arc<Face>>);

impl Family {
    /// minikin FontFamily::getClosestMatch and computeFakery.
    pub fn closest(&self, weight: u16, italic: bool) -> Option<Faked> {
        let score = |f: &Face| {
            if f.weight == weight && f.italic == italic {
                return 0;
            }
            (i32::from(f.weight / 100) - i32::from(weight / 100)).abs() + if f.italic != italic { 2 } else { 0 }
        };
        let mut best = self.0.first()?;
        for f in &self.0[1..] {
            if score(f) < score(best) {
                best = f;
            }
        }
        Some(Faked {
            face: best.clone(),
            fake_bold: weight >= 600 && i32::from(weight) - i32::from(best.weight) >= 200,
            fake_italic: italic && !best.italic,
        })
    }
}

/// Ordered fallback list of families.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Collection(pub Vec<Family>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Bidi {
    Ltr = 0,
    Rtl = 1,
    #[default]
    DefaultLtr = 2,
    DefaultRtl = 3,
    ForceLtr = 4,
    ForceRtl = 5,
}

impl Bidi {
    pub fn from_i64(v: i64) -> Result<Self> {
        Ok(match v {
            0 => Self::Ltr,
            1 => Self::Rtl,
            2 => Self::DefaultLtr,
            3 => Self::DefaultRtl,
            4 => Self::ForceLtr,
            5 => Self::ForceRtl,
            _ => bail!("bidi mode {v}"),
        })
    }

    /// minikin::isRtl: the run direction used while measuring.
    pub fn is_rtl(self) -> bool {
        matches!(self, Self::Rtl | Self::ForceRtl)
    }
}

/// Logical text style (TextStyle.hpp); sizes are pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub collection: Option<Arc<Collection>>,
    pub font_size: f32,
    pub weight: u16,
    pub italic: bool,
    /// In em.
    pub letter_spacing: f32,
    /// In pixels, added to word spaces.
    pub word_spacing: f32,
    pub locale: u32,
    /// Percent of the normal width (`wdth` axis or a synthetic scale).
    pub font_width: f32,
    pub scale_x: f32,
    pub skew_x: f32,
    pub bidi: Bidi,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            collection: None,
            font_size: 16.,
            weight: 400,
            italic: false,
            letter_spacing: 0.,
            word_spacing: 0.,
            locale: 0,
            font_width: 100.,
            scale_x: 1.,
            skew_x: 0.,
            bidi: Bidi::DefaultLtr,
        }
    }
}

/// Font face extents in pixels: ascent is negative, descent positive.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Extent {
    pub ascent: f32,
    pub descent: f32,
}

impl Extent {
    pub fn extend(&mut self, o: Extent) {
        self.ascent = self.ascent.min(o.ascent);
        self.descent = self.descent.max(o.descent);
    }
}

type OutlineKey = (String, u32, u32, Vec<u32>);

/// FontManager: registered names, named collections and locales, plus the
/// engine font library used for shaping, metrics and outlines.
pub struct Fonts {
    pub lib: Arc<dyn FontLibrary>,
    fonts: BTreeMap<String, Vec<Arc<Face>>>,
    collections: BTreeMap<String, Arc<Collection>>,
    locales: Vec<String>,
    extents: Mutex<HashMap<(String, u32), Extent>>,
    outlines: Mutex<(HashMap<OutlineKey, Arc<Vec<PathCommand>>>, usize)>,
    coverage: Mutex<HashMap<(String, u32), bool>>,
}

const OUTLINE_CACHE_COMMANDS: usize = 1 << 21;

impl Fonts {
    pub fn new(lib: Arc<dyn FontLibrary>) -> Self {
        Self {
            lib,
            fonts: BTreeMap::new(),
            collections: BTreeMap::new(),
            locales: Vec::new(),
            extents: Mutex::default(),
            outlines: Mutex::default(),
            coverage: Mutex::default(),
        }
    }

    /// registerFont: replaces every face registered under `name`.
    pub fn register(&mut self, name: &str, face: Face) {
        self.fonts.insert(name.to_owned(), vec![Arc::new(face)]);
    }

    /// registerVariableFont: adds one weight/italic instance under `name`.
    pub fn register_variable(&mut self, name: &str, mut face: Face, weight: u16, italic: bool) -> Result<()> {
        let axes = self.lib.variations(&face.alias)?;
        ensure!(!axes.axes.is_empty(), "font {name:?} is not a variable font");
        face.variations.push((*b"wght", f32::from(weight)));
        if italic {
            face.variations.push((*b"ital", 1.));
        }
        face.weight = weight;
        face.italic = italic;
        self.fonts.entry(name.to_owned()).or_default().push(Arc::new(face));
        Ok(())
    }

    pub fn unregister(&mut self, name: &str) -> bool {
        self.fonts.remove(name).is_some()
    }

    fn matches(face: &Face, query: &str) -> bool {
        face.names.iter().any(|n| n == query)
    }

    /// createCollection: names are registered names, else family or
    /// "family style" names of any registered face. Unknown names are skipped.
    pub fn create_collection(&self, names: &[String]) -> Option<Arc<Collection>> {
        let mut families = Vec::new();
        for name in names {
            let faces: Vec<Arc<Face>> = match self.fonts.get(name) {
                Some(f) if !f.is_empty() => f.clone(),
                _ => self.fonts.values().flatten().filter(|f| Self::matches(f, name)).cloned().collect(),
            };
            if faces.is_empty() {
                log::warn!("richtext: font not found: {name}");
                continue;
            }
            families.push(Family(faces));
        }
        (!families.is_empty()).then(|| Arc::new(Collection(families)))
    }

    pub fn register_collection(&mut self, name: &str, fonts: &[String]) -> bool {
        match self.create_collection(fonts) {
            Some(c) => {
                self.collections.insert(name.to_owned(), c);
                true
            }
            None => false,
        }
    }

    pub fn collection(&self, name: &str) -> Option<Arc<Collection>> {
        self.collections.get(name).cloned()
    }

    pub fn unregister_collection(&mut self, name: &str) -> bool {
        self.collections.remove(name).is_some()
    }

    /// A named collection, else a one-family collection of that font.
    pub fn face_collection(&self, name: &str) -> Option<Arc<Collection>> {
        self.collection(name).or_else(|| self.create_collection(&[name.to_owned()]))
    }

    /// registerLocale: stable non-zero identifiers.
    pub fn register_locale(&mut self, locale: &str) -> u32 {
        if let Some(i) = self.locales.iter().position(|l| l == locale) {
            return i as u32 + 1;
        }
        self.locales.push(locale.to_owned());
        self.locales.len() as u32
    }

    /// getLocaleId: zero when the locale was never registered.
    pub fn locale_id(&self, locale: &str) -> u32 {
        self.locales.iter().position(|l| l == locale).map_or(0, |i| i as u32 + 1)
    }

    pub fn locale(&self, id: u32) -> Option<&str> {
        id.checked_sub(1).and_then(|i| self.locales.get(i as usize)).map(String::as_str)
    }

    /// GetFontExtent: hhea ascender/descender at `size` pixels per em.
    pub fn extent(&self, alias: &str, size: f32) -> Result<Extent> {
        let key = (alias.to_owned(), size.to_bits());
        if let Some(e) = self.extents.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return Ok(*e);
        }
        let t = self.lib.outline_text(&crysirror_core::service::ShapeRequest {
            font: alias.to_owned(),
            size,
            text: String::new(),
            direction: crysirror_core::service::ShapeDirection::LeftToRight,
            variations: Vec::new(),
            features: Vec::new(),
        })?;
        let e = Extent { ascent: -t.ascent, descent: t.descent };
        self.extents.lock().unwrap_or_else(|e| e.into_inner()).insert(key, e);
        Ok(e)
    }

    /// Whether the face maps the character (cmap coverage).
    pub fn covers(&self, alias: &str, c: char) -> bool {
        let key = (alias.to_owned(), c as u32);
        if let Some(&v) = self.coverage.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return v;
        }
        let v = self.lib.glyph_id(alias, c).is_ok_and(|g| g != 0);
        let mut map = self.coverage.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 1 << 16 {
            map.clear();
        }
        map.insert(key, v);
        v
    }

    /// Cached glyph outline in pixels (y down, baseline origin).
    pub fn outline(&self, face: &Face, size: f32, glyph: u32, variations: &[([u8; 4], f32)]) -> Result<Arc<Vec<PathCommand>>> {
        let key = (
            face.alias.clone(),
            glyph,
            size.to_bits(),
            variations.iter().flat_map(|(t, v)| [u32::from_le_bytes(*t), v.to_bits()]).collect(),
        );
        if let Some(o) = self.outlines.lock().unwrap_or_else(|e| e.into_inner()).0.get(&key) {
            return Ok(o.clone());
        }
        let o = Arc::new(self.lib.glyph_outline(&face.alias, size, glyph, variations)?);
        let mut cache = self.outlines.lock().unwrap_or_else(|e| e.into_inner());
        if cache.1 + o.len() > OUTLINE_CACHE_COMMANDS {
            *cache = Default::default();
        }
        cache.1 += o.len();
        cache.0.insert(key, o.clone());
        Ok(o)
    }
}
