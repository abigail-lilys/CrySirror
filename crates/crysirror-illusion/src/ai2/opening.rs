// SPDX-License-Identifier: MPL-2.0
//! AI2 October 2004 startup. Menu geometry uses 1280x960 design units.
//! The on-screen kana keyboard instead uses 1024x768.
use super::{
    player::SIZE,
    scene::{Director, Event, Mode},
};
use crate::objm::{
    Pack, picture_spans,
    wardrobe::{self, Fabric, Wardrobe},
};
use anyhow::{Context, Result, ensure};
use crysirror_core::service::{InputFrame, InputSourcesFrame, buttons as key};
use crysirror_image::{
    ImageSurface,
    composition::{FloatBlend, FloatDraw, FloatSampling},
};
use crysirror_scene::primitive_scene::{Camera, Lens, Primitive, Scene, Shape, Transform};
use std::{collections::BTreeMap, time::Duration};

const MENU: [(u8, usize, [i32; 4]); 4] = [
    (3, 226, [490, 510, 312, 96]),
    (4, 227, [460, 610, 372, 96]),
    (7, 230, [490, 710, 287, 96]),
    (5, 228, [530, 810, 232, 96]),
];
const KANA: &str = "あいうえおらりるれろかきくけこがぎぐげごさしすせそざじずぜぞたちつてとだぢづでどなにぬねのばびぶべぼはひふへほぱぴぷぺぽまみむめもぁぃぅぇぉやゆよわんゃゅょっを";
// 0x63f2d0 contains the number of 48px cells, not the full strip height.
const OPTIONS: [(usize, i32, u8); 11] = [
    (208, 48, 3),
    (216, 144, 3),
    (217, 240, 3),
    (218, 336, 3),
    (210, 240, 12),
    (211, 336, 11),
    (219, 432, 2),
    (212, 528, 6),
    (213, 624, 5),
    (214, 624, 4),
    (215, 720, 4),
];
const GROUPS: [std::ops::Range<usize>; 4] = [0..4, 4..7, 7..9, 9..10];
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub names: [Vec<u8>; 2],
    pub selections: [u8; 11],
    /// 0x7217c08, normalized to the 256-unit slider.
    pub size: u16,
    pub outfit: u8,
    pub colors: [[u8; 3]; 2],
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            names: Default::default(),
            size: 128,
            outfit: 0,
            colors: [[255; 3], [0; 3]],
            selections: [1, 1, 0, 1, 0, 0, 0, 0, 0, 0, 0],
        }
    }
}
impl Profile {
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(self.outfit < wardrobe::STYLES, "invalid AI2 outfit");
        ensure!(self.size <= 256, "invalid AI2 size");
        ensure!(
            self.selections
                .iter()
                .zip(OPTIONS)
                .all(|(&v, (_, _, n))| v < n),
            "AI2 selection out of range"
        );
        ensure!(
            self.names
                .iter()
                .all(|name| (1..=6).contains(&name.len()) && name.iter().all(|&x| x < 79)),
            "invalid AI2 name"
        );
        Ok(())
    }

    pub fn names(&self) -> [String; 2] {
        self.names.each_ref().map(|ids| {
            ids.iter()
                .filter_map(|&i| KANA.chars().nth(i as usize))
                .collect()
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Screen {
    Logo,
    Title,
    Name(usize),
    Browser(bool),
    Customize,
    Confirm,
    Play,
    Exit,
}

#[derive(Clone, Copy)]
enum Drag {
    Channel(usize),
    Size,
    Orbit([i32; 2]),
}

// Outfit buttons use the same design coordinates as the rest of the editor.
fn style_rect(style: u8) -> [i32; 4] {
    [114 + 104 * i32::from(style), 750, 84, 92]
}
const PANEL: u32 = 448;
const PREVIEW: [u32; 2] = [SIZE[0] - PANEL, SIZE[1]];

// Retain the neutral geometry between idle samples. Mesh and texture
// storage is shared until the head pose writes new vertex positions.
struct Head {
    objects: Vec<Primitive>,
    hair_start: usize,
}
impl Head {
    fn instance(&self) -> Vec<Primitive> {
        self.objects
            .iter()
            .map(|p| Primitive {
                shape: p.shape.clone(),
                chain: p.chain.clone(),
                color: p.color,
                opacity: p.opacity,
                lit: p.lit,
                texture: p.texture.clone(),
            })
            .collect()
    }
}

/// Own only the selected head and the rig once the editor is dropped.
pub struct Character {
    head: Head,
    rig: Wardrobe,
    fabric: Fabric,
    profile: Profile,
    motion: wardrobe::Motion,
}
impl Opening {
    pub fn into_character(mut self) -> Result<Option<Character>> {
        let (Some(rig), Some(fabric)) = (self.wardrobe.take(), self.fabric.take()) else {
            return Ok(None);
        };
        Ok(Some(Character {
            head: self.head()?,
            rig,
            fabric,
            profile: self.profile,
            motion: Default::default(),
        }))
    }
}
impl Character {
    pub(super) fn pose(
        &mut self,
        position: glam::Vec3,
        yaw: f32,
        tick: u64,
        clip: wardrobe::Clip,
        elapsed: u64,
    ) -> Result<Vec<Primitive>> {
        let mut objects = self.head.instance();
        let take = wardrobe::Take {
            tick,
            clip,
            elapsed,
            skin: self.profile.selections[8],
            size: self.profile.size,
            style: self.profile.outfit,
            hair: self.head.hair_start..objects.len(),
        };
        if elapsed == 0 {
            self.motion = Default::default();
        }
        self.rig
            .dress(&mut objects, &self.fabric, take, &mut self.motion)?;
        for object in &mut objects {
            object.chain.insert(
                0,
                Transform {
                    position: [position.x, position.y, -position.z],
                    rotation: [0., std::f32::consts::PI - yaw, 0.],
                    scale: [1.; 3],
                },
            );
        }
        Ok(objects)
    }
}

pub(super) struct Portrait {
    head: Head,
    pose: Option<u64>,
    motion: wardrobe::Motion,
    profile: Profile,
    scene: Scene,
    frame: ImageSurface,
}
impl Portrait {
    fn render(scene: &mut Scene, [yaw, pitch]: [f32; 2], fit: bool) -> Result<ImageSurface> {
        let (height, radius) = if fit {
            // Fit the longest locks as well as the crown. Mesh coordinates
            // have already been resolved into the same bind space.
            let mut low = 18.6f32;
            let mut high = 21.8f32;
            for object in &scene.objects {
                if let Shape::Mesh(tris) = &object.shape {
                    for (p, _) in tris.iter().flatten() {
                        low = low.min(p[1]);
                        high = high.max(p[1]);
                    }
                }
            }
            ((low + high) * 0.5, (high - low) * 1.66 + 2.)
        } else {
            (20.1, 7.8)
        };
        scene.camera.target = Some([0., height, 0.]);
        scene.camera.transform.position = [
            radius * yaw.sin() * pitch.cos(),
            height + radius * pitch.sin(),
            radius * yaw.cos() * pitch.cos(),
        ];
        scene.render_repeating(PREVIEW, &|| Ok(()))
    }
}

pub struct Opening {
    director: Director,
    records: Vec<super::checkpoint::Checkpoint>,
    cursor: usize,
    resume: bool,
    replay: Option<super::checkpoint::Checkpoint>,
    playback: bool,
    screen: Screen,
    profile: Profile,
    art: BTreeMap<usize, ImageSurface>,
    backdrop: Option<ImageSurface>,
    scene: Scene,
    pub(super) models: Pack,
    pub(super) hair: super::editor::Hair,
    pub(super) preview: Option<Portrait>,
    pub(super) wardrobe: Option<Wardrobe>,
    pub(super) fabric: Option<Fabric>,
    pose_clock: Duration,
    full: bool,
    fit_hair: bool,
    orbit: [f32; 2],
    view_dirty: bool,
    drag: Option<Drag>,
    yaw: f32,
    focus: usize,
    previous: Option<[i32; 2]>,
    group: usize,
    list: Option<usize>,
    hover: Option<usize>,
}
fn hit([x, y]: [i32; 2], [l, t, w, h]: [i32; 4]) -> bool {
    x >= l && y >= t && x < l + w && y < t + h
}
fn cell(i: usize) -> [i32; 4] {
    let (col, row) = (i as i32 % 10, i as i32 / 10);
    [
        296 + 40 * col + if col >= 5 { 40 } else { 0 },
        272 + 40 * row,
        40,
        40,
    ]
}
fn image(data: &[u8]) -> Result<ImageSurface> {
    if data.starts_with(b"BM") {
        crysirror_image::decode_standard(data)
    } else {
        crysirror_image::decode_tga(data)
    }
}
fn draw(
    dst: &mut ImageSurface,
    src: &ImageSurface,
    rect: [i32; 4],
    scale: f32,
    opacity: f32,
    strip: Option<u8>,
) -> Result<()> {
    let source = if let Some(line) = strip {
        [0., line as f32 * 48., 168., 48.]
    } else {
        [0., 0., src.width as f32, src.height as f32]
    };
    dst.draw_image(
        src.into(),
        FloatDraw {
            destination: rect.map(|v| v as f32 * scale),
            source,
            opacity,
            ignore_source_alpha: false,
            blend: FloatBlend::Coverage,
            quad: None,
            sampling: if scale == 1. && rect[2] as f32 == source[2] && rect[3] as f32 == source[3] {
                FloatSampling::NearestClamp
            } else {
                FloatSampling::Bilinear16Transparent
            },
            clip: None,
        },
    )
}
impl Opening {
    pub fn load(system: &[u8], ui: &[u8], models: &[u8]) -> Result<Self> {
        let mut art = BTreeMap::new();
        let sys = picture_spans(system, 0)?;
        let items = picture_spans(ui, 0)?;
        ensure!(
            sys.len() == 158 && items.len() == 238,
            "unrecognized AI2 UI pack layout"
        );
        let mut budget = 48usize << 20;
        for i in (111..=230).chain([0, 101, 234]).chain(90..=99) {
            let data = if i == 0 {
                &system[sys[100].clone()]
            } else {
                &ui[items[i].clone()]
            };
            let img = image(data).with_context(|| format!("AI2 picture {i}"))?;
            budget = budget
                .checked_sub(img.rgba.len())
                .context("oversized AI2 menu")?;
            art.insert(i, img);
        }
        for (i, w, h) in [
            (0, 1280, 960),
            (111, 560, 480),
            (116, 40, 40),
            (225, 1024, 768),
            (226, 312, 96),
            (227, 372, 96),
            (228, 232, 96),
            (230, 227, 76),
        ] {
            ensure!(
                (art[&i].width, art[&i].height) == (w, h),
                "unexpected AI2 UI resource {i}"
            );
        }
        let models = Pack::opening(models)?;
        let model = models.scenery(0)?;
        let scene = Scene {
            camera: Camera {
                lens: Lens::Perspective {
                    degrees: 60.,
                    aspect: 4. / 3.,
                },
                transform: Transform {
                    position: [0., 50., 500.],
                    rotation: [0.; 3],
                    scale: [1.; 3],
                },
                target: Some([0., 0., 0.]),
                near: 0.25,
                far: 6000.,
            },
            lights: vec![],
            objects: model.objects,
            clear: [136, 193, 235, 255],
        };
        Ok(Self {
            director: Director::default(),
            records: vec![],
            cursor: 0,
            resume: false,
            replay: None,
            playback: false,
            screen: Screen::Logo,
            profile: Profile::default(),
            art,
            backdrop: None,
            scene,
            models,
            hair: Default::default(),
            wardrobe: None,
            fabric: None,
            pose_clock: Duration::ZERO,
            full: false,
            fit_hair: false,
            orbit: [0.; 2],
            view_dirty: false,
            drag: None,
            preview: None,
            yaw: 0.,
            focus: 0,
            previous: None,
            group: 0,
            list: None,
            hover: None,
        })
    }
    pub fn hair(&mut self, bytes: Vec<u8>) -> Result<()> {
        self.hair.fringe = Some(Pack::parse(bytes)?);
        self.preview = None;
        Ok(())
    }
    fn count(&self, i: usize) -> u8 {
        match (i, self.hair.extra.is_some()) {
            (4, false) => 10,
            (5, false) => 7,
            _ => OPTIONS[i].2,
        }
    }
    fn head(&self) -> Result<Head> {
        let key = &self.profile.selections;
        let mut objects = self.models.face(key, self.profile.colors[0])?;
        let hair_start = objects.len();
        for (prefix, index, base, standard, ids) in [
            (
                'h',
                key[5],
                &self.hair.rear,
                7,
                &[5, 2, 1, 7, 8, 9, 12, 3, 4, 6, 10][..],
            ),
            (
                'k',
                key[4],
                &self.hair.fringe,
                10,
                &[1, 2, 3, 4, 6, 7, 8, 10, 13, 14, 5, 9][..],
            ),
            ('g', key[6], &self.hair.side, 1, &[1][..]),
        ] {
            if prefix == 'g' && index != 0 {
                continue;
            }
            let pack = if index < standard {
                base
            } else {
                &self.hair.extra
            };
            if let Some(pack) = pack {
                objects.extend(pack.locks(prefix, ids[index as usize], self.profile.colors[1])?);
            }
        }
        Ok(Head {
            objects,
            hair_start,
        })
    }
    fn portrait(&mut self) -> Result<()> {
        let outfit = self
            .wardrobe
            .as_ref()
            .zip(self.fabric.as_ref())
            .filter(|_| self.full);
        let pose = outfit.map(|_| (self.pose_clock.as_millis() / 40) as u64);
        if self.preview.as_ref().is_none_or(|preview| {
            let p = &preview.profile;
            preview.pose != pose
                || (pose.is_some()
                    && (p.size != self.profile.size || p.outfit != self.profile.outfit))
                || p.colors != self.profile.colors
                || p.selections[..7] != self.profile.selections[..7]
                || p.selections[8] != self.profile.selections[8]
        }) {
            let key = &self.profile.selections;
            let old = self.preview.take().filter(|x| {
                x.profile.colors == self.profile.colors
                    && x.profile.selections[..7] == key[..7]
                    && x.profile.selections[8] == key[8]
            });
            let mut motion = wardrobe::Motion::default();
            let head = if let Some(prev) = old {
                if prev.pose.is_some()
                    && prev.profile.outfit == self.profile.outfit
                    && prev.profile.size == self.profile.size
                {
                    motion = prev.motion;
                }
                prev.head
            } else {
                self.head()?
            };
            let mut objects = head.instance();
            if let (Some((rig, fabric)), Some(tick)) = (outfit, pose) {
                let take = wardrobe::Take {
                    clip: wardrobe::Clip::Idle,
                    elapsed: tick,
                    tick,
                    skin: key[8],
                    size: self.profile.size,
                    style: self.profile.outfit,
                    hair: head.hair_start..objects.len(),
                };
                rig.dress(&mut objects, fabric, take, &mut motion)?;
            }
            let mut scene = Scene {
                camera: Camera {
                    lens: Lens::Perspective {
                        degrees: 39.5,
                        aspect: PREVIEW[0] as f32 / PREVIEW[1] as f32,
                    },
                    transform: Transform {
                        position: [0.; 3],
                        rotation: [0.; 3],
                        scale: [1.; 3],
                    },
                    target: Some([0., 20.1, 0.]),
                    near: 0.1,
                    far: 75.,
                },
                lights: vec![],
                objects,
                clear: [0; 4],
            };
            let frame = Portrait::render(&mut scene, self.orbit, self.fit_hair || pose.is_some())?;
            self.preview = Some(Portrait {
                pose,
                head,
                motion,
                profile: self.profile.clone(),
                scene,
                frame,
            });
        } else if self.view_dirty {
            let preview = self.preview.as_mut().context("missing AI2 portrait")?;
            preview.frame = Portrait::render(
                &mut preview.scene,
                self.orbit,
                self.fit_hair || pose.is_some(),
            )?;
        }
        self.view_dirty = false;
        Ok(())
    }
    pub fn screen(&self) -> &'static str {
        match self.screen {
            Screen::Logo => "logo",
            Screen::Title => "title",
            Screen::Browser(true) => "replay",
            Screen::Browser(false) => "load",
            Screen::Name(0) => "player-name",
            Screen::Name(_) => "partner-name",
            Screen::Customize => "customize",
            Screen::Confirm => "confirm",
            Screen::Play => "game",
            Screen::Exit => "exit",
        }
    }
    pub fn profile(&self) -> &Profile {
        &self.profile
    }
    pub fn set_checkpoint(&mut self, record: super::checkpoint::Checkpoint) -> Result<()> {
        record.profile.validate()?;
        self.records.push(record);
        Ok(())
    }
    pub fn resume(&self) -> Option<&super::checkpoint::Checkpoint> {
        self.list(self.playback)
            .get(self.cursor)
            .filter(|_| self.resume)
    }
    pub fn playback(&self) -> bool {
        self.playback
    }
    pub fn resume_index(&self) -> Option<usize> {
        (self.resume && !self.playback).then_some(self.cursor)
    }
    pub fn set_replay(&mut self, start: super::checkpoint::Checkpoint) {
        self.replay = Some(start);
    }
    fn list(&self, replay: bool) -> &[super::checkpoint::Checkpoint] {
        if replay {
            self.replay.as_slice()
        } else {
            &self.records
        }
    }
    pub fn playing(&self) -> bool {
        self.screen == Screen::Play
    }
    pub fn exited(&self) -> bool {
        self.screen == Screen::Exit
    }
    fn edit(&mut self, input: InputFrame, p: [i32; 2]) {
        let [x, y] = p;
        let click = input.buttons_pressed & key::MOUSE_LEFT != 0;
        let cancel = input.buttons_pressed & key::MOUSE_RIGHT != 0;
        if cancel || (input.buttons_down & key::MOUSE_LEFT == 0 && !click) {
            self.drag = None;
        }
        if let Some(i) = self.list {
            let top = OPTIONS[i].1;
            self.hover = (0..self.count(i))
                .find(|&j| hit(p, [120, top + 48 * i32::from(j), 168, 48]))
                .map(usize::from);
            if click && let Some(j) = self.hover {
                self.profile.selections[i] = j as u8;
            }
            if click || cancel {
                self.list = None;
                self.hover = None;
            }
            return;
        }
        if cancel {
            self.orbit = [0.; 2];
            self.full = self.group >= 2;
            self.fit_hair = false;
            self.view_dirty = true;
            return;
        }
        if input.buttons_pressed & (key::UP | key::DOWN) != 0 {
            let down = input.buttons_pressed & key::DOWN != 0;
            self.full = down && (self.fit_hair || self.full);
            self.fit_hair = down && !self.full;
            self.view_dirty = true;
        }
        if self.group == 2
            && input.buttons_pressed & (key::LEFT | key::RIGHT) != 0
            && self.wardrobe.is_some()
            && self.fabric.is_some()
        {
            let n = wardrobe::STYLES;
            let step = if input.buttons_pressed & key::RIGHT != 0 {
                1
            } else {
                n - 1
            };
            self.profile.outfit = (self.profile.outfit + step) % n;
            self.full = true;
        }
        if click {
            self.drag = None;
            if hit(p, [0, 0, 64, 768]) {
                self.group = (y / 192) as usize;
                self.full = self.group >= 2;
                self.fit_hair = false;
                self.view_dirty = true;
                return;
            }
            if self.group == 2
                && self.wardrobe.is_some()
                && self.fabric.is_some()
                && let Some(style) = (0..wardrobe::STYLES).find(|&i| hit(p, style_rect(i)))
            {
                self.profile.outfit = style;
                self.full = true;
                return;
            }
            self.list = GROUPS[self.group]
                .clone()
                .find(|&i| hit(p, [120, OPTIONS[i].1, 288, 48]));
            if self.list.is_some() {
                return;
            }
            if hit(p, [448, 0, 832, 960]) {
                self.drag = Some(Drag::Orbit(p));
            } else if self.group < 2 {
                let top = if self.group == 0 { 504 } else { 600 };
                if hit(p, [96, top - 24, 313, 144]) {
                    self.drag = Some(Drag::Channel(((y - top + 24) / 48) as usize));
                } else {
                    let (top, height) = if self.group == 0 {
                        (672, 48)
                    } else {
                        (768, 32)
                    };
                    if let Some(row) = (0..2).find(|&row| hit(p, [96, top + row * 48, 320, height]))
                    {
                        let idx = ((x - 96) / 64 + 5 * row) as usize;
                        let palette = [
                            0xff0000u32,
                            0xffff00,
                            0x00ff00,
                            0x00ffff,
                            0x0000ff,
                            0xff00ff,
                            0x7f7f7f,
                            0x8c673a,
                            0xffffff,
                            0x000000,
                        ];
                        let [_, r, g, b] = palette[idx].to_be_bytes();
                        self.profile.colors[self.group] = [r, g, b];
                    }
                }
            } else if self.group == 2 && hit(p, [96, 432, 289, 48]) {
                self.full = true;
                self.drag = Some(Drag::Size);
            }
        }
        match self.drag {
            Some(Drag::Channel(i)) => {
                self.profile.colors[self.group][i] = ((x.clamp(120, 408) - 120) * 255 / 288) as u8
            }
            Some(Drag::Size) => self.profile.size = (x.clamp(128, 384) - 128) as u16,
            Some(Drag::Orbit(old)) if old != p => {
                self.orbit[0] = (self.orbit[0] + (old[0] as f32 - x as f32) * 0.007)
                    .rem_euclid(std::f32::consts::TAU);
                self.orbit[1] =
                    (self.orbit[1] + (y as f32 - old[1] as f32) * 0.005).clamp(-0.65, 0.65);
                self.drag = Some(Drag::Orbit(p));
                self.view_dirty = true;
            }
            _ => {}
        }
    }
    fn update(&mut self, input: InputFrame) -> Result<Event> {
        let pressed = |k| input.buttons_pressed & k != 0;
        let pos = [input.pointer_x, input.pointer_y];
        let moved = self.previous.replace(pos) != Some(pos);
        let p = pos;
        let click = pressed(key::MOUSE_LEFT);
        let ok = pressed(key::ENTER | key::KEY_Z);
        if pressed(key::ESCAPE)
            && matches!(
                self.screen,
                Screen::Name(_) | Screen::Customize | Screen::Confirm
            )
        {
            self.screen = Screen::Title;
            self.list = None;
            return Ok(Event::Cancel);
        }
        match self.screen {
            Screen::Title => {
                let over = MENU.iter().position(|&(_, _, rect)| hit(p, rect));
                if moved || click {
                    if let Some(i) = over {
                        self.focus = i;
                    }
                }
                if pressed(key::UP) {
                    self.focus = (self.focus + 3) % 4;
                }
                if pressed(key::DOWN) {
                    self.focus = (self.focus + 1) % 4;
                }
                if pressed(key::ESCAPE) {
                    self.focus = 3;
                }
                if ok || click && over.is_some() {
                    let id = MENU[self.focus].0;
                    match id {
                        3 => {
                            self.profile = Profile::default();
                            self.screen = Screen::Name(0);
                            self.group = 0;
                            self.drag = None;
                            self.orbit = [0.; 2];
                            self.pose_clock = Duration::ZERO;
                            self.full = false;
                            self.fit_hair = false;
                            self.view_dirty = true;
                            self.list = None;
                            self.hover = None;
                        }
                        5 => self.screen = Screen::Exit,
                        4 | 7 => {
                            self.screen = Screen::Browser(id == 7);
                            self.hover = None;
                        }
                        _ => unreachable!(),
                    }
                    return Ok(Event::Menu(id));
                }
            }
            Screen::Browser(replay) => {
                if pressed(key::ESCAPE | key::MOUSE_RIGHT) || click && hit(p, [352, 160, 128, 64]) {
                    self.screen = Screen::Title;
                    return Ok(Event::Cancel);
                }
                let last = self.list(replay).len().saturating_sub(1);
                if pressed(key::UP) || click && hit(p, [1056, 320, 128, 96]) {
                    self.cursor = self.cursor.saturating_sub(1);
                }
                if pressed(key::DOWN) || click && hit(p, [1056, 544, 128, 96]) {
                    self.cursor = (self.cursor + 1).min(last);
                }
                if pressed(key::PAGE_UP) || click && hit(p, [1056, 160, 128, 96]) {
                    self.cursor = self.cursor.saturating_sub(8);
                }
                if pressed(key::PAGE_DOWN) || click && hit(p, [1056, 704, 128, 96]) {
                    self.cursor = (self.cursor + 8).min(last);
                }
                self.hover = (0..8).find(|i| hit(p, [128, 320 + 64 * (*i as i32), 800, 64]));
                if let Some(row) = self.hover.filter(|_| click) {
                    let index = self.cursor / 8 * 8 + row;
                    if index < self.list(replay).len() {
                        self.cursor = index;
                    }
                }
                if ok || click && hit(p, [128, 160, 128, 64]) {
                    if let Some(save) = self.list(replay).get(self.cursor) {
                        self.profile = save.profile.clone();
                        self.playback = replay;
                        self.resume = true;
                        self.screen = Screen::Play;
                        return Ok(Event::Accept);
                    }
                }
            }
            Screen::Name(which) => {
                let q = pos.map(|v| v.saturating_mul(4) / 5);
                self.hover = (0..79)
                    .find(|&i| {
                        let mut r = cell(i);
                        if which == 1 {
                            r[2] = 32;
                            r[3] = 32;
                        }
                        hit(q, r)
                    })
                    .or_else(|| hit(q, [664, 208, 80, 40]).then_some(90))
                    .or_else(|| hit(q, [584, 208, 80, 40]).then_some(91));
                let name = &mut self.profile.names[which];
                if pressed(key::MOUSE_RIGHT | key::BACKSPACE) || click && self.hover == Some(91) {
                    name.pop();
                } else if (pressed(key::ENTER) || (click || ok) && self.hover == Some(90))
                    && !name.is_empty()
                {
                    self.hover = None;
                    if which == 0 {
                        self.screen = Screen::Customize;
                        return Ok(Event::Accept);
                    }
                    self.screen = Screen::Confirm;
                } else if (click || ok) && name.len() < 6 {
                    if let Some(i @ 0..=78) = self.hover {
                        name.push(i as u8);
                    }
                }
            }
            Screen::Customize => {
                if self.list.is_none() && (ok || click && hit(p, [0, 768, 64, 192])) {
                    self.screen = Screen::Name(1);
                    self.hover = None;
                    self.drag = None;
                } else {
                    self.edit(input, p);
                }
            }
            Screen::Confirm => {
                if ok || click && hit(p, [687, 507, 308, 66]) {
                    self.screen = Screen::Play;
                    return Ok(Event::Accept);
                }
                if pressed(key::MOUSE_RIGHT) || click && hit(p, [295, 504, 320, 66]) {
                    self.screen = Screen::Customize;
                }
            }
            _ => {}
        }
        Ok(Event::None)
    }
    pub fn step(&mut self, input: InputFrame, dt: Duration) -> Result<Option<ImageSurface>> {
        let event = self.update(input)?;
        let sources = InputSourcesFrame {
            keyboard_pointer: input,
            ..Default::default()
        };
        let tick = self.director.step_with(dt, &sources, event, Ok)?;
        if self.exited() || self.playing() {
            return Ok(None);
        }
        if tick.next == Mode::Title {
            self.screen = Screen::Title;
        }
        if self.screen == Screen::Logo {
            let mut frame = ImageSurface {
                width: SIZE[0],
                height: SIZE[1],
                rgba: [255; 4].repeat((SIZE[0] * SIZE[1]) as usize),
            };
            draw(
                &mut frame,
                &self.art[&0],
                [0, 0, 1280, 960],
                1.,
                tick.logo_alpha,
                None,
            )?;
            return Ok(Some(frame));
        }
        // Keep the moving panorama on the title. During setup the camera
        // stays put so that only the actor needs a new depth pass.
        let mut frame = if self.screen == Screen::Title {
            self.backdrop = None;
            self.yaw += tick.elapsed.as_secs_f32() * 5f32.to_radians();
            self.scene.camera.transform.position =
                [500. * self.yaw.sin(), 50., 500. * self.yaw.cos()];
            self.scene.render_repeating(SIZE, &|| Ok(()))?
        } else if let Some(image) = &self.backdrop {
            image.clone()
        } else {
            let image = self.scene.render_repeating(SIZE, &|| Ok(()))?;
            self.backdrop = Some(image.clone());
            image
        };
        if self.screen == Screen::Customize {
            if self.full {
                self.pose_clock = self.pose_clock.saturating_add(dt);
            }
            self.portrait()?;
            if let Some(portrait) = &self.preview {
                draw(
                    &mut frame,
                    &portrait.frame,
                    [PANEL as i32, 0, PREVIEW[0] as i32, PREVIEW[1] as i32],
                    1.,
                    1.,
                    None,
                )?;
            }
        }
        let mut blit =
            |id, r, scale, alpha, strip| draw(&mut frame, &self.art[&id], r, scale, alpha, strip);
        match self.screen {
            Screen::Title => {
                blit(225, [0, -40, 1280, 960], 1., 1., None)?;
                for (i, &(_, id, r)) in MENU.iter().enumerate() {
                    blit(id, r, 1., if i == self.focus { 1. } else { 0.3 }, None)?;
                }
            }
            Screen::Browser(replay) => {
                blit(
                    if replay { 234 } else { 90 },
                    [0, 0, 1280, 960],
                    1.,
                    1.,
                    None,
                )?;
                for (id, x) in [(93, 576), (94, 352), (95, 128)] {
                    blit(id, [x, 160, 128, 64], 1., 0.65, None)?;
                }
                for (id, y) in [(96, 160), (97, 320), (98, 544), (99, 704)] {
                    blit(id, [1056, y, 128, 96], 1., 0.5, None)?;
                }
                for i in 0..8 {
                    let y = 320 + 64 * i as i32;
                    if let Some(record) = self.list(replay).get(self.cursor / 8 * 8 + i) {
                        for (row, name) in record.profile.names.iter().enumerate() {
                            for (j, &id) in name.iter().enumerate() {
                                blit(
                                    116 + id as usize,
                                    [152 + row as i32 * 360 + j as i32 * 40, y + 12, 40, 40],
                                    1.,
                                    1.,
                                    None,
                                )?;
                            }
                        }
                    } else {
                        blit(91, [128, y, 800, 64], 1., 1., None)?;
                    }
                    if self.hover == Some(i)
                        || (!self.list(replay).is_empty() && self.cursor % 8 == i)
                    {
                        blit(92, [128, y, 800, 64], 1., 0.6, None)?;
                    }
                }
            }
            Screen::Name(which) => {
                blit(111, [232, 144, 560, 480], 1.25, 1., None)?;
                blit(114 + which, [296, 168, 440, 40], 1.25, 1., None)?;
                if let Some(id) = self.hover {
                    if id < 79 {
                        blit(112, cell(id), 1.25, 1., None)?;
                    } else {
                        blit(
                            113,
                            [if id == 90 { 664 } else { 584 }, 208, 80, 40],
                            1.25,
                            1.,
                            None,
                        )?;
                    }
                }
                for (j, &i) in self.profile.names[which].iter().enumerate() {
                    blit(
                        116 + i as usize,
                        [304 + 40 * j as i32, 208, 40, 40],
                        1.25,
                        1.,
                        None,
                    )?;
                }
            }
            Screen::Customize => {
                blit(203 + self.group, [0, 0, 448, 960], 1., 1., None)?;
                blit(197 + self.group, [0, 0, 64, 960], 1., 1., None)?;
                if self.group < 2 {
                    let y = if self.group == 0 { 504 } else { 600 };
                    for (i, c) in self.profile.colors[self.group].into_iter().enumerate() {
                        blit(
                            202,
                            [
                                109 + (i32::from(c) * 288 / 255),
                                y + 48 * i as i32 - 11,
                                22,
                                22,
                            ],
                            1.,
                            1.,
                            None,
                        )?;
                    }
                }
                if self.group == 2 {
                    blit(
                        202,
                        [117 + i32::from(self.profile.size), 445, 22, 22],
                        1.,
                        1.,
                        None,
                    )?;
                }
                for i in GROUPS[self.group].clone() {
                    let (id, y, _) = OPTIONS[i];
                    blit(
                        id,
                        [120, y, 168, 48],
                        1.,
                        1.,
                        Some(self.profile.selections[i]),
                    )?;
                }
                if self.group < 2 {
                    let (x, y) = if self.group == 0 {
                        (126, 424)
                    } else {
                        (120, 514)
                    };
                    let [r, g, b] = self.profile.colors[self.group];
                    frame.fill_rect(
                        crysirror_image::bitmap::BitmapRect::new(x, y, 96, 48),
                        [r, g, b, 255],
                    )?;
                }
                if self.group == 2 && self.wardrobe.is_some() && self.fabric.is_some() {
                    use crysirror_image::bitmap::BitmapRect;
                    let styles = [
                        ([244, 237, 219, 255], [26, 24, 25, 255]),
                        ([37, 46, 89, 255], [36, 59, 118, 255]),
                        ([246, 246, 248, 255], [79, 110, 148, 255]),
                    ];
                    for (i, (top, skirt)) in styles.into_iter().enumerate() {
                        let [left, y, w, h] = style_rect(i as u8);
                        let (w, h) = (w as u32, h as u32);
                        let selected = self.profile.outfit as usize == i;
                        let mut fill = |dx, dy, width, height, color| {
                            frame.fill_rect(
                                BitmapRect::new(left + dx * 2, y + dy * 2, width * 2, height * 2),
                                color,
                            )
                        };
                        fill(
                            0,
                            0,
                            w / 2,
                            h / 2,
                            if selected {
                                [255, 224, 105, 255]
                            } else {
                                [182, 209, 241, 255]
                            },
                        )?;
                        fill(2, 2, w / 2 - 4, h / 2 - 4, [54, 104, 152, 255])?;
                        fill(
                            6,
                            7,
                            30,
                            if i == 2 { 7 } else { 15 },
                            if i == 1 { [255; 4] } else { top },
                        )?;
                        fill(11, 7, 20, 17, top)?;
                        fill(17, 7, 8, 3, [54, 104, 152, 255])?;
                        fill(11, 24, 20, 5, skirt)?;
                        fill(9, 29, 24, 9, skirt)?;
                    }
                }
                if let Some(i) = self.list {
                    let (id, y, _) = OPTIONS[i];
                    for j in 0..self.count(i) {
                        draw(
                            &mut frame,
                            &self.art[&id],
                            [120, y + 48 * j as i32, 168, 48],
                            1.,
                            1.,
                            Some(j),
                        )?;
                        if self.hover == Some(j as usize) {
                            draw(
                                &mut frame,
                                &self.art[&207],
                                [120, y + 48 * j as i32, 168, 48],
                                1.,
                                1.,
                                None,
                            )?;
                        }
                    }
                }
            }
            Screen::Confirm => {
                blit(220, [416, 368, 448, 224], 1., 1., None)?;
                blit(221, [687, 507, 308, 66], 1., 1., None)?;
                blit(222, [295, 504, 320, 66], 1., 1., None)?;
            }
            _ => {}
        }
        Ok(Some(frame))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn press(k: u64, x: i32, y: i32) -> InputFrame {
        InputFrame {
            buttons_pressed: k,
            pointer_x: x,
            pointer_y: y,
            ..Default::default()
        }
    }
    #[test]
    #[ignore = "local AI2 installation"]
    fn installed_opening() -> Result<()> {
        let dir = std::path::PathBuf::from(std::env::var_os("ILLUSION_GMAP_DIR").unwrap());
        let read = |file| std::fs::read(dir.join(file));
        let mut o = Opening::load(
            &read("AI2_07_00.pp")?,
            &read("AI2_03_01.pp")?,
            &read("AI2_03_00.pp")?,
        )?;
        o.hair(read("AI2_05_00.pp")?)?;
        assert_eq!((o.count(4), o.count(5)), (10, 7));
        for i in 0..10 {
            o.profile.selections[4] = i;
            o.portrait()?;
        }
        let left = press(key::MOUSE_LEFT, 0, 0);
        let right = press(key::MOUSE_RIGHT, 0, 0);
        let held = InputFrame {
            buttons_down: key::MOUSE_LEFT,
            ..Default::default()
        };
        o.edit(left, [550, 430]);
        o.edit(held, [650, 550]);
        o.portrait()?;
        let turned = o.preview.as_ref().unwrap().frame.rgba.clone();
        o.edit(right, [650, 550]);
        o.portrait()?;
        assert_ne!(turned, o.preview.as_ref().unwrap().frame.rgba);
        assert_eq!(o.orbit, [0.; 2]);
        o.edit(left, [20, 220]);
        o.edit(left, [110, 780]);
        assert_eq!(o.profile.colors[1], [255, 0, 0]);
        o.edit(left, [210, 802]);
        assert_eq!(o.profile.colors[1], [255, 0, 0]);
        o.edit(left, [140, 648]);
        o.edit(held, [540, 700]);
        assert_eq!(o.profile.colors[1], [255, 255, 0]);
        o.edit(left, [20, 440]);
        o.edit(left, [140, 448]);
        o.edit(held, [490, 820]);
        assert_eq!(o.profile.size, 256);
        o.edit(left, [20, 680]);
        o.edit(left, [130, 730]);
        assert_eq!(o.list, None);
        o.edit(left, [20, 32]);
        let mut step = |k, x, y| -> Result<_> {
            let frame = o.step(press(k, x, y), Duration::from_millis(16))?;
            Ok((o.screen(), frame.is_some()))
        };
        assert_eq!(step(0, 0, 0)?, ("logo", true));
        assert_eq!(step(key::ESCAPE, 0, 0)?, ("title", true));
        assert_eq!(step(key::MOUSE_LEFT, 640, 558)?.0, "player-name");
        assert_eq!(step(key::ENTER, 0, 0)?.0, "player-name");
        for _ in 0..7 {
            step(key::MOUSE_LEFT, 390, 362)?;
        }
        step(key::MOUSE_RIGHT, 0, 0)?;
        assert_eq!(step(key::MOUSE_LEFT, 862, 284)?.0, "customize");
        step(key::MOUSE_LEFT, 172, 70)?;
        step(key::MOUSE_LEFT, 172, 164)?;
        step(key::MOUSE_LEFT, 30, 870)?;
        step(key::MOUSE_LEFT, 436, 360)?;
        assert_eq!(step(key::ENTER, 0, 0)?.0, "confirm");
        assert_eq!(step(key::ENTER, 0, 0)?, ("game", false));
        assert_eq!(o.profile.names(), ["あああああ", "い"]);
        assert_eq!(o.profile.selections[0], 2);
        Ok(())
    }
}
#[cfg(test)]
impl Opening {
    pub(super) fn check_variants(&mut self) -> Result<()> {
        use std::hash::{Hash, Hasher};
        for (index, expected) in [
            (0, 3),
            (1, 3),
            (2, 3),
            (3, 3),
            (4, 12),
            (5, 11),
            (6, 2),
            (8, 5),
        ] {
            self.profile = Profile::default();
            assert_eq!(self.count(index), expected);
            let mut images = Vec::new();
            for v in 0..expected {
                self.profile.selections[index] = v;
                self.portrait()
                    .with_context(|| format!("field {index} variant {v}"))?;
                let mut digest = std::collections::hash_map::DefaultHasher::new();
                self.preview.as_ref().unwrap().frame.rgba.hash(&mut digest);
                images.push(digest.finish());
            }
            if index == 8 {
                assert_eq!(images[2..], [images[2]; 3]);
                images.truncate(3);
            }
            let count = images.len();
            images.sort_unstable();
            images.dedup();
            assert_eq!(images.len(), count, "AI2 field {index}");
        }
        self.profile = Profile::default();
        self.full = true;
        self.portrait()?;
        assert_eq!(self.preview.as_ref().unwrap().pose, Some(0));
        let image = |s: &Self| s.preview.as_ref().unwrap().frame.rgba.clone();
        let start = image(self);
        for tick in 1..=6 {
            self.pose_clock = Duration::from_millis(tick * 40);
            self.portrait()?;
            let delta = self.preview.as_ref().unwrap().motion.displacements();
            eprintln!("B01 skirt, shirt and hair at {tick}: {delta:?}");
            assert_eq!(delta.len(), 3);
            assert!(delta.iter().all(|d| *d > 0.0001));
        }
        // Resuming after a long pause starts from the authored pose.
        self.pose_clock = Duration::from_millis(960);
        self.portrait()?;
        assert_eq!(self.preview.as_ref().unwrap().pose, Some(24));
        assert_ne!(start, image(self), "idle should move");
        assert_eq!(
            self.preview.as_ref().unwrap().motion.displacements(),
            [0.; 3]
        );
        self.group = 2;
        let press = |k| InputFrame {
            buttons_pressed: k,
            ..Default::default()
        };
        for yaw in [0., 1.3] {
            self.orbit[0] = yaw;
            self.view_dirty = true;
            self.edit(press(key::MOUSE_LEFT), [128, 456]);
            self.portrait()?;
            let small = image(self);
            self.edit(press(key::MOUSE_LEFT), [384, 456]);
            self.portrait()?;
            assert_ne!(small, image(self), "size must affect the visible shirt");
        }
        self.edit(press(key::MOUSE_RIGHT), [0, 0]);
        self.portrait()?;
        let base = image(self);
        for _ in 1..wardrobe::STYLES {
            let last = image(self);
            self.edit(press(key::RIGHT), [0, 0]);
            self.portrait()?;
            assert_ne!(last, image(self), "outfit must change");
        }
        self.edit(press(key::RIGHT), [0, 0]);
        self.portrait()?;
        assert_eq!(base, image(self));
        // A missing rig or a missing atlas still permits normal setup.
        let rig = self.wardrobe.take();
        self.portrait()?;
        assert_eq!(self.preview.as_ref().unwrap().pose, None);
        self.edit(press(key::RIGHT), [0, 0]);
        assert_eq!(self.profile.outfit, 0);
        self.wardrobe = rig;
        let atlas = self.fabric.take();
        self.portrait()?;
        assert_eq!(self.preview.as_ref().unwrap().pose, None);
        self.fabric = atlas;
        self.edit(press(key::MOUSE_LEFT), [360, 790]);
        assert_eq!(self.profile.outfit, 2);
        self.portrait()?;
        assert!(self.preview.as_ref().unwrap().pose.is_some());
        self.group = 0;
        self.full = false;
        self.portrait()?;
        let closeup = self.preview.as_ref().unwrap().frame.rgba.clone();
        for button in [key::DOWN, key::UP] {
            self.edit(
                InputFrame {
                    buttons_pressed: button,
                    ..Default::default()
                },
                [0, 0],
            );
            self.portrait()?;
            let image = &self.preview.as_ref().unwrap().frame.rgba;
            if button == key::DOWN {
                assert_ne!(*image, closeup);
                let row = PREVIEW[0] as usize * 4;
                assert!(
                    image[..row]
                        .iter()
                        .chain(&image[image.len() - row..])
                        .all(|&x| x == 0)
                );
            } else {
                assert_eq!(*image, closeup);
            }
        }
        Ok(())
    }
}
