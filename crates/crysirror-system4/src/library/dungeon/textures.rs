//! What a dungeon looks like: `.dtx` and `.dtl` picture sets, `.tes` sounds of
//! surfaces, models that stand in it and the signs of events.
use super::super::{Canvas, Desk, Outcome, Reader, solid::Texture, word};
use super::maze::Twister;
use anyhow::{Context, Result, ensure};
use crysirror_core::image_processing::ImageResource;
use std::{ops::Range, sync::Arc};

/// The kinds of pictures for the surfaces of cells.
pub(crate) const WALL: usize = 0;
pub(crate) const FLOOR: usize = 1;
pub(crate) const CEILING: usize = 2;
pub(crate) const STAIRS: usize = 3;
pub(crate) const DOOR: usize = 4;
pub(crate) const SKY: usize = 5;
pub(crate) const SHADE: usize = 6;
const KINDS: usize = 7;
/// A `.dtl` has as many pictures of each kind as there are shades.
const DTL_COLUMNS: usize = 46;

/// The pictures of a set by kind and number, still packed.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Sheet {
    bytes: Arc<Vec<u8>>,
    places: [Vec<Option<Range<usize>>>; KINDS],
}
impl Sheet {
    pub(crate) fn dtx(bytes: Arc<Vec<u8>>) -> Result<Self> {
        let mut r = Reader::new(&bytes);
        let version = r
            .magic(b"DTEX")
            .and_then(|()| r.int())
            .context("this is no set of dungeon pictures")?;
        let rows = Self::rows(&mut r).context("a set of dungeon pictures is cut off")?;
        let mut places: [Vec<_>; KINDS] = Default::default();
        for (n, row) in rows.into_iter().enumerate() {
            let kind = match (version, n) {
                (_, 0..=5) => n,
                (0, 6) | (1, 7) => SHADE,
                _ => continue,
            };
            places[kind] = row;
        }
        ensure!(
            (0..=1).contains(&version),
            "dungeon pictures of version {version}"
        );
        Ok(Self { bytes, places })
    }
    fn rows(r: &mut Reader<'_>) -> Option<Vec<Vec<Option<Range<usize>>>>> {
        let (rows, columns) = (r.items(4)?, r.int()?);
        (0..rows)
            .map(|_| {
                let items = r.items(4)?;
                (items as i32 == columns).then_some(())?;
                (0..items).map(|_| Self::item(r)).collect()
            })
            .collect()
    }
    /// `Some(None)` for a picture that was left out.
    fn item(r: &mut Reader<'_>) -> Option<Option<Range<usize>>> {
        let size = usize::try_from(r.int()?).ok()?;
        let from = r.at;
        r.take(size)?;
        Some((size > 0).then_some(from..from + size))
    }
    /// One of many sets in a file, which a seed chooses.
    pub(crate) fn dtl(bytes: Arc<Vec<u8>>, seed: u32) -> Option<Self> {
        let mut r = Reader::new(&bytes);
        r.magic(b"DTL\0")?;
        let (version, sets) = (r.int()?, r.items(4)?);
        if version != 0 || !(2..=1000).contains(&sets) {
            return None;
        }
        let offsets = (0..sets)
            .map(|i| word(&bytes, 12 + i * 4))
            .collect::<Option<Vec<_>>>()?;
        if offsets[1..].iter().all(|n| *n == 0) {
            return None;
        }
        let mut rng = Twister::new(seed);
        r.at = loop {
            let offset = offsets[rng.next() as usize % (sets - 1) + 1];
            if offset != 0 {
                break offset as usize;
            }
        };
        if r.at > bytes.len() {
            return None;
        }
        let mut places: [Vec<_>; KINDS] = Default::default();
        for kind in [WALL, FLOOR, CEILING, SHADE] {
            let items = r.items(4)?;
            let row = (0..items)
                .map(|_| Self::item(&mut r))
                .collect::<Option<Vec<_>>>()?;
            places[kind] = row.into_iter().take(DTL_COLUMNS).collect();
        }
        Some(Self { bytes, places })
    }
    fn files(&self) -> impl Iterator<Item = Option<&[u8]>> {
        self.places
            .iter()
            .flatten()
            .map(|place| place.clone().and_then(|p| self.bytes.get(p)))
    }
}

