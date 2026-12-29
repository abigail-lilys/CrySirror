// SPDX-License-Identifier: MPL-2.0
//! Harmonia save browser. Read one selected slot again before requesting a staged restore.
//! The worker decodes one sheet at a time. Only the owner publishes it.
use super::panel::{art, surface};
use super::*;
use crate::save::{QUICK_SLOT, StoryFiles, write::Snapshot};
use crysirror_core::image_processing::{ImageJob, ImageProcessState};
use crysirror_core::native_restore::{OriginalRestoreStatus, OriginalRestoreTicket};
use crysirror_core::{image_processing::RgbaImage, service::ClientStorage};
use crysirror_resource::Archive;
use crysirror_scene::ui::navigation::{GridDirection, grid_neighbor};
use serde_json::Value;
use std::collections::BTreeMap;

const BASE: u32 = 0x4c55_5000;
const COUNT: usize = 12;
const PREV: [i32; 4] = [716, 914, 110, 84];
const NEXT: [i32; 4] = [1094, 914, 110, 84];

#[derive(Clone)]
struct Source {
    game: Harmonia,
    language: Language,
    storage: Arc<dyn ClientStorage>,
    parts: Arc<dyn Archive>,
    mode: Mode,
}

enum Cell {
    Empty,
    Broken,
    Ready {
        revision: [u64; 3],
        image: usize,
        location: Location,
        summary: crate::save::StorySummary,
        caption: String,
    },
}
struct Page {
    files: Arc<BTreeMap<u8, StoryFiles>>,
    numbers: Vec<u8>,
    index: usize,
    cells: Vec<Cell>,
}
impl Page {
    fn pages(&self) -> usize {
        self.numbers.len().div_ceil(COUNT)
    }
    fn number(&self, selected: usize) -> u8 {
        self.numbers[self.index * COUNT + selected]
    }
}
struct PreparedPage {
    chrome: Vec<Arc<RgbaImage>>,
    page: Page,
    images: Vec<Arc<RgbaImage>>,
}
impl Source {
    fn prepare(
        self,
        cx: &DecodeContext,
        request: Option<(Arc<BTreeMap<u8, StoryFiles>>, usize)>,
    ) -> Result<PreparedPage> {
        let mut images = vec![];
        let mut chrome = vec![];
        let (files, requested) = if let Some((files, index)) = request {
            (files, Some(index))
        } else {
            let files = StoryFiles::list(&*self.storage, cx)?;
            if !self.mode.quick() {
                let [bg, blank, selected] = match self.mode {
                    Mode::Save => ["save_bg", "save_blank", "save_blank_ov"],
                    _ => ["load_bg", "load_blank", "load_blank_ov"],
                };
                chrome.push(art(&*self.parts, bg, CANVAS, cx)?);
                for name in [blank, "broken_data", selected] {
                    chrome.push(art(&*self.parts, name, [372, 212], cx)?);
                }
            }
            (Arc::new(files), None)
        };
        let numbers = self.mode.numbers(&files);
        let index = requested.unwrap_or_else(|| {
            numbers
                .iter()
                .position(|n| files.contains_key(n))
                .unwrap_or(0)
                / COUNT
        });
        let mut cells = Vec::new();
        for n in numbers
            .chunks(COUNT)
            .nth(index)
            .context("missing LUCA slot page")?
        {
            cx.check_cancelled()?;
            let Some(entry) = files.get(n) else {
                cells.push(Cell::Empty);
                continue;
            };
            let Ok((slot, revision)) = entry
                .read(&*self.storage, cx)
                .and_then(|b| Ok((b.preview(&self.game, cx)?, b.revision())))
            else {
                // A broken slot must not block access to any other slot.
                cx.check_cancelled()?;
                cells.push(Cell::Broken);
                continue;
            };
            let (title, text) = slot.info.localized(self.language);
            let fallback;
            let text = if text.is_empty() {
                fallback = slot
                    .captions
                    .iter()
                    .map(|line| line.localized(self.language))
                    .collect::<String>();
                fallback.as_str()
            } else {
                text
            };
            let t = slot.info.time;
            let caption = format!(
                "{:04}-{:02}-{:02}  {:02}:{:02}:{:02}     {}\n{}",
                t.year,
                t.month,
                t.day,
                t.hour,
                t.minute,
                t.second,
                one_line(title, 34),
                one_line(text, 54)
            );
            cells.push(Cell::Ready {
                revision,
                image: images.len(),
                location: slot.location,
                summary: slot.summary,
                caption,
            });
            images.push(surface(cx.client, slot.thumbnail)?);
        }
        Ok(PreparedPage {
            page: Page {
                files,
                numbers,
                index,
                cells,
            },
            images,
            chrome,
        })
    }
}
fn one_line(s: &str, max: usize) -> String {
    let mut chars = s.chars().map(|v| if v.is_control() { ' ' } else { v });
    let mut line = chars.by_ref().take(max).collect::<String>();
    if chars.next().is_some() {
        line.push('…')
    }
    line
}

