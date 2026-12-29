// SPDX-License-Identifier: MPL-2.0
//! The picture as a tree of layers, from back to front.

use crate::{
    bend::Bend,
    stage::{
        Bitmap, Change, Character, HEIGHT, IN_FRONT, Picture, Scene, Stage, WIDTH, Way, progress,
    },
    weather::Dot,
};

/// An image to upload.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Asset {
    Picture {
        folder: String,
        name: String,
        curves: Vec<String>,
        /// A colour that is not there.
        key: Option<[u8; 3]>,
    },
    /// A pattern for changes, brought to where dark parts come first.
    Pattern {
        name: String,
        bright_first: bool,
        flip: [bool; 2],
        /// Changes how fast the parts follow each other.
        curves: Option<String>,
    },
    /// A pattern that this crate makes, for [`Way::Wipe`].
    Wipe(u8),
    /// Specks of noise.
    Grain,
    /// The small picture that a save of the original program has, by its number.
    Saved(u32),
    /// A picture of a [`crate::reel`].
    Reel {
        name: String,
        frame: u32,
        key: Option<[u8; 3]>,
    },
    /// The picture of a running movie, by its name and a number of its own.
    Movie { name: String, number: u64 },
    /// The characters of all texts on the screen, by their cells on the font sheet.
    Letters(Vec<u16>),
    /// A soft white dot.
    Flake,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Blend {
    #[default]
    Normal,
    Add,
    Screen,
    Multiply,
    Subtract,
    Exclude,
    Difference,
    /// With white, twice the background.
    Overlay,
}

const DOUBLE: i32 = 5;
const TAKE_FROM: i32 = 7;
const DARKEN: i32 = 8;

/// How a script's number blends a slot. Two of them take a second layer, which
/// [`second`] makes.
pub fn blend(number: i32) -> Option<Blend> {
    Some(match number {
        0..=2 | 11 => Blend::Normal,
        3 => Blend::Add,
        4 => Blend::Screen,
        // Twice the product.
        DOUBLE => Blend::Multiply,
        6 => Blend::Multiply,
        // The slot without the background.
        TAKE_FROM => Blend::Difference,
        // The product with the opposite of the slot.
        DARKEN => Blend::Multiply,
        9 => Blend::Subtract,
        10 => Blend::Exclude,
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
    pub multiply: [f32; 3],
    pub add: [f32; 3],
    /// 1 leaves no colour.
    pub grey: f32,
    /// Light for dark.
    pub negative: bool,
    /// Shows only the parts of a pattern up to a brightness, with an edge so soft.
    pub pattern: Option<(Asset, f32, f32)>,
    /// Shows a [`Paint::Scene`] from other places than its own, after all else.
    pub bend: Option<Bend>,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            multiply: [1.0; 3],
            add: [0.0; 3],
            grey: 0.0,
            negative: false,
            pattern: None,
            bend: None,
        }
    }
}

impl Filter {
    /// Brightness as scripts give it: 0 is black, 128 as it is, 255 white.
    pub(crate) fn light(light: [f32; 3]) -> Self {
        Self {
            multiply: light.map(|value| (2.0 * value / 255.0).clamp(0.0, 1.0)),
            add: light.map(|value| ((2.0 * value - 256.0) / 255.0).clamp(0.0, 1.0)),
            ..Self::default()
        }
    }
}

/// A character of the font sheets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Letter {
    pub cell: u16,
    pub rect: [f32; 4],
    pub color: [u8; 4],
}