/// The sound of each picture, by kind and number.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sounds {
    columns: usize,
    numbers: Vec<i32>,
}
impl Sounds {
    pub(crate) fn parse(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader::new(bytes);
        r.magic(b"TES\0\0\0\0\0")?;
        let (columns, rows) = (
            usize::try_from(r.int()?).ok()?,
            usize::try_from(r.int()?).ok()?,
        );
        let count = columns.checked_mul(rows).filter(|n| n * 4 <= bytes.len())?;
        Some(Self {
            columns,
            numbers: (0..count).map(|_| r.int()).collect::<Option<_>>()?,
        })
    }
    pub(crate) fn get(&self, kind: i32, number: i32) -> i32 {
        let place = usize::try_from(kind)
            .ok()
            .zip(usize::try_from(number).ok().filter(|n| *n < self.columns));
        place
            .and_then(|(kind, n)| self.numbers.get(kind * self.columns + n))
            .copied()
            .unwrap_or(-1)
    }
}

/// Models of a `PolyObj.lin`, their pictures still packed.
#[derive(Debug, Default)]
pub(crate) struct Things {
    bytes: Arc<Vec<u8>>,
    pictures: Vec<Range<usize>>,
    pub(crate) models: Vec<Option<Model>>,
}
/// Triangles for each of its pictures: place and place in the picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Model {
    pub(crate) parts: Vec<(usize, Vec<[[f32; 5]; 3]>)>,
}
impl Things {
    pub(crate) fn parse(bytes: Arc<Vec<u8>>) -> Option<Self> {
        let mut r = Reader::new(&bytes);
        r.magic(b"POL\0\0\0\0\0")?;
        let mut places = || {
            (0..r.items(8)?)
                .map(|_| {
                    let (from, size) = (r.int()? as u32 as usize, r.int()? as u32 as usize);
                    let end = from.checked_add(size).filter(|end| *end <= bytes.len())?;
                    Some(from..end)
                })
                .collect::<Option<Vec<_>>>()
        };
        let (pictures, models) = (places()?, places()?);
        let models = models
            .into_iter()
            .map(|place| Model::parse(&bytes[place], pictures.len()))
            .collect();
        Some(Self {
            bytes: bytes.clone(),
            pictures,
            models,
        })
    }
}
impl Model {
    fn parse(bytes: &[u8], pictures: usize) -> Option<Self> {
        let mut r = Reader::new(bytes);
        r.text()?;
        r.magic(b"POO\0\0\0\0\0")?;
        let used = r.items(4)?;
        let mut parts = Vec::with_capacity(used);
        for _ in 0..used {
            let picture = usize::try_from(r.int()?).ok().filter(|n| *n < pictures)?;
            parts.push((picture, Vec::new()));
        }
        let float =
            |r: &mut Reader<'_>| Some(f32::from_bits(r.int()? as u32)).filter(|n| n.is_finite());
        for _ in 0..r.items(8)? {
            let corners =
                (0..r.items(12)?).map(|_| Some([float(&mut r)?, float(&mut r)?, float(&mut r)?]));
            let corners = corners.collect::<Option<Vec<_>>>()?;
            for _ in 0..r.items(40)? {
                let part = usize::try_from(r.int()?).ok()?;
                let index = [r.int()?, r.int()?, r.int()?];
                let mut places = [[0.; 2]; 3];
                for uv in places.iter_mut().flatten() {
                    *uv = float(&mut r)?;
                }
                // The files count depth forwards and turn the other way round.
                let mut triangle = [[0.; 5]; 3];
                for (to, i) in triangle.iter_mut().zip([0, 2, 1]) {
                    let [x, y, z] = *corners.get(usize::try_from(index[i]).ok()?)?;
                    *to = [x, y, -z, places[i][0], places[i][1]];
                }
                parts.get_mut(part)?.1.push(triangle);
            }
        }
        Some(Self { parts })
    }
}