// 0x1C1900 specifies four columns, three rows and a 388x228 pitch.
fn origin(index: usize) -> [i32; 2] {
    [
        194 + 388 * (index % 4) as i32,
        184 + 228 * (index / 4) as i32,
    ]
}
fn inside([x, y]: [i32; 2], [l, t, w, h]: [i32; 4]) -> bool {
    (l..l + w).contains(&x) && (t..t + h).contains(&y)
}

const EXIT: u64 = buttons::ESCAPE | buttons::KEY_L | buttons::MOUSE_RIGHT;

enum SlotRead {
    Settle,
    Reading(Task<Arc<[u8]>>),
}

enum Save {
    Settle,
    Capture {
        image: ImageJob,
        clock: Box<dyn CivilTimeQuery>,
        snapshot: Snapshot,
        backlog: crate::save::write::Backlog,
        banks: Arc<Banks>,
    },
    Write(Task<Saved>),
}

enum Saved {
    Quick,
    Sheet(PreparedPage),
}
#[derive(serde::Serialize)]
#[serde(untagged)]
enum SlotError {
    Scene(String),
    Operation(String),
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Both,
    Load,
    Save,
    QuickSave,
    QuickLoad,
}
const ACCEPT: [i32; 4] = [986, 708, 388, 84];
const CANCEL: [i32; 4] = [546, 708, 388, 84];

impl Mode {
    fn quick(self) -> bool {
        matches!(self, Self::QuickSave | Self::QuickLoad)
    }
    fn can_save(self, number: u8) -> bool {
        match self {
            Self::Save | Self::Both => (1..QUICK_SLOT).contains(&number),
            Self::QuickSave => number == QUICK_SLOT,
            Self::Load | Self::QuickLoad => false,
        }
    }
    fn numbers(self, files: &BTreeMap<u8, StoryFiles>) -> Vec<u8> {
        if self.quick() {
            return vec![QUICK_SLOT];
        }
        let mut numbers: Vec<_> = (1..QUICK_SLOT).collect();
        if self != Self::Save {
            // Keep pre-existing CrySirror slots accessible for import only.
            numbers.extend(files.range(QUICK_SLOT + 1..).map(|(&n, _)| n));
        }
        numbers
    }
}