/// A character of the host's font.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub character: char,
    /// Left and top of its cell.
    pub at: [f32; 2],
    pub size: f32,
    pub width: f32,
    pub color: [u8; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Fill([u8; 3]),
    /// The part of an image, in its pixels.
    Image {
        asset: Asset,
        part: [f32; 4],
    },
    Letters(Vec<Letter>),
    Text(Vec<Glyph>),
    /// Soft dots.
    Flakes(Vec<Dot>),
    /// Layers that are put together first, on a screen of their own.
    Scene(Vec<Layer>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub rect: [f32; 4],
    /// The point that the layer turns around, and by how many degrees against the clock.
    pub turn: ([f32; 2], f32),
    pub mirror: [bool; 2],
    /// 0 to 1.
    pub opacity: f32,
    pub blend: Blend,
    pub filter: Filter,
    pub paint: Paint,
}

impl Layer {
    pub fn new(rect: [f32; 4], paint: Paint) -> Self {
        Self {
            rect,
            turn: ([0.0; 2], 0.0),
            mirror: [false; 2],
            opacity: 1.0,
            blend: Blend::Normal,
            filter: Filter::default(),
            paint,
        }
    }

    pub fn fill(rect: [f32; 4], color: [u8; 3], opacity: f32) -> Self {
        Self {
            opacity,
            ..Self::new(rect, Paint::Fill(color))
        }
    }

    /// All images of the layer and those inside of it.
    pub fn assets(&self, out: &mut Vec<Asset>) {
        out.extend(self.filter.pattern.iter().map(|(asset, ..)| asset.clone()));
        match &self.paint {
            Paint::Image { asset, .. } => out.push(asset.clone()),
            Paint::Flakes(_) => out.push(Asset::Flake),
            Paint::Scene(layers) => layers.iter().for_each(|layer| layer.assets(out)),
            Paint::Fill(_) | Paint::Letters(_) | Paint::Text(_) => {}
        }
    }
}

/// The size of an image, or nothing when it could not be loaded.
pub type Sizes<'a> = &'a dyn Fn(&Asset) -> Option<[f32; 2]>;

pub fn asset(picture: &Picture) -> Asset {
    Asset::Picture {
        folder: picture.folder.clone(),
        name: picture.name.clone(),
        curves: picture.curves.clone(),
        key: picture.key,
    }
}

pub(crate) fn image(picture: &Picture, rect: [f32; 4], part: [f32; 4], light: [i32; 3]) -> Layer {
    let asset = asset(picture);
    let mut layer = Layer::new(rect, Paint::Image { asset, part });
    layer.filter = Filter::light(light.map(|value| value as f32));
    layer.filter.grey = 1.0 - picture.chroma;
    layer
}

/// How a generation of the engine puts a stage together.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub screen: [f32; 2],
    /// Slots of a lower layer lie between the background and the characters.
    pub front: i32,
}

pub const WIDE: Frame = Frame {
    screen: [WIDTH, HEIGHT],
    front: IN_FRONT,
};

impl Frame {
    pub fn whole(&self) -> [f32; 4] {
        let [width, height] = self.screen;
        [0.0, 0.0, width, height]
    }
}

/// Place and part of a background. One that is smaller than the screen is centred; of a
/// larger one the view says what to show.
pub fn placement(
    screen: [f32; 2],
    [width, height]: [f32; 2],
    view: [f32; 4],
) -> ([f32; 4], [f32; 4]) {
    let axis = |size: f32, screen: f32, start: f32, length: f32| {
        if size < screen {
            return ((screen - size) / 2.0, size, 0.0, size);
        }
        let length = length.clamp(1.0, size);
        (0.0, screen, start.clamp(0.0, size - length), length)
    };
    let (x, w, left, across) = axis(width, screen[0], view[0], view[2]);
    let (y, h, top, down) = axis(height, screen[1], view[1], view[3]);
    ([x, y, w, h], [left, top, across, down])
}

fn character(frame: Frame, character: &Character, [width, height]: [f32; 2]) -> Layer {
    let (w, h) = (width * character.scale, height * character.scale);
    // Characters stand on the lower edge.
    let rect = [character.x - w / 2.0, frame.screen[1] - h, w, h];
    let part = [0.0, 0.0, width, height];
    let mut layer = image(&character.picture, rect, part, [character.light; 3]);
    layer.opacity = character.alpha.clamp(0, 255) as f32 / 255.0;
    layer
}

/// What a slot without an animation shows.
fn content(bitmap: &Bitmap) -> Asset {
    let name = &bitmap.picture.name;
    match (bitmap.movie, &bitmap.reel) {
        (Some(number), _) => Asset::Movie {
            name: name.clone(),
            number,
        },
        (None, Some(reel)) => reel.asset(name, bitmap.picture.key),
        (None, None) => asset(&bitmap.picture),
    }
}

