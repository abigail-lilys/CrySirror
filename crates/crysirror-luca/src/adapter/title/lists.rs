// SPDX-License-Identifier: MPL-2.0
//! Player controls over the native system flags and unlocks.
//! Never mark a track/chapter complete merely by opening its selector.
use super::*;

pub(super) struct Entries {
    chapters: [bool; 9],
    music: Vec<Option<String>>,
}
impl Entries {
    pub(super) fn new(machine: &Machine) -> Result<Self> {
        let system = machine
            .vm
            .system
            .as_ref()
            .context("missing LUCA title profile")?;
        let mut chapters = [false; 9];
        for (i, done) in chapters.iter_mut().enumerate() {
            *done = system.variable(12003 + i as u16)?;
        }
        let mut music = Vec::with_capacity(24);
        for id in 100001..=100024 {
            music.push(if system.music_unlocked(id)? {
                let entry = machine
                    .banks
                    .music
                    .entries()
                    .iter()
                    .find(|e| e.id == id)
                    .context("missing unlocked LUCA track")?;
                Some(entry.path.clone())
            } else {
                None
            });
        }
        Ok(Self { chapters, music })
    }
}

impl Menu {
    fn count(&self) -> usize {
        match self.page {
            Page::Chapter => 9,
            Page::Music => 24,
            _ => unreachable!(),
        }
    }
    fn rect(&self, i: usize) -> [i32; 4] {
        if i == self.count() {
            return [780, 886, 360, 72];
        }
        match self.page {
            Page::Chapter => [
                426 + 366 * (i % 3) as i32,
                316 + 150 * (i / 3) as i32,
                334,
                106,
            ],
            Page::Music => [
                426 + 366 * (i % 3) as i32,
                222 + 78 * (i / 3) as i32,
                334,
                66,
            ],
            _ => unreachable!(),
        }
    }
    fn play(&mut self, id: u32, pool: &TaskPool, machine: &Machine) -> Result<()> {
        let client = self.client;
        let banks = machine.banks.clone();
        self.song = Some(pool.spawn(move |cancel| {
            music(
                id,
                &banks,
                &DecodeContext::new(client).with_cancellation(cancel),
            )
        })?);
        self.track = id;
        Ok(())
    }
    pub(super) fn list_step(
        &mut self,
        host: &mut dyn HostServices,
        settings: &mut Settings,
        pool: &TaskPool,
        machine: &Machine,
        input: InputFrame,
        moved: bool,
    ) -> Result<Action> {
        let key = input.buttons_pressed;
        let point = [input.pointer_x, input.pointer_y];
        let click = key & buttons::MOUSE_LEFT != 0;
        let old = self.index;
        let count = self.count();
        let hit = (0..=count).find(|&i| inside(point, self.rect(i)));
        let back = key & BACK != 0
            || (key & CONFIRM != 0 && self.index == count)
            || click && hit == Some(count);
        if back {
            match self.page {
                Page::Chapter => self.select(Page::Main, Chapter),
                Page::Music => {
                    if self.track != theme(self.clear) {
                        self.play(theme(self.clear), pool, machine)?;
                    }
                    self.select(Page::Extras, Music)
                }
                _ => unreachable!(),
            }
            self.draw(host, settings)?;
            return Ok(Action::Wait);
        }
        let horizontal = key & (buttons::LEFT | buttons::RIGHT) != 0;
        if let Some(dir) = direction(key) {
            self.index = grid_neighbor(self.index as i32, (count + 1) as u32, 3, dir)? as usize;
        } else if horizontal {
            let dir = if key & buttons::LEFT != 0 {
                GridDirection::Left
            } else {
                GridDirection::Right
            };
            self.index = grid_neighbor(self.index as i32, (count + 1) as u32, 3, dir)? as usize;
        } else if (click || moved && key == 0)
            && let Some(i) = hit
        {
            self.index = i;
        }
        let activate = key & CONFIRM != 0 || click && hit.is_some();
        let mut changed = false;
        if self.index < count {
            match self.page {
                Page::Chapter if activate && self.entries.chapters[self.index] => {
                    return Ok(Action::Start(self.index as u32 + 1));
                }
                Page::Music if activate && self.entries.music[self.index].is_some() => {
                    self.play(100001 + self.index as u32, pool, machine)?;
                    changed = true;
                }
                Page::Chapter | Page::Music if activate => self.cue(host, Cue::Invalid)?,
                _ => {}
            }
        }
        if old != self.index || changed {
            self.draw(host, settings)?;
        }
        Ok(Action::Wait)
    }
    pub(super) fn draw_list(&self, layers: &mut Vec<Value>, settings: &Settings) {
        let solid = |color: [u8; 4]| json!({"kind":"solid","color":color});
        let white = [245, 252, 255, 255];
        let labels = match settings.config.language {
            Language::Japanese => ["チャプター", "音楽", "戻る"],
            Language::English => ["Chapter", "Music", "Back"],
            Language::SimplifiedChinese => ["章节回顾", "音乐鉴赏", "返回"],
        };
        let heading = if self.page == Page::Chapter {
            labels[0]
        } else {
            labels[1]
        };
        put(layers, [0, 0, 1920, 1080], solid([9, 24, 51, 175]));
        put(layers, [370, 76, 1180, 930], solid([12, 37, 64, 234]));
        put(
            layers,
            [438, 115, 1024, 76],
            text(&settings.config.font, heading, 46, white),
        );
        let count = self.count();
        for i in 0..=count {
            let (label, enabled) = if i == count {
                (labels[2].to_owned(), true)
            } else {
                match self.page {
                    Page::Chapter => (format!("{}  {i:02}", labels[0]), self.entries.chapters[i]),
                    Page::Music => match &self.entries.music[i] {
                        Some(name) => (
                            format!(
                                "{}  {name}",
                                if self.track == 100001 + i as u32 {
                                    ">"
                                } else {
                                    " "
                                }
                            ),
                            true,
                        ),
                        None => ("-----".into(), false),
                    },
                    _ => unreachable!(),
                }
            };
            let [x, y, w, h] = self.rect(i);
            let bg = if self.index == i {
                [27, 116, 155, 255]
            } else {
                [24, 61, 91, 245]
            };
            put(layers, [x, y, w, h], solid(bg));
            put(
                layers,
                [x + 28, y + (h - 42) / 2, w - 48, 48],
                text(
                    &settings.config.font,
                    &label,
                    32,
                    if enabled { white } else { [138, 165, 184, 255] },
                ),
            );
        }
    }
}
