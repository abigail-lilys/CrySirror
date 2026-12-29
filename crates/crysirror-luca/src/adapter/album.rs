// SPDX-License-Identifier: MPL-2.0
//! Harmonia FHD CG browser. Keep the MESSAGE receipt on the owner while
//! cancellable jobs read immutable archives. Only the owner publishes images.
use super::panel::{art, surface};
use super::*;
use crysirror_core::image_processing::{ImageResource, RgbaImage};
use crysirror_resource::Archive;
use crysirror_scene::ui::navigation::{GridDirection, grid_neighbor};
use serde_json::Value;

const BASE: u32 = 0x4c55_4000;
const PER_PAGE: usize = 6;
const BACK: u64 = buttons::ESCAPE | buttons::MOUSE_RIGHT;
const PREV: u64 = buttons::PAGE_UP | buttons::WHEEL_UP;
const NEXT: u64 = buttons::PAGE_DOWN | buttons::WHEEL_DOWN;

struct Entry {
    ids: Vec<u16>,
    thumbnail: Option<usize>,
}
struct Grid {
    entries: Vec<Entry>,
    unlocked: usize,
    total: usize,
}
struct PreparedGrid {
    grid: Grid,
    images: Vec<Arc<RgbaImage>>,
}
impl PreparedGrid {
    fn read(
        game: Harmonia,
        seen: std::collections::BTreeSet<u16>,
        language: Language,
        ui: &dyn Archive,
        thumbs: &dyn Archive,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let catalog = game.gallery(cx)?;
        let [entries] = catalog.pages() else {
            bail!("unsupported LUCA gallery chapters")
        };
        // FHD has 23 entries in one chapter. Bound the resident thumbnails.
        ensure!(
            (1..=23).contains(&entries.len()),
            "unsupported LUCA gallery size"
        );
        let flags = seen
            .iter()
            .filter_map(|&id| catalog.flag(id))
            .collect::<std::collections::BTreeSet<_>>();
        let label = match language {
            Language::Japanese => "ext_completionrate",
            Language::English => "ext_completionrate_en",
            Language::SimplifiedChinese => "ext_completionrate_zc",
        };
        let mut images = vec![
            art(ui, "cgm_bg", [1920, 1080], cx)?,
            art(ui, "cgm_cursor", [568, 326], cx)?,
            art(ui, "cgm_cursor_on", [568, 326], cx)?,
            art(ui, label, [599, 77], cx)?,
            art(ui, "ext_pt", [768, 195], cx)?,
        ];
        let mut grid = Grid {
            entries: vec![],
            unlocked: 0,
            total: 0,
        };
        for (i, group) in entries.iter().enumerate() {
            let ids: Vec<_> = group
                .iter()
                .copied()
                .filter(|&id| catalog.flag(id).is_some_and(|bit| flags.contains(&bit)))
                .collect();
            grid.unlocked += ids.len();
            grid.total += group.len();
            let thumbnail = if ids.is_empty() {
                None
            } else {
                let name = format!("cggallery_ch01_{:03}", i + 1);
                images.push(art(thumbs, &name, [554, 312], cx)?);
                Some(images.len() - 1)
            };
            grid.entries.push(Entry { ids, thumbnail });
        }
        Ok(Self { grid, images })
    }
}

struct View {
    variation: usize,
    path: String,
    size: [u32; 2],
    slot: u32,
    top: Option<u32>,
}
pub(super) struct Album {
    client: ClientId,
    events: Arc<dyn Archive>,
    preparing: Option<Task<PreparedGrid>>,
    pending: Option<(usize, Task<Arc<RgbaImage>>)>,
    paths: Vec<String>,
    grid: Option<Grid>,
    selected: usize,
    pointer: Option<[i32; 2]>,
    view: Option<View>,
    layers: u32,
}