/// An image of an animation, in the colours of the slot.
fn cut(bitmap: &Bitmap, image: &str) -> Picture {
    Picture {
        name: image.to_owned(),
        ..bitmap.picture.clone()
    }
}

/// The blending that an animation asks for by itself.
fn drawing(number: u16) -> i32 {
    match number {
        1 => 3,
        3 => 9,
        5 => 6,
        _ => 1,
    }
}

/// Completes the blends that one kernel of the host cannot do.
fn second(mut layer: Layer, blending: i32) -> Vec<Layer> {
    let mut white = layer.clone();
    (white.filter.multiply, white.filter.add) = ([0.0; 3], [1.0; 3]);
    white.opacity = 1.0;
    match blending {
        // The product, and then twice that.
        DOUBLE => {
            layer.opacity = 1.0;
            white.blend = Blend::Overlay;
            vec![layer, white]
        }
        // The opposite of the background, less the opposite of the slot.
        TAKE_FROM => {
            for value in layer
                .filter
                .multiply
                .iter_mut()
                .chain(&mut layer.filter.add)
            {
                *value *= layer.opacity;
            }
            // The host turns light to dark before it adds, so adding takes away.
            layer.filter.add = layer.filter.add.map(|value| -value);
            layer.filter.negative = true;
            layer.opacity = 1.0;
            layer.blend = Blend::Subtract;
            vec![white, layer]
        }
        _ => vec![layer],
    }
}

pub(crate) fn bitmap(bitmap: &Bitmap, sizes: Sizes) -> Vec<Layer> {
    let mut out = Vec::new();
    if !bitmap.shown || bitmap.alpha <= 0 {
        return out;
    }
    let [x, y] = bitmap.at;
    let mut blending = bitmap.blend;
    if let Some(playing) = &bitmap.playing {
        let Some(chip) = playing.chip() else {
            return out;
        };
        if blending == 0 {
            blending = drawing(chip.drawing);
        }
        for part in &chip.parts {
            let Some(name) = playing.animation.images.get(part.image) else {
                continue;
            };
            let picture = cut(bitmap, name);
            if sizes(&asset(&picture)).is_none() {
                continue;
            }
            let [w, h] = part.size.map(f32::from);
            let rect = [x + f32::from(part.at[0]), y + f32::from(part.at[1]), w, h];
            let from = [f32::from(part.from[0]), f32::from(part.from[1]), w, h];
            let mut layer = image(&picture, rect, from, bitmap.light);
            layer.mirror = part.mirror;
            out.push(layer);
        }
    } else if let Some([width, height]) = sizes(&content(bitmap)) {
        let part = bitmap.part.unwrap_or([0.0, 0.0, width, height]);
        let [w, h] = bitmap.size.unwrap_or([part[2], part[3]]);
        let mut layer = image(&bitmap.picture, [x, y, w, h], part, bitmap.light);
        let asset = content(bitmap);
        layer.paint = Paint::Image { asset, part };
        out.push(layer);
    }
    let ([cx, cy], zoom) = bitmap.zoom;
    for layer in &mut out {
        let [x, y, w, h] = layer.rect;
        layer.rect = [
            cx + (x - cx) * zoom,
            cy + (y - cy) * zoom,
            w * zoom,
            h * zoom,
        ];
        layer.turn = bitmap.turn;
        for (own, whole) in layer.mirror.iter_mut().zip(bitmap.mirror) {
            *own ^= whole;
        }
        layer.opacity = bitmap.alpha.min(255) as f32 / 255.0;
        layer.blend = blend(blending).unwrap_or_default();
        layer.filter.negative = blending == DARKEN;
        if blending == DARKEN {
            // The older engine does not look at the opacity.
            layer.opacity = 1.0;
        }
    }
    out.retain(|layer| layer.rect[2] >= 1.0 && layer.rect[3] >= 1.0);
    out.into_iter()
        .flat_map(|layer| second(layer, blending))
        .collect()
}

/// What a generation of the engine does with the background of a scene.
#[derive(Default)]
pub(crate) struct Backdrop<'a> {
    pub bends: &'a [Bend],
    /// Lies on it.
    pub layers: Vec<Layer>,
    /// Goes between all of that and the characters.
    pub behind: Option<&'a Layer>,
}