fn confirm(input: InputFrame) -> bool {
    input.buttons_pressed & (buttons::ENTER | buttons::SPACE) != 0
        || input.buttons_pressed & buttons::MOUSE_LEFT != 0
            && inside([input.pointer_x, input.pointer_y], ACCEPT)
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Overwrite {
    Cancel,
    Replace,
}

pub(super) struct Browser {
    overwrite: Option<Overwrite>,
    saving: Option<Box<Save>>,
    client: ClientId,
    source: Source,
    pending: Option<Task<PreparedPage>>,
    read: Option<SlotRead>,
    ticket: Option<OriginalRestoreTicket>,
    error: Option<SlotError>,
    page: Option<Page>,
    selected: usize,
    pointer: Option<[i32; 2]>,
    chrome: Vec<String>,
    paths: Vec<String>,
    generation: u32,
    layers: u32,
}

impl Browser {
    pub(super) fn open(
        pool: &TaskPool,
        client: ClientId,
        game: Harmonia,
        language: Language,
        storage: Arc<dyn ClientStorage>,
        parts: Arc<dyn Archive>,
        mode: Mode,
    ) -> Result<Self> {
        let source = Source {
            game,
            language,
            storage,
            parts,
            mode,
        };
        let job = source.clone();
        let pending = pool.spawn(move |cancel| {
            job.prepare(&DecodeContext::new(client).with_cancellation(cancel), None)
        })?;
        Ok(Self {
            client,
            source,
            saving: None,
            overwrite: None,
            pending: Some(pending),
            read: None,
            ticket: None,
            error: None,
            page: None,
            selected: 0,
            pointer: None,
            chrome: vec![],
            paths: vec![],
            generation: 0,
            layers: 0,
        })
    }
    pub(super) fn loading(&self) -> bool {
        self.saving.is_some()
            || self.pending.is_some()
            || self.read.is_some()
            || self.ticket.is_some()
    }
    pub(super) fn diagnostics(&self) -> Value {
        let Some(page) = &self.page else {
            return json!({"loading":true});
        };
        let (state, at, summary) = match &page.cells[self.selected] {
            Cell::Empty => ("empty", None, None),
            Cell::Broken => ("invalid", None, None),
            Cell::Ready {
                location, summary, ..
            } => (
                "preview",
                Some([location.chapter as usize, location.pc]),
                Some(summary),
            ),
        };
        json!({"loading":self.loading(),"slot":page.number(self.selected),"state":state,"overwrite":self.overwrite,"location":at,"summary":summary,"error":self.error})
    }
    pub(super) fn retirement(&self, layers: &mut Vec<Value>, paths: &mut Vec<String>) {
        layers.extend((0..self.layers).map(|i| json!({"op":"remove","id":BASE+i})));
        paths.extend(self.chrome.iter().chain(&self.paths).cloned());
    }
    // Keep the action buttons outside the selected thumbnail. A double
    // click on the last row must never also confirm the replacement.
    fn dialog_offset(&self) -> i32 {
        if self.overwrite.is_some() && self.selected >= 8 {
            -180
        } else {
            0
        }
    }
    fn dialog_click(&self, input: InputFrame, rect: [i32; 4]) -> bool {
        input.buttons_pressed & buttons::MOUSE_LEFT != 0
            && inside(
                [
                    input.pointer_x,
                    input.pointer_y.saturating_sub(self.dialog_offset()),
                ],
                rect,
            )
    }
    fn cancel_requested(&self, input: InputFrame) -> bool {
        input.buttons_pressed & EXIT != 0
            || (self.source.mode.quick() || self.overwrite.is_some())
                && self.dialog_click(input, CANCEL)
    }
    pub(super) fn capture_requested(&mut self, input: InputFrame) -> bool {
        let keys = input.buttons_pressed;
        if matches!(self.source.mode, Mode::Load | Mode::QuickLoad) || self.cancel_requested(input)
        {
            return false;
        }
        if matches!(self.saving.as_deref(), Some(Save::Settle)) {
            return true;
        }
        if self.loading() {
            return false;
        }
        if let Some(choice) = self.overwrite {
            if keys & buttons::MOUSE_LEFT != 0 {
                return self.dialog_click(input, ACCEPT);
            }
            return choice == Overwrite::Replace && keys & (buttons::ENTER | buttons::SPACE) != 0;
        }
        if self.source.mode == Mode::QuickSave {
            return self.error.is_none() && confirm(input);
        }
        if self.source.mode == Mode::Save {
            if keys & buttons::MOUSE_LEFT != 0 {
                let point = [input.pointer_x, input.pointer_y];
                if let Some(page) = &self.page
                    && let Some(i) = (0..page.cells.len()).find(|&i| {
                        let [x, y] = origin(i);
                        inside(point, [x, y, 368, 208]) && !matches!(page.cells[i], Cell::Broken)
                    })
                {
                    self.selected = i;
                    return true;
                }
                return false;
            }
            if keys & (buttons::ENTER | buttons::SPACE) != 0 {
                return true;
            }
        }
        keys & buttons::KEY_S != 0
    }

    pub(super) fn begin_save(
        &mut self,
        host: &mut dyn HostServices,
        machine: &Machine,
        window: &Window,
        stage: &mut Stage,
        mixer: &Mixer,
        font: &str,
    ) -> Result<()> {
        let page = self.page.as_ref().context("missing LUCA save sheet")?;
        let number = page.number(self.selected);
        if !self.source.mode.can_save(number) || matches!(page.cells[self.selected], Cell::Broken) {
            return Ok(());
        }
        self.error = None;
        if number < QUICK_SLOT && matches!(page.cells[self.selected], Cell::Ready { .. }) {
            if self.overwrite.is_none() {
                self.overwrite = Some(Overwrite::Cancel);
                return self.draw(host, font);
            }
            self.overwrite = Some(Overwrite::Replace);
        }
        // DRAW can overlap the input wait. Keep the selected slot and
        // receipt, then capture the final picture after the host blend.
        if !stage.settle_for_save(host)? {
            if self.saving.is_none() {
                self.saving = Some(Box::new(Save::Settle));
                self.draw(host, font)?;
            }
            return Ok(());
        }
        self.saving = None;
        let snapshot = match window.snapshot(&machine.vm, host, stage, mixer) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.overwrite = None;
                self.error = Some(SlotError::Scene(format!("{error:#}")));
                return self.draw(host, font);
            }
        };
        let capture = (|| -> Result<Save> {
            let clock = host.begin_civil_time(self.client)?;
            ensure!(clock.client() == self.client, "foreign LUCA clock query");
            // Picture groups 0..7 only. Neither MESSAGE nor the slot grid
            // should appear in the frozen thumbnail.
            let image =
                host.begin_layer_prefix_image_over(self.client, CANVAS, [8, 0], [0, 0, 0, 255])?;
            Ok(Save::Capture {
                clock,
                image,
                snapshot,
                backlog: window.backlog.clone(),
                banks: machine.banks.clone(),
            })
        })();
        match capture {
            Ok(save) => self.saving = Some(Box::new(save)),
            Err(error) => {
                self.overwrite = None;
                self.error = Some(SlotError::Operation(format!("{error:#}")));
            }
        }
        self.draw(host, font)
    }
    fn poll_save(&mut self, pool: &TaskPool) -> Result<Option<Saved>> {
        let Some(mut save) = self.saving.take() else {
            return Ok(None);
        };
        match &mut *save {
            Save::Settle => bail!("LUCA pending capture needs the live stage"),
            Save::Write(job) => {
                let result = job.poll_owner()?;
                if result.is_none() {
                    self.saving = Some(save)
                }
                Ok(result)
            }
            Save::Capture { clock, image, .. } => {
                let time = match clock.poll()? {
                    CivilTimeState::Failed(reason) => bail!("LUCA save clock: {reason}"),
                    CivilTimeState::Pending => {
                        self.saving = Some(save);
                        return Ok(None);
                    }
                    CivilTimeState::Ready(time) => time,
                };
                let pixels = match image.poll()? {
                    ImageProcessState::Pending => {
                        self.saving = Some(save);
                        return Ok(None);
                    }
                    ImageProcessState::Failed(reason) => bail!("LUCA thumbnail: {reason}"),
                    ImageProcessState::Ready(image) => image,
                };
                let Save::Capture {
                    snapshot,
                    backlog,
                    banks,
                    ..
                } = *save
                else {
                    unreachable!()
                };
                let client = self.client;
                let page = self.page.as_ref().context("missing LUCA save page")?;
                let index = page.index;
                let number = page.number(self.selected);
                let replace = match page.cells[self.selected] {
                    Cell::Ready { revision, .. }
                        if number == QUICK_SLOT || self.overwrite == Some(Overwrite::Replace) =>
                    {
                        Some(revision)
                    }
                    Cell::Empty => None,
                    _ => bail!("invalid LUCA save selection"),
                };
                let job = self.source.clone();
                self.saving = Some(Box::new(Save::Write(pool.spawn(move |cancel| {
                    let cx = DecodeContext::new(client).with_cancellation(cancel);
                    let (bytes, story) =
                        snapshot.encode(&job.game, &cx, &backlog, time, &*pixels)?;
                    // Check the same resource and placement constraints as load.
                    let task = banks
                        .pictures()?
                        .saved(&job.game, story.current(), job.language, &cx)?
                        .task;
                    Mixer::new(client).restore(
                        &story.current().audio,
                        &banks,
                        &cx,
                        &mut vec![],
                        task == crate::save::SceneTask::Horror,
                    )?;
                    if let Some(revision) = replace {
                        bytes.replace(&*job.storage, &cx, number, revision)?;
                    } else {
                        bytes.create(&*job.storage, &cx, number)?;
                    }
                    if job.mode == Mode::QuickSave {
                        return Ok(Saved::Quick);
                    }
                    let files = StoryFiles::list(&*job.storage, &cx)?;
                    job.prepare(&cx, Some((Arc::new(files), index)))
                        .map(Saved::Sheet)
                })?)));
                Ok(None)
            }
        }
    }
    fn poll_load(
        &mut self,
        host: &mut dyn HostServices,
        pool: &TaskPool,
        stage: &mut Stage,
    ) -> Result<()> {
        if matches!(self.read, Some(SlotRead::Settle)) {
            if !stage.settle_for_restore(host)? {
                return Ok(());
            }
            // Recheck the selected revision after the last outgoing effect.
            let page = self.page.as_ref().context("missing LUCA load page")?;
            let Cell::Ready { revision, .. } = page.cells[self.selected] else {
                bail!("LUCA selection changed while waiting for load")
            };
            let client = self.client;
            let number = page.number(self.selected);
            let storage = self.source.storage.clone();
            self.read = Some(SlotRead::Reading(pool.spawn(move |cancel| {
                let cx = DecodeContext::new(client).with_cancellation(cancel);
                let files = StoryFiles::list(&*storage, &cx)?;
                let bytes = files
                    .get(&number)
                    .context("LUCA slot disappeared")?
                    .read(&*storage, &cx)?;
                ensure!(
                    bytes.revision() == revision,
                    "LUCA slot changed since preview"
                );
                cx.check_cancelled()?;
                Ok(bytes.data.into())
            })?));
            return Ok(());
        }
        if let Some(SlotRead::Reading(task)) = &mut self.read {
            let Some(bytes) = task.poll_owner()? else {
                return Ok(());
            };
            self.read = None;
            self.ticket = Some(host.request_original_save_restore(self.client, bytes)?);
        }
        if let Some(ticket) = self.ticket {
            let status = host.original_save_restore_request_status(self.client, ticket)?;
            if matches!(
                status,
                OriginalRestoreStatus::Preparing | OriginalRestoreStatus::Ready
            ) {
                return Ok(());
            }
            host.release_original_save_restore_request(self.client, ticket)?;
            self.ticket = None;
            match status {
                OriginalRestoreStatus::Failed(error) => return Err(error.into()),
                OriginalRestoreStatus::Cancelled => bail!("LUCA restore cancelled"),
                _ => bail!("unexpected LUCA restore receipt"),
            }
        }
        Ok(())
    }
    pub(super) fn step(
        &mut self,
        host: &mut dyn HostServices,
        pool: &TaskPool,
        input: InputFrame,
        font: &str,
        stage: &mut Stage,
    ) -> Result<bool> {
        let key = input.buttons_pressed;
        let exit = self.cancel_requested(input);
        if self.saving.is_some()
            && !(exit
                && matches!(
                    self.saving.as_deref(),
                    Some(Save::Settle | Save::Capture { .. })
                ))
        {
            let capturing = matches!(self.saving.as_deref(), Some(Save::Capture { .. }));
            match self.poll_save(pool) {
                Ok(Some(Saved::Quick)) => return Ok(true),
                Ok(Some(Saved::Sheet(page))) => {
                    self.overwrite = None;
                    self.publish(host, font, page)?;
                }
                // The worker now owns publication. Remove the cancellation button.
                Ok(None)
                    if capturing
                        && (self.overwrite.is_some() || self.source.mode.quick())
                        && matches!(self.saving.as_deref(), Some(Save::Write(_))) =>
                {
                    self.draw(host, font)?;
                }
                Ok(None) => {}
                Err(error) => {
                    self.overwrite = None;
                    self.error = Some(SlotError::Operation(format!("{error:#}")));
                    self.draw(host, font)?;
                }
            }
            return Ok(false);
        }
        if let Some(choice) = self.overwrite {
            // The page, selection and revision stay pinned until cancellation
            // or publication. Only capture_requested accepts a replacement.
            self.pointer = Some([input.pointer_x, input.pointer_y]);
            let next = if exit
                || key & (buttons::ENTER | buttons::SPACE) != 0 && choice == Overwrite::Cancel
            {
                self.saving = None;
                None
            } else if key & buttons::RIGHT != 0 {
                Some(Overwrite::Replace)
            } else if key & buttons::LEFT != 0 {
                Some(Overwrite::Cancel)
            } else {
                Some(choice)
            };
            if next != self.overwrite {
                self.overwrite = next;
                self.draw(host, font)?;
            }
            return Ok(false);
        }
        if exit {
            return Ok(true);
        }
        if self.read.is_some() || self.ticket.is_some() {
            if let Err(error) = self.poll_load(host, pool, stage) {
                self.read = None;
                self.error = Some(SlotError::Operation(format!("{error:#}")));
                self.draw(host, font)?;
            }
            return Ok(false);
        }
        let point = [input.pointer_x, input.pointer_y];
        let moved = self.pointer.replace(point) != Some(point);
        if let Some(job) = &mut self.pending {
            if let Some(data) = job.poll_owner()? {
                self.pending = None;
                self.publish(host, font, data)?;
            }
            return Ok(false);
        }
        let page = self.page.as_ref().context("missing LUCA save page")?;
        if self.source.mode.quick() {
            if self.source.mode == Mode::QuickLoad
                && self.error.is_none()
                && confirm(input)
                && matches!(page.cells[0], Cell::Ready { .. })
            {
                self.read = Some(SlotRead::Settle);
                self.draw(host, font)?;
            }
            return Ok(false);
        }
        if self.source.mode != Mode::Save && key & buttons::KEY_R != 0
            || self.source.mode == Mode::Load && key & (buttons::ENTER | buttons::SPACE) != 0
        {
            if matches!(page.cells[self.selected], Cell::Ready { .. }) {
                self.error = None;
                self.read = Some(SlotRead::Settle);
                self.draw(host, font)?;
            }
            return Ok(false);
        }
        let click = key & buttons::MOUSE_LEFT != 0;
        let prev =
            key & (buttons::WHEEL_UP | buttons::PAGE_UP) != 0 || click && inside(point, PREV);
        let next =
            key & (buttons::WHEEL_DOWN | buttons::PAGE_DOWN) != 0 || click && inside(point, NEXT);
        if (prev || next) && page.pages() > 1 {
            let index = (page.index + if prev { page.pages() - 1 } else { 1 }) % page.pages();
            self.error = None;
            let files = page.files.clone();
            let job = self.source.clone();
            let client = self.client;
            self.pending = Some(pool.spawn(move |cancel| {
                job.prepare(
                    &DecodeContext::new(client).with_cancellation(cancel),
                    Some((files, index)),
                )
            })?);
            return Ok(false);
        }
        let before = self.selected;
        if let Some((_, direction)) = [
            (buttons::UP, GridDirection::Up),
            (buttons::DOWN, GridDirection::Down),
            (buttons::RIGHT, GridDirection::Right),
            (buttons::LEFT, GridDirection::Left),
        ]
        .into_iter()
        .find(|(mask, _)| key & mask != 0)
        {
            self.selected =
                grid_neighbor(before as i32, page.cells.len() as u32, 4, direction)? as usize;
        } else if click || moved && key == 0 {
            for i in 0..page.cells.len() {
                let [x, y] = origin(i);
                if inside(point, [x, y, 368, 208]) {
                    self.selected = i;
                    break;
                }
            }
        }
        if self.source.mode == Mode::Load && click {
            let [x, y] = origin(self.selected);
            if inside(point, [x, y, 368, 208])
                && matches!(page.cells[self.selected], Cell::Ready { .. })
            {
                self.error = None;
                self.read = Some(SlotRead::Settle);
            }
        }
        if before != self.selected || self.read.is_some() {
            self.error = None;
            self.draw(host, font)?;
        }
        Ok(false)
    }
    fn publish(
        &mut self,
        host: &mut dyn HostServices,
        font: &str,
        data: PreparedPage,
    ) -> Result<()> {
        if self.page.is_none() {
            self.selected = data
                .page
                .cells
                .iter()
                .position(|v| matches!(v, Cell::Empty) == (self.source.mode == Mode::Save))
                .unwrap_or(0);
            for (i, img) in data.chrome.into_iter().enumerate() {
                let h = host.publish_image_resource(self.client, BASE + i as u32, img)?;
                self.chrome.push(h.path.relative().to_owned());
            }
        }
        self.generation ^= 1;
        let old = std::mem::take(&mut self.paths);
        let result = (|| -> Result<()> {
            for (i, img) in data.images.into_iter().enumerate() {
                let slot = BASE + 16 + self.generation * 16 + i as u32;
                let h = host.publish_image_resource(self.client, slot, img)?;
                self.paths.push(h.path.relative().to_owned());
            }
            self.selected = self.selected.min(data.page.cells.len() - 1);
            self.page = Some(data.page);
            self.draw(host, font)
        })();
        result.and(self.release(host, old))
    }
    fn draw(&mut self, host: &mut dyn HostServices, font: &str) -> Result<()> {
        let page = self.page.as_ref().context("missing LUCA save sheet")?;
        let mut layers = vec![];
        let mut put = |rect: [i32; 4], paint: Value| {
            let i = layers.len() as u32;
            layers.push(
                json!({"op":"put","layer":{"id":BASE+i,"order":[10,i],"rect":rect,"paint":paint}}),
            );
        };
        let image = |path: &str| json!({"kind":"image","asset":path});
        let label = |text: &str, size: u16| json!({"kind":"text","font":font,"text":text,"size":size,"color":[18,76,116,255]});
        let (heading, empty, broken) = match self.source.language {
            Language::Japanese => (
                "S でセーブ　R でロード",
                "データなし",
                "データを読み取れません",
            ),
            Language::English => ("S to save    R to load", "Empty slot", "Unreadable save"),
            Language::SimplifiedChinese => ("按 S 保存    按 R 读档", "空存档位", "无法读取此存档"),
        };
        let heading = if self.source.mode == Mode::Load && self.error.is_some() {
            match self.source.language {
                Language::Japanese => "ロードに失敗しました。Esc で戻ります。",
                Language::English => "Load failed. Press Esc to go back.",
                Language::SimplifiedChinese => "读档失败。按 Esc 返回。",
            }
        } else if self.source.mode == Mode::Load && self.read.is_none() && self.ticket.is_none() {
            match self.source.language {
                Language::Japanese => "Enter でロード　Esc で戻る",
                Language::English => "Enter to load    Esc to go back",
                Language::SimplifiedChinese => "按 Enter 读档    按 Esc 返回",
            }
        } else if matches!(self.error, Some(SlotError::Scene(_))) {
            match self.source.language {
                Language::Japanese => {
                    "ここではセーブできません。Esc で戻り、画面が落ち着いてからお試しください。"
                }
                Language::English => {
                    "Cannot save this scene. Press Esc and retry once the picture settles."
                }
                Language::SimplifiedChinese => {
                    "当前画面无法保存。按 Esc 返回，等画面静止后或在下一句重试。"
                }
            }
        } else if self.error.is_some() {
            match self.source.language {
                Language::Japanese => "セーブデータの操作に失敗しました。Esc でゲームに戻ります。",
                Language::English => "Save or load failed. Press Esc to resume your game.",
                Language::SimplifiedChinese => "存读档失败，按 Esc 返回当前剧情。",
            }
        } else if self.saving.is_some() {
            match self.source.language {
                Language::Japanese => "セーブ中…",
                Language::English => "Saving…",
                Language::SimplifiedChinese => "正在保存…",
            }
        } else if self.read.is_some() || self.ticket.is_some() {
            match self.source.language {
                Language::Japanese => "ロード中…",
                Language::English => "Loading…",
                Language::SimplifiedChinese => "正在读档…",
            }
        } else if self.source.mode == Mode::Save {
            match self.source.language {
                Language::Japanese => "スロットを選んで Enter でセーブ　Esc で戻る",
                Language::English => "Choose a slot and press Enter to save    Esc to go back",
                Language::SimplifiedChinese => "选择存档位按 Enter 保存    按 Esc 返回",
            }
        } else {
            heading
        };
        let current = &page.cells[self.selected];
        let caption = match current {
            Cell::Empty => empty,
            Cell::Broken => broken,
            Cell::Ready { caption, .. } => caption,
        };
        if self.source.mode.quick() || self.overwrite.is_some() {
            let [save, overwrite, load, cancel] = match self.source.language {
                Language::Japanese => [
                    "クイックセーブ",
                    "上書きする",
                    "クイックロード",
                    "キャンセル",
                ],
                Language::English => ["Quick Save", "Overwrite", "Quick Load", "Cancel"],
                Language::SimplifiedChinese => ["快速存档", "覆盖存档", "快速读档", "取消"],
            };
            let ready = matches!(current, Cell::Ready { .. });
            let saving = self.source.mode == Mode::QuickSave || self.overwrite.is_some();
            let prompt;
            let title = if self.error.is_some() || self.loading() {
                heading
            } else if self.overwrite.is_some() {
                let number = page.number(self.selected);
                prompt = match self.source.language {
                    Language::Japanese => {
                        format!("#{number:03} に上書きしますか？　← → で選択　Enter で決定")
                    }
                    Language::English => {
                        format!("Overwrite slot #{number:03}?    ← → to choose    Enter to confirm")
                    }
                    Language::SimplifiedChinese => {
                        format!("覆盖存档 #{number:03}？    按 ← → 选择    按 Enter 确认")
                    }
                };
                &prompt
            } else if saving {
                save
            } else {
                load
            };
            let solid = |color: [u8; 4]| json!({"kind":"solid","color":color});
            put([0, 0, 1920, 1080], solid([5, 14, 28, 172]));
            let mut put = |mut rect: [i32; 4], paint: Value| {
                rect[1] += self.dialog_offset();
                put(rect, paint);
            };
            put([396, 220, 1128, 628], solid([240, 248, 253, 255]));
            put([464, 262, 990, 88], label(title, 32));
            if let Cell::Ready { image: i, .. } = current {
                put([776, 360, 368, 208], image(&self.paths[*i]));
            }
            put(
                [464, if ready { 588 } else { 450 }, 992, 112],
                label(caption, 24),
            );
            let mut button = |rect: [i32; 4], text: &str, selected: bool| {
                let color = if selected {
                    [140, 223, 244, 255]
                } else {
                    [211, 226, 236, 255]
                };
                put(rect, solid(color));
                put([rect[0] + 32, rect[1] + 22, 340, 54], label(text, 30));
            };
            if !matches!(self.saving.as_deref(), Some(Save::Write(_))) {
                button(
                    CANCEL,
                    &format!("Esc   {cancel}"),
                    self.overwrite == Some(Overwrite::Cancel),
                );
            }
            if !self.loading()
                && self.error.is_none()
                && (ready || saving && matches!(current, Cell::Empty))
            {
                let accept = if !saving {
                    load
                } else if ready {
                    overwrite
                } else {
                    save
                };
                if self.overwrite == Some(Overwrite::Cancel) {
                    button(ACCEPT, accept, false);
                } else {
                    button(ACCEPT, &format!("Enter   {accept}"), true);
                }
            }
        } else {
            put([0, 0, 1920, 1080], image(&self.chrome[0]));
            put([194, 30, 1500, 52], label(heading, 34));
            let number = page.number(self.selected);
            put([194, 93, 125, 62], label(&format!("#{number:03}"), 30));
            put([332, 86, 1420, 88], label(caption, 25));
            for (i, cell) in page.cells.iter().enumerate() {
                let [x, y] = origin(i);
                match cell {
                    Cell::Ready { image: slot, .. } => {
                        put([x, y, 368, 208], image(&self.paths[*slot]))
                    }
                    Cell::Empty | Cell::Broken => {
                        let path = if matches!(cell, Cell::Empty) { 1 } else { 2 };
                        put([x - 2, y - 2, 372, 212], image(&self.chrome[path]));
                    }
                }
                if i == self.selected {
                    put([x - 2, y - 2, 372, 212], image(&self.chrome[3]));
                }
            }
            if page.pages() > 1 {
                for (rect, text) in [(PREV, "<"), (NEXT, ">")] {
                    put([rect[0] + 38, rect[1] + 16, 64, 64], label(text, 40));
                }
            }
            put(
                [878, 936, 220, 68],
                label(&format!("{} / {}", page.index + 1, page.pages()), 34),
            );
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
    fn release(&self, host: &mut dyn HostServices, paths: Vec<String>) -> Result<()> {
        let mut result = Ok(());
        for path in paths {
            result = result.and(
                host.release_image_resource(self.client, &path)
                    .map_err(Into::into),
            );
        }
        result
    }
    pub(super) fn close(mut self, host: &mut dyn HostServices) -> Result<()> {
        self.pending = None;
        self.read = None;
        if let Some(ticket) = self.ticket.take() {
            if matches!(
                host.original_save_restore_request_status(self.client, ticket)?,
                OriginalRestoreStatus::Preparing
            ) {
                host.cancel_original_save_restore_request(self.client, ticket)?;
            }
            host.release_original_save_restore_request(self.client, ticket)?;
        }
        let layers: Vec<_> = (0..self.layers)
            .map(|i| json!({"op":"remove","id":BASE+i}))
            .collect();
        let result = if layers.is_empty() {
            Ok(())
        } else {
            host.submit_engine(
                self.client,
                1,
                &serde_json::to_vec(&json!({"layers":layers}))?,
            )
            .map(|_| ())
            .map_err(anyhow::Error::from)
        };
        let mut paths = std::mem::take(&mut self.chrome);
        paths.append(&mut self.paths);
        result.and(self.release(host, paths))
    }
}