// Win64 0x6BAF0: the 568x326 frames extend seven pixels past the
// 554x312 logical thumbnail, whose stored width includes six padding pixels.
fn origin(index: usize) -> [i32; 2] {
    [
        89 + (index % 3) as i32 * 594,
        225 + (index % PER_PAGE / 3) as i32 * 358,
    ]
}
fn inside([x, y]: [i32; 2], [l, t, w, h]: [i32; 4]) -> bool {
    (l..l + w).contains(&x) && (t..t + h).contains(&y)
}
const LEFT: [i32; 4] = [788, 946, 80, 70];
const RIGHT: [i32; 4] = [1052, 946, 80, 70];

impl Album {
    pub(super) fn open(
        pool: &TaskPool,
        vm: &Scenario,
        game: Harmonia,
        language: Language,
        events: Arc<dyn Archive>,
        ui: Arc<dyn Archive>,
        thumbs: Arc<dyn Archive>,
    ) -> Result<Self> {
        let client = vm.client;
        let saved = vm.system.as_ref().context("missing LUCA system profile")?;
        let seen = saved
            .gallery()
            .mapped_images()
            .filter(|&id| saved.cg_unlocked(id))
            .collect();
        let preparing = pool.spawn(move |cancel| {
            let cx = DecodeContext::new(client).with_cancellation(cancel);
            PreparedGrid::read(game, seen, language, &*ui, &*thumbs, &cx)
        })?;
        Ok(Self {
            client,
            events,
            preparing: Some(preparing),
            pending: None,
            paths: vec![],
            grid: None,
            selected: 0,
            pointer: None,
            view: None,
            layers: 0,
        })
    }
    pub(super) fn loading(&self) -> bool {
        self.preparing.is_some() || self.pending.is_some()
    }
    pub(super) fn diagnostics(&self) -> Value {
        let entry = self.grid.as_ref().map(|g| &g.entries[self.selected]);
        json!({"loading":self.loading(),"entry":self.selected,"page":self.selected/PER_PAGE,
            "unlocked":self.grid.as_ref().map(|g|g.unlocked),"total":self.grid.as_ref().map(|g|g.total),
            "variations":entry.map(|e|e.ids.len()),
            "image":self.view.as_ref().and_then(|v|entry.map(|e|e.ids[v.variation]))})
    }
    fn request(&mut self, pool: &TaskPool, variation: usize, id: u16) -> Result<()> {
        let events = self.events.clone();
        let client = self.client;
        let job = pool.spawn(move |cancel| {
            let cx = DecodeContext::new(client).with_cancellation(cancel);
            let (_, data) = crate::stage::picture(&*events, u32::from(id), &cx)?;
            surface(client, data)
        })?;
        self.pending = Some((variation, job));
        Ok(())
    }
    pub(super) fn step(
        &mut self,
        host: &mut dyn HostServices,
        pool: &TaskPool,
        input: InputFrame,
        font: &str,
    ) -> Result<bool> {
        let key = input.buttons_pressed;
        if key & buttons::KEY_C != 0 {
            return Ok(true);
        }
        if key & BACK != 0 {
            if self.pending.take().is_none() && self.view.is_none() {
                return Ok(true);
            }
            if let Some(view) = self.view.take() {
                let draw = self.draw(host, font);
                draw.and(
                    host.release_image_resource(self.client, &view.path)
                        .map_err(Into::into),
                )?;
            }
            return Ok(false);
        }
        let pointer = [input.pointer_x, input.pointer_y];
        let moved = self.pointer.replace(pointer) != Some(pointer);
        if let Some(task) = &mut self.preparing {
            if let Some(prepared) = task.poll_owner()? {
                self.preparing = None;
                for (i, image) in prepared.images.into_iter().enumerate() {
                    let handle =
                        host.publish_image_resource(self.client, BASE + i as u32, image)?;
                    self.paths.push(handle.path.relative().to_owned());
                }
                self.grid = Some(prepared.grid);
                self.draw(host, font)?;
            }
            return Ok(false);
        }
        if let Some((variation, job)) = &mut self.pending {
            if let Some(image) = job.poll_owner()? {
                let size = image.size();
                let slot = self.view.as_ref().map_or(32, |v| v.slot ^ 1);
                let handle = host.publish_image_resource(self.client, BASE + slot, image)?;
                let old = self.view.replace(View {
                    variation: *variation,
                    path: handle.path.relative().to_owned(),
                    size,
                    slot,
                    top: None,
                });
                self.pending = None;
                let draw = self.draw(host, font);
                if let Some(old) = old {
                    host.release_image_resource(self.client, &old.path)?;
                }
                draw?;
            }
            return Ok(false);
        }
        let grid = self.grid.as_ref().context("missing LUCA gallery grid")?;
        let ids = &grid.entries[self.selected].ids;
        if let Some(view) = &mut self.view {
            // EVENTCG 1045 is 60 pixels taller than the logical canvas.
            if view.size[0] == 1920
                && view.size[1] > 1080
                && key & (buttons::SPACE | buttons::UP | buttons::DOWN) != 0
            {
                let limit = view.size[1] - 1080;
                view.top = if key & buttons::SPACE != 0 {
                    if view.top.is_some() {
                        None
                    } else {
                        Some(limit / 2)
                    }
                } else if key & buttons::UP != 0 {
                    Some(view.top.unwrap_or(limit / 2).saturating_sub(30))
                } else {
                    Some((view.top.unwrap_or(limit / 2) + 30).min(limit))
                };
                self.draw(host, font)?;
                return Ok(false);
            }
            let offset = if key & (PREV | buttons::LEFT | buttons::UP) != 0 {
                ids.len() - 1
            } else if key & (NEXT | buttons::RIGHT | buttons::DOWN | ADVANCE) != 0 {
                1
            } else {
                return Ok(false);
            };
            let next = (view.variation + offset) % ids.len();
            if next != view.variation {
                self.request(pool, next, ids[next])?;
            }
            return Ok(false);
        }
        let start = self.selected / PER_PAGE * PER_PAGE;
        let length = grid.entries.len();
        let count = (length - start).min(PER_PAGE);
        let click = key & buttons::MOUSE_LEFT != 0;
        let before = self.selected;
        let mut activate = key & (buttons::ENTER | buttons::SPACE) != 0;
        let prev = key & PREV != 0 || click && inside(pointer, LEFT);
        let next = key & NEXT != 0 || click && inside(pointer, RIGHT);
        if prev || next {
            let pages = length.div_ceil(PER_PAGE);
            let page = (start / PER_PAGE + if prev { pages - 1 } else { 1 }) % pages;
            self.selected = (page * PER_PAGE + self.selected % PER_PAGE).min(length - 1);
        } else if let Some((_, direction)) = [
            (buttons::LEFT, GridDirection::Left),
            (buttons::RIGHT, GridDirection::Right),
            (buttons::UP, GridDirection::Up),
            (buttons::DOWN, GridDirection::Down),
        ]
        .into_iter()
        .find(|(mask, _)| key & mask != 0)
        {
            self.selected = start
                + grid_neighbor((self.selected - start) as i32, count as u32, 3, direction)?
                    as usize;
        } else if click || moved && key == 0 {
            for index in start..start + count {
                let [x, y] = origin(index);
                if inside(pointer, [x, y, 554, 312]) {
                    self.selected = index;
                    activate = click;
                    break;
                }
            }
        }
        let first = grid.entries[self.selected].ids.first().copied();
        if before != self.selected {
            self.draw(host, font)?;
        }
        if activate && let Some(id) = first {
            self.request(pool, 0, id)?;
        }
        Ok(false)
    }
    fn draw(&mut self, host: &mut dyn HostServices, font: &str) -> Result<()> {
        let grid = self.grid.as_ref().context("missing LUCA gallery grid")?;
        let mut layers = vec![];
        let mut put = |rect: Value, paint: Value| {
            let i = layers.len() as u32;
            layers.push(
                json!({"op":"put","layer":{"id":BASE+i,"order":[10,i],"rect":rect,"paint":paint}}),
            );
        };
        let image = |path: &str| json!({"kind":"image","asset":path});
        let label = |text: String, size: u16| json!({"kind":"text","font":font,"text":text,"size":size,"color":[92,76,60,255]});
        if let Some(view) = &self.view {
            let [w, h] = view.size.map(|v| v as f32);
            let scale = if view.top.is_some() {
                1.
            } else {
                (1920. / w).min(1080. / h)
            };
            let (w, h) = (w * scale, h * scale);
            let y = view
                .top
                .map_or((1080. - h) * 0.5, |offset| -(offset as f32));
            put(
                json!([0, 0, 1920, 1080]),
                json!({"kind":"solid","color":[0,0,0,255]}),
            );
            put(json!([(1920. - w) * 0.5, y, w, h]), image(&view.path));
        } else {
            let page = self.selected / PER_PAGE;
            let start = page * PER_PAGE;
            put(json!([0, 0, 1920, 1080]), image(&self.paths[0]));
            put(json!([1240, 118, 599, 77]), image(&self.paths[3]));
            for (index, entry) in grid.entries.iter().enumerate().skip(start).take(PER_PAGE) {
                let [x, y] = origin(index);
                let frame = if index == self.selected { 2 } else { 1 };
                put(json!([x - 7, y - 7, 568, 326]), image(&self.paths[frame]));
                if let Some(slot) = entry.thumbnail {
                    put(json!([x, y, 554, 312]), image(&self.paths[slot]));
                } else {
                    put(
                        json!([x + 241, y + 134, 110, 54]),
                        label("- - -".into(), 32),
                    );
                }
            }
            // ext_pt stores the brown completion digits and arrows above
            // a smaller row of black page numbers with a slash in cell 10.
            let mut sprite = |x: i32, y: i32, [u, v, w, h]: [u32; 4]| {
                let i = layers.len() as u32;
                let uv = [
                    u as f32 / 768.,
                    v as f32 / 195.,
                    (u + w) as f32 / 768.,
                    (v + h) as f32 / 195.,
                ];
                layers.push(json!({"op":"put","layer":{"id":BASE+i,"order":[10,i],
                    "rect":[x,y,w,h],"uv":uv,"paint":image(&self.paths[4])}}));
            };
            let percent = (100 * grid.unlocked / grid.total).to_string();
            for (pos, digit) in percent.bytes().rev().enumerate() {
                sprite(
                    1736 - 49 * pos as i32,
                    125,
                    [52 * u32::from(digit - b'0'), 0, 52, 60],
                );
            }
            for (rect, u) in [(LEFT, 524), (RIGHT, 580)] {
                sprite(rect[0] + 17, rect[1] + 9, [u, 10, 46, 50]);
            }
            for (pos, digit) in [page + 1, 10, grid.entries.len().div_ceil(PER_PAGE)]
                .into_iter()
                .enumerate()
            {
                sprite(905 + 40 * pos as i32, 961, [30 * digit as u32, 64, 30, 42]);
            }
        }
        let count = layers.len() as u32;
        layers.extend((count..self.layers).map(|i| json!({"op":"remove","id":BASE+i})));
        host.submit_engine(
            self.client,
            1,
            &serde_json::to_vec(&json!({"layers":layers}))?,
        )?;
        self.layers = count;
        Ok(())
    }
    pub(super) fn close(mut self, host: &mut dyn HostServices) -> Result<()> {
        self.pending = None;
        self.preparing = None;
        let mut result = Ok(());
        if self.layers > 0 {
            let layers: Vec<_> = (0..self.layers)
                .map(|i| json!({"op":"remove","id":BASE+i}))
                .collect();
            result = host
                .submit_engine(
                    self.client,
                    1,
                    &serde_json::to_vec(&json!({"layers":layers}))?,
                )
                .map(|_| ())
                .map_err(Into::into);
        }
        for path in self.paths.into_iter().chain(self.view.map(|v| v.path)) {
            result = result.and(
                host.release_image_resource(self.client, &path)
                    .map_err(Into::into),
            );
        }
        result
    }
}