/// A scene without what moves over it.
pub(crate) fn parts(
    frame: Frame,
    scene: &Scene,
    now: u64,
    sizes: Sizes,
    backdrop: Backdrop,
) -> Vec<Layer> {
    let black = Layer::fill(frame.whole(), [0; 3], 1.0);
    let mut out = vec![black.clone()];
    let size = |picture: &Picture| sizes(&asset(picture));
    if let Some((back, size)) = scene.back.as_ref().and_then(|b| Some((b, size(b)?))) {
        let (rect, part) = placement(frame.screen, size, scene.view.value(now));
        let mut back = image(back, rect, part, [128; 3]);
        for (index, bend) in backdrop.bends.iter().enumerate() {
            let inside = if index == 0 {
                vec![black.clone(), back]
            } else {
                vec![back]
            };
            back = Layer::new(frame.whole(), Paint::Scene(inside));
            back.filter.bend = Some(*bend);
        }
        out.push(back);
    }
    out.extend(backdrop.layers);
    let mut bitmaps: Vec<_> = scene.bitmaps.values().collect();
    bitmaps.sort_by_key(|bitmap| bitmap.layer);
    let front = bitmaps.partition_point(|bitmap| bitmap.layer < frame.front);
    let (back, front) = bitmaps.split_at(front);
    out.extend(back.iter().flat_map(|one| bitmap(one, sizes)));
    out.extend(backdrop.behind.cloned());
    let mut characters: Vec<_> = scene.characters.iter().collect();
    characters.sort_by_key(|one| one.layer);
    for one in characters {
        out.extend(size(&one.picture).map(|size| character(frame, one, size)));
    }
    out.extend(front.iter().flat_map(|one| bitmap(one, sizes)));
    out
}

/// The whole screen, `scale` times as large around its middle.
fn scaled([width, height]: [f32; 2], scale: f32) -> [f32; 4] {
    let (w, h) = (width * scale, height * scale);
    [(width - w) / 2.0, (height - h) / 2.0, w, h]
}

/// The two scenes of a change, the one behind first.
pub(crate) fn change(
    frame: Frame,
    change: &Change,
    [mut old, mut new]: [Layer; 2],
    now: u64,
    sizes: Sizes,
) -> Vec<Layer> {
    let [width, height] = frame.screen;
    let scaled = |scale| scaled(frame.screen, scale);
    let t = progress(now, change.start, change.length);
    // Fast at first, then slower.
    let left = (1.0 - t) * (1.0 - t);
    match &change.way {
        Way::Fade => new.opacity = t,
        Way::Black => {
            old.opacity = (1.0 - 2.0 * t).max(0.0);
            new.opacity = (2.0 * t - 1.0).max(0.0);
        }
        Way::Close => {
            // First flat, then narrow.
            let [flat, narrow] = [(2.0 * t).min(1.0), (2.0 * t - 1.0).max(0.0)];
            let size = [width * (1.0 - narrow), (height * (1.0 - flat)).max(2.0)];
            let place = [(width - size[0]) / 2.0, (height - size[1]) / 2.0];
            old.rect = [place[0], place[1], size[0], size[1]];
            return vec![new, old];
        }
        Way::Roll => {
            old.rect = scaled(1.0 - t);
            old.turn = ([width / 2.0, height / 2.0], 360.0 * t);
            return vec![new, old];
        }
        Way::Page => {
            old.filter.bend = Some(Bend::Apart(t));
            return vec![new, old];
        }
        Way::Lines => {
            let width = (256.0 * t).min(255.0) * width / 640.0;
            let turn = (now % 128) as f32 / 128.0;
            old.filter.bend = Some(Bend::Lines { width, turn });
            new.opacity = t;
        }
        Way::Specks => {
            let seed = (now % 1024) as u16;
            new.filter.bend = Some(Bend::Specks { much: t, seed });
        }
        Way::Rings => {
            old.filter.bend = Some(Bend::Rings(t));
            new.opacity = t;
        }
        Way::Wipe(kind, soft) => {
            let pattern = Asset::Wipe(*kind);
            match sizes(&pattern) {
                Some(_) => new.filter.pattern = Some((pattern, t, *soft)),
                None => new.opacity = t,
            }
        }
        Way::Zoom(kind) => {
            new.opacity = t;
            match kind {
                0 => new.rect = scaled(1.0 + left),
                1 => old.rect = scaled(2.0 - left),
                2 => {
                    new.rect = scaled(1.0 + left);
                    old.rect = scaled(2.0 - left);
                }
                // From half its size to a sixth more than its size, and back to that.
                _ => {
                    let far = 1.0 - 1.5 * t;
                    new.rect = scaled(0.5 + (1.0 - far * far) * 2.0 / 3.0);
                }
            }
        }
        Way::Slide(kind) => {
            let [dx, dy] = match kind {
                0 => [0.0, -height],
                1 => [0.0, height],
                2 => [width, 0.0],
                _ => [-width, 0.0],
            };
            let gone = 1.0 - left;
            (new.rect[0], new.rect[1]) = (dx * left, dy * left);
            (old.rect[0], old.rect[1]) = (-dx * gone, -dy * gone);
        }
        Way::Pattern {
            name,
            bright_first,
            flip,
            curves,
            soft,
        } => {
            let pattern = Asset::Pattern {
                name: name.clone(),
                bright_first: *bright_first,
                flip: *flip,
                curves: curves.clone(),
            };
            match sizes(&pattern) {
                Some(_) => new.filter.pattern = Some((pattern, t, *soft)),
                None => new.opacity = t,
            }
        }
    }
    vec![old, new]
}