/// Everything unpacked, ready to be drawn.
#[derive(Debug, Default)]
pub(crate) struct Look {
    pub(crate) surfaces: [Vec<Option<Texture>>; KINDS],
    pub(crate) signs: Vec<Option<Texture>>,
    pub(crate) things: Vec<Option<Texture>>,
    pub(crate) models: Vec<Option<Model>>,
}
impl Look {
    pub(crate) fn surface(&self, kind: usize, number: i32) -> Option<&Texture> {
        self.surfaces[kind]
            .get(usize::try_from(number).ok()?)?
            .as_ref()
    }
    /// Unpacks the pictures. `signs` is an `.alk` archive.
    pub(crate) fn load(
        desk: &mut Desk<'_>,
        sheet: &Sheet,
        signs: Option<&[u8]>,
        things: &Arc<Things>,
    ) -> Outcome<Arc<Self>> {
        let signs = signs.map(members).transpose()?.unwrap_or_default();
        let counts = [
            sheet.places.iter().map(Vec::len).sum(),
            signs.len(),
            things.pictures.len(),
        ];
        let of_things = things.pictures.iter().map(|p| things.bytes.get(p.clone()));
        let files = sheet
            .files()
            .chain(signs)
            .chain(of_things)
            .collect::<Vec<_>>();
        let pictures = desk.decoded_all(&files)?;
        let rows = sheet.places.each_ref().map(Vec::len);
        let things = things.clone();
        desk.work(move |cancel| {
            let mut pictures = pictures.into_iter();
            let mut some = |n: usize, plain: bool| {
                let texture = |picture: Option<Arc<dyn ImageResource>>| {
                    cancel.check()?;
                    let canvas = picture
                        .map(|p| Canvas::from_resource(p.as_ref()))
                        .transpose()?;
                    canvas
                        .map(|c| {
                            if plain {
                                Ok(Texture::plain(c))
                            } else {
                                Texture::new(c)
                            }
                        })
                        .transpose()
                };
                pictures
                    .by_ref()
                    .take(n)
                    .map(texture)
                    .collect::<Result<Vec<_>>>()
            };
            let mut surfaces: [Vec<_>; KINDS] = Default::default();
            for (kind, n) in rows.into_iter().enumerate() {
                surfaces[kind] = some(n, kind == SKY)?;
            }
            let (signs, pictures) = (some(counts[1], false)?, some(counts[2], false)?);
            Ok(Self {
                surfaces,
                signs,
                things: pictures,
                models: things.models.clone(),
            })
        })
    }
}
pub(crate) fn members(archive: &[u8]) -> Result<Vec<Option<&[u8]>>> {
    let limits = crysirror_resource::DecodeLimits {
        max_entry_size: super::super::FILE_LIMIT,
        ..Default::default()
    };
    crysirror_formats_arc::alk::members(archive, &limits)
}
/// A member of `DungeonData.dlf`, which has places for 100 dungeons of three files.
pub(crate) fn dlf_member(archive: &[u8], number: i32) -> Option<&[u8]> {
    if archive.get(..8) != Some(b"DLF\0\0\0\0\0") {
        return None;
    }
    let at = 8 + usize::try_from(number).ok().filter(|n| *n < DLF_ENTRIES)? * 8;
    let (from, size) = (word(archive, at)? as usize, word(archive, at + 4)? as usize);
    archive
        .get(from..from.checked_add(size)?)
        .filter(|_| from != 0)
}
const DLF_ENTRIES: usize = 300;
