//! Pictures of the interface: loaded once, shared by the parts that show them,
//! and given back when no part and no layer holds them any more.
use super::super::{
    Canvas, Desk, Outcome,
    fonts::{Block, Fonts, Setting},
};
use super::{flash::Movie, flat::Open as FlatFile};
use crate::assets::Class;
use anyhow::Result;
use crysirror_core::image_processing::{ImageResource, RgbaImage};
use std::{
    any::Any,
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Weak},
};

/// Behind the numbers of all other pictures of this engine.
const FIRST: u32 = 0x4400_0000;

/// How many pixels are kept beside those that show.
const RECENT: u64 = 8 << 20;

/// A picture that the scene can show.
#[derive(Debug)]
pub(super) struct Shown {
    pub(super) path: String,
    pub(super) size: [u32; 2],
    /// Its pixels, unless they come from a film.
    pub(super) image: Option<Arc<dyn ImageResource>>,
}
impl Shown {
    pub(super) fn canvas(&self) -> Result<Option<Canvas>> {
        self.image
            .as_ref()
            .map(|i| Canvas::from_resource(i.as_ref()))
            .transpose()
    }
}
impl PartialEq for Shown {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
    }
}
/// A text that was drawn.
#[derive(Clone, Debug, Default)]
pub(super) struct Drawn {
    pub(super) picture: Option<Arc<Shown>>,
    pub(super) offset: [i32; 2],
    pub(super) size: [i32; 2],
}

/// Something that a call loads.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Want {
    Cg(i32),
    Pixels(i32),
    Saved(Vec<u8>),
    Text(Setting),
    Letters(Setting),
    Flat(i32),
    FlatCg(i32, usize),
    Flash(i32),
    Activity(i32),
}

#[derive(Default)]
pub(super) struct Shelf {
    count: u32,
    published: Vec<(String, Weak<Shown>)>,
    cgs: BTreeMap<i32, Weak<Shown>>,
    /// The pictures loaded last, since scripts take the same few again and again.
    recent: VecDeque<Arc<Shown>>,
    pub(super) flats: BTreeMap<i32, Weak<FlatFile>>,
    pub(super) flashes: BTreeMap<i32, Weak<Movie>>,
    /// What the call in progress has loaded. A call that waits begins again from
    /// its first line and finds here what it has.
    fetched: Vec<(Want, Arc<dyn Any + Send + Sync>)>,
}
impl Shelf {
    /// Loads something once in a call. `get` must not load anything itself with
    /// this function after it has waited for something else.
    pub(super) fn once<T: Send + Sync + 'static>(
        &mut self,
        desk: &mut Desk<'_>,
        want: Want,
        get: impl FnOnce(&mut Self, &mut Desk<'_>) -> Outcome<T>,
    ) -> Outcome<Arc<T>> {
        let known = self
            .fetched
            .iter()
            .find(|(w, _)| *w == want)
            .map(|(_, got)| got.clone());
        if let Some(got) = known.and_then(|got| got.downcast().ok()) {
            return Ok(got);
        }
        let got = Arc::new(get(self, desk)?);
        desk.over_again();
        self.fetched.push((want, got.clone()));
        Ok(got)
    }
    /// The call is done; what no part took is let go.
    pub(super) fn finish(&mut self) {
        self.fetched.clear();
    }
    pub(super) fn show(
        &mut self,
        desk: &mut Desk<'_>,
        image: Arc<dyn ImageResource>,
    ) -> Result<Arc<Shown>> {
        self.count += 1;
        let id = FIRST + self.count % 0x00ff_ffff;
        let published = desk
            .host
            .publish_image_resource(desk.owner, id, image.clone())?;
        let path = published.path.relative().to_owned();
        let shown = Arc::new(Shown {
            path: path.clone(),
            size: published.size,
            image: Some(image),
        });
        self.published.push((path, Arc::downgrade(&shown)));
        Ok(shown)
    }
    pub(super) fn show_canvas(
        &mut self,
        desk: &mut Desk<'_>,
        canvas: Canvas,
    ) -> Result<Arc<Shown>> {
        let image = RgbaImage::new(desk.owner, canvas.size, canvas.pixels.into())?;
        self.show(desk, Arc::new(image))
    }
    /// Gives back the pictures that nobody holds.
    pub(super) fn sweep(&mut self, desk: &mut Desk<'_>) -> Result<()> {
        let mut kept = Vec::with_capacity(self.published.len());
        for (path, picture) in std::mem::take(&mut self.published) {
            if picture.strong_count() > 0 {
                kept.push((path, picture));
            } else {
                desk.host.release_image_resource(desk.owner, &path)?;
            }
        }
        self.published = kept;
        self.cgs.retain(|_, p| p.strong_count() > 0);
        self.flats.retain(|_, p| p.strong_count() > 0);
        self.flashes.retain(|_, p| p.strong_count() > 0);
        Ok(())
    }
    /// Lets go what was loaded so far, except the file that says what else to load.
    pub(super) fn forget_pixels(&mut self) {
        self.fetched
            .retain(|(want, _)| matches!(want, Want::Activity(_)));
    }
    pub(super) fn paths(&self) -> impl Iterator<Item = &String> {
        self.published.iter().map(|(path, _)| path)
    }