fn is_movie(layer: &Layer) -> bool {
    matches!(
        layer.paint,
        Paint::Image {
            asset: Asset::Movie { .. },
            ..
        }
    )
}

/// The layer of a scene as it looks outside of it: at its place, and in the light of the
/// scene.
fn outside(frame: Frame, scene: &Layer, mut layer: Layer) -> Layer {
    let scale = [0, 1].map(|axis| scene.rect[axis + 2] / frame.screen[axis]);
    let to = |axis: usize, at: f32| scene.rect[axis] + at * scale[axis];
    let [x, y, w, h] = layer.rect;
    layer.rect = [to(0, x), to(1, y), w * scale[0], h * scale[1]];
    let ([x, y], turn) = layer.turn;
    layer.turn = match scene.turn.1 {
        0.0 => ([to(0, x), to(1, y)], turn),
        _ => scene.turn,
    };
    let filter = &mut layer.filter;
    for i in 0..3 {
        let light = scene.filter.multiply[i];
        filter.multiply[i] *= light;
        filter.add[i] = filter.add[i] * light + scene.filter.add[i];
    }
    layer
}

/// The host puts scenes together from images that do not change, so a movie cannot be in
/// one of them. A scene with a movie that stands alone falls apart into its layers. While
/// one scene becomes another, movies lie in front of both.
pub(crate) fn free_movies(frame: Frame, mut scenes: Vec<Layer>) -> Vec<Layer> {
    let inside = |scene: &mut Layer| match &mut scene.paint {
        Paint::Scene(layers) if layers.iter().any(is_movie) => std::mem::take(layers),
        _ => Vec::new(),
    };
    if let [scene] = &mut scenes[..]
        && scene.opacity >= 1.0
        && scene.filter.pattern.is_none()
        && scene.filter.bend.is_none()
    {
        let layers = inside(scene).into_iter();
        let layers: Vec<_> = layers.map(|layer| outside(frame, scene, layer)).collect();
        return if layers.is_empty() { scenes } else { layers };
    }
    let mut movies: Vec<Layer> = Vec::new();
    let last = scenes.last().map_or(1.0, |scene| scene.opacity);
    let count = scenes.len();
    for (index, scene) in scenes.iter_mut().enumerate() {
        let layers = inside(scene).into_iter();
        let (own, mut still): (Vec<_>, Vec<_>) = layers.partition(is_movie);
        if own.is_empty() {
            continue;
        }
        if let Paint::Scene(layers) = &mut scene.paint {
            layers.append(&mut still);
        }
        // Most go on in the new scene. One that does not goes with the old one.
        let there = |layer: &Layer, other: &Layer| match (&layer.paint, &other.paint) {
            (Paint::Image { asset: one, .. }, Paint::Image { asset: other, .. }) => one == other,
            _ => false,
        };
        let new = index + 1 == count;
        let before = std::mem::take(&mut movies);
        let goes_on = before.iter().any(|old| there(old, &own[0]));
        for mut layer in before {
            if !own.iter().any(|new| there(&layer, new)) {
                layer.opacity *= 1.0 - last;
                movies.push(layer);
            }
        }
        for layer in own {
            let mut layer = outside(frame, scene, layer);
            if new && !goes_on {
                layer.opacity *= scene.opacity;
            }
            movies.push(layer);
        }
    }
    scenes.extend(movies);
    scenes
}