    /// A picture of the game by its number.
    pub(super) fn cg(&mut self, desk: &mut Desk<'_>, number: i32) -> Outcome<Option<Arc<Shown>>> {
        if let Some(picture) = self.cgs.get(&number).and_then(Weak::upgrade) {
            return Ok(Some(picture));
        }
        let got = self.once(desk, Want::Cg(number), |shelf, desk| {
            let Some(file) = desk.numbered(Class::Cg, number)? else {
                log::warn!("System4 parts: there is no picture {number}");
                return Ok(None);
            };
            let Some(image) = desk.decoded(&file)? else {
                return Ok(None);
            };
            let shown = shelf.show(desk, image)?;
            shelf.cgs.insert(number, Arc::downgrade(&shown));
            Ok(Some(shown))
        })?;
        if let Some(picture) = got.as_ref() {
            self.recent.push_back(picture.clone());
            let area = |p: &Arc<Shown>| u64::from(p.size[0]) * u64::from(p.size[1]);
            while self.recent.iter().map(area).sum::<u64>() > RECENT {
                self.recent.pop_front();
            }
        }
        Ok(got.as_ref().clone())
    }
    /// The pixels of a picture of the game, for one that is put together from it.
    pub(super) fn pixels(
        &mut self,
        desk: &mut Desk<'_>,
        number: i32,
    ) -> Outcome<Option<Arc<Canvas>>> {
        let got = self.once(desk, Want::Pixels(number), |_, desk| {
            let Some(file) = desk.numbered(Class::Cg, number)? else {
                return Ok(None);
            };
            Ok(desk.decode(&file)?.map(Arc::new))
        })?;
        Ok(got.as_ref().clone())
    }
    /// A picture in the save folder.
    pub(super) fn saved(
        &mut self,
        desk: &mut Desk<'_>,
        name: &[u8],
    ) -> Outcome<Option<Arc<Shown>>> {
        let got = self.once(desk, Want::Saved(name.to_vec()), |shelf, desk| {
            let Some(file) = desk.named_file(name)? else {
                return Ok(None);
            };
            let Some(image) = desk.decoded(&file)? else {
                return Ok(None);
            };
            Ok(Some(shelf.show(desk, image)?))
        })?;
        Ok(got.as_ref().clone())
    }
    pub(super) fn text(
        &mut self,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
        setting: &Setting,
    ) -> Outcome<Drawn> {
        if setting.text.is_empty() {
            return Ok(Drawn::default());
        }
        let got = self.once(desk, Want::Text(setting.clone()), |shelf, desk| {
            let block = fonts.block(desk, setting.clone())?;
            let picture = block
                .picture
                .map(|p| shelf.show_canvas(desk, p))
                .transpose()?;
            Ok(Drawn {
                picture,
                offset: block.offset,
                size: block.size,
            })
        })?;
        Ok(got.as_ref().clone())
    }
    /// A text as pixels, to be laid over a picture.
    pub(super) fn letters(
        &mut self,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
        setting: &Setting,
    ) -> Outcome<Arc<Block>> {
        self.once(desk, Want::Letters(setting.clone()), |_, desk| {
            fonts.block(desk, setting.clone())
        })
    }
}

/// The number of a file that a script names, when there is such a file.
pub(super) fn find(desk: &Desk<'_>, class: Class, name: &[u8]) -> Result<Option<i32>> {
    let Some(assets) = desk.bridge.assets.as_ref().filter(|_| !name.is_empty()) else {
        return Ok(None);
    };
    let name = desk.code_page().readable(name);
    let Some(number) = assets.number(class, &name) else {
        return Ok(None);
    };
    exists(desk, class, number)
}
pub(super) fn exists(desk: &Desk<'_>, class: Class, number: i32) -> Result<Option<i32>> {
    let assets = desk.bridge.assets.as_ref();
    Ok(assets
        .map(|a| a.path(class, number))
        .transpose()?
        .flatten()
        .map(|_| number))
}