/// Everything that scripts put on the screen, but for text.
pub fn stage(frame: Frame, stage: &Stage, now: u64, sizes: Sizes) -> Vec<Layer> {
    let whole = frame.whole();
    let weather = stage.weather.as_ref().map(|weather| {
        let dots = Layer::new(whole, Paint::Flakes(weather.dots()));
        (weather.behind, dots)
    });
    let behind = weather.as_ref().filter(|(behind, _)| *behind);
    let behind = behind.map(|(_, dots)| dots);
    let put = |scene| {
        let backdrop = Backdrop {
            behind,
            ..Backdrop::default()
        };
        let parts = parts(frame, scene, now, sizes, backdrop);
        Layer::new(whole, Paint::Scene(parts))
    };
    let new = put(&stage.scene);
    let mut scenes = match &stage.change {
        Some(running) => change(frame, running, [put(&running.from), new], now, sizes),
        None => vec![new],
    };
    let light = Filter::light(stage.light(now));
    let pose = stage.pose(now);
    let middle = frame.screen.map(|side| side / 2.0);
    for scene in &mut scenes {
        (scene.filter.multiply, scene.filter.add) = (light.multiply, light.add);
        for (axis, middle) in middle.iter().enumerate() {
            let far = scene.rect[axis] - middle;
            scene.rect[axis] = middle + far * pose.scale + pose.offset[axis];
            scene.rect[axis + 2] *= pose.scale;
        }
        scene.turn = (middle, pose.turn);
    }
    let mut out = vec![Layer::fill(whole, [0; 3], 1.0)];
    // One that does not show yet would only cost time.
    scenes.retain(|scene| scene.opacity > 0.0);
    out.extend(free_movies(frame, scenes));
    out.extend(weather.filter(|(behind, _)| !behind).map(|(_, dots)| dots));
    out
}

/// The images that a stage needs.
pub fn wanted(stage: &Stage) -> Vec<Asset> {
    let mut out = Vec::new();
    needs(&stage.scene, stage.change.as_ref(), &mut out);
    out
}

/// The images of a scene and of the change that leads to it.
pub(crate) fn needs(scene: &Scene, change: Option<&Change>, out: &mut Vec<Asset>) {
    let from = change.map(|change| &change.from);
    for scene in [Some(scene), from].into_iter().flatten() {
        out.extend(scene.back.iter().map(asset));
        out.extend(scene.characters.iter().map(|one| asset(&one.picture)));
        for one in scene.bitmaps.values() {
            slot_needs(one, out);
        }
    }
    if let Some(Change {
        way:
            Way::Pattern {
                name,
                bright_first,
                flip,
                curves,
                ..
            },
        ..
    }) = change
    {
        out.push(Asset::Pattern {
            name: name.clone(),
            bright_first: *bright_first,
            flip: *flip,
            curves: curves.clone(),
        });
    }
    if let Some(Change {
        way: Way::Wipe(kind, _),
        ..
    }) = change
    {
        out.push(Asset::Wipe(*kind));
    }
}

pub(crate) fn slot_needs(slot: &Bitmap, out: &mut Vec<Asset>) {
    match &slot.playing {
        Some(playing) => {
            let images = playing.animation.images.iter();
            out.extend(images.map(|image| asset(&cut(slot, image))));
        }
        None => out.push(content(slot)),
    }
}
