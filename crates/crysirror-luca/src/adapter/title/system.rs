// SPDX-License-Identifier: MPL-2.0
//! Harmonia FHD MANUAL 02, 03 and 07. The system overlay borrows the live
//! MESSAGE. Only a successful departure discards the outstanding receipt.
use super::*;

// PARTS/system_icon has ten 264 px columns and two focus rows.
pub(super) const BUTTONS: &[Item] = &[
    Save, Load, Chapter, Options, Title, QuickSave, QuickLoad, Manual, Exit, Back,
];
const COLUMNS: [u32; 10] = [0, 1, 2, 3, 4, 6, 7, 8, 9, 5];
const SYSTEM_EFFECT: u32 = 26; // Story effects own 2..26.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::adapter) enum Destination {
    Title,
    Chapter(u32),
    Exit,
}

#[derive(Default)]
pub(super) struct Story {
    pending: Option<Pending>,
    pub(super) failure: Option<String>,
}

enum Pending {
    Worker(Task<Box<Machine>>),
    Clock(Box<Machine>, Box<dyn CivilTimeQuery>),
}

fn rect(index: usize, confirming: bool) -> [i32; 4] {
    if confirming {
        return [570 + index as i32 * 410, 565, 370, 84];
    }
    let i = index as i32;
    if i < 5 {
        [204 + 312 * i, 264, 264, 264]
    } else {
        [204 + 312 * (i - 5), 570, 264, 264]
    }
}

fn neighbor(index: usize, confirming: bool, dir: GridDirection) -> Result<usize> {
    let (count, columns) = if confirming {
        (2, 2)
    } else {
        (BUTTONS.len() as u32, 5)
    };
    Ok(grid_neighbor(index as i32, count, columns, dir)? as usize)
}

impl Menu {
    pub(in crate::adapter) fn system(
        machine: &Machine,
        pool: &TaskPool,
        manual: bool,
    ) -> Result<Self> {
        let mut menu = Self::prepare(machine, pool, Entry::Story)?;
        if manual {
            menu.page = Page::Manual;
        }
        Ok(menu)
    }

    pub(in crate::adapter) fn in_story(&self) -> bool {
        self.story.is_some()
    }

    pub(super) fn effect_channel(&self) -> u32 {
        if self.in_story() {
            SYSTEM_EFFECT
        } else {
            EFFECT
        }
    }

    pub(super) fn leaving(&self) -> bool {
        self.story.as_ref().is_some_and(|s| s.pending.is_some())
    }

    pub(super) fn confirm(&mut self, destination: Destination) {
        self.page = Page::Confirm(destination);
        self.index = 0; // Cancel is always the default.
    }

    // Build a separate scenario on the worker. A locked chapter or a changed
    // system file must leave the original line playable and its guard intact.
    fn leave(&mut self, machine: &Machine, target: Destination, pool: &TaskPool) -> Result<()> {
        let mut backing = machine.backing.clone();
        let game = machine.game.clone();
        let language = machine.language;
        let banks = machine.banks.clone();
        let system = machine
            .vm
            .system
            .clone()
            .context("missing LUCA system profile")?;
        let client = self.client;
        let story = self.story.as_mut().context("LUCA story menu missing")?;
        story.failure = None;
        story.pending = Some(Pending::Worker(pool.spawn(move |cancel| {
            let cx = DecodeContext::new(client).with_cancellation(cancel);
            let mut vm = Scenario::start(&game, &cx)?;
            vm.import_system(system)?;
            if let Destination::Chapter(n) = target {
                vm.select_chapter(n, &cx)?;
            }
            backing.flush(&mut vm, &cx)?;
            Ok(Box::new(Machine {
                preloads: Default::default(),
                vm,
                backing,
                game,
                language,
                banks,
            }))
        })?));
        Ok(())
    }

    pub(super) fn poll_leave(
        &mut self,
        host: &mut dyn HostServices,
        pool: &TaskPool,
        settings: &Settings,
    ) -> Result<Action> {
        let Page::Confirm(target) = self.page else {
            bail!("LUCA departure without confirmation")
        };
        let story = self.story.as_mut().context("LUCA story menu missing")?;
        let client = self.client;
        let step = (|| -> Result<Action> {
            let pending = story.pending.take().context("missing LUCA departure")?;
            story.pending = Some(match pending {
                Pending::Worker(mut job) => match job.poll_owner()? {
                    None => Pending::Worker(job),
                    Some(machine) if machine.backing.needs_time() => {
                        let query = host.begin_civil_time(client)?;
                        ensure!(query.client() == client, "foreign LUCA departure clock");
                        Pending::Clock(machine, query)
                    }
                    Some(machine) => return Ok(Action::Leave(target, machine)),
                },
                Pending::Clock(mut machine, mut query) => match query.poll()? {
                    CivilTimeState::Pending => Pending::Clock(machine, query),
                    CivilTimeState::Failed(reason) => bail!("LUCA system save clock: {reason}"),
                    CivilTimeState::Ready(time) => Pending::Worker(pool.spawn(move |cancel| {
                        let cx = DecodeContext::new(client).with_cancellation(cancel);
                        machine.backing.create(&machine.vm, &cx, time)?;
                        Ok(machine)
                    })?),
                },
            });
            Ok(Action::Wait)
        })();
        match step {
            Ok(action) => Ok(action),
            Err(err) => {
                story.failure = Some(format!("{err:#}"));
                self.index = 0;
                self.draw(host, settings)?;
                Ok(Action::Wait)
            }
        }
    }

    pub(super) fn story_input(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        pool: &TaskPool,
        settings: &Settings,
        machine: &Machine,
        moved: bool,
    ) -> Result<Action> {
        let key = input.buttons_pressed;
        let point = [input.pointer_x, input.pointer_y];
        let click = key & buttons::MOUSE_LEFT != 0;
        let cancel = key & (BACK | buttons::KEY_W) != 0;
        let confirming = matches!(self.page, Page::Confirm(_));
        let count = if confirming { 2 } else { BUTTONS.len() };
        let hit = (0..count).find(|&i| inside(point, rect(i, confirming)));
        let before = (self.page, self.index);
        let dir = if key & buttons::LEFT != 0 {
            Some(GridDirection::Left)
        } else if key & buttons::RIGHT != 0 {
            Some(GridDirection::Right)
        } else {
            direction(key)
        };
        if let Some(dir) = dir {
            self.index = neighbor(self.index, confirming, dir)?;
        } else if (click || moved && key == 0)
            && let Some(i) = hit
        {
            self.index = i;
        }
        let activate = key & CONFIRM != 0 || click && hit.is_some();
        if let Page::Confirm(target) = self.page {
            if cancel || activate && self.index == 0 {
                self.story
                    .as_mut()
                    .context("LUCA story menu missing")?
                    .failure = None;
                match target {
                    Destination::Title => self.select(Page::Main, Title),
                    Destination::Exit => self.select(Page::Main, Exit),
                    Destination::Chapter(n) => {
                        self.page = Page::Chapter;
                        self.index = n as usize - 1;
                    }
                }
            } else if activate {
                self.leave(machine, target, pool)?;
            }
        } else if cancel {
            return Ok(Action::Resume);
        } else if activate || key & buttons::KEY_H != 0 {
            let item = if key & buttons::KEY_H != 0 {
                Manual
            } else {
                BUTTONS[self.index]
            };
            match item {
                Save => return Ok(Action::Slots(slots::Mode::Save)),
                Load => return Ok(Action::Slots(slots::Mode::Load)),
                QuickSave => return Ok(Action::Slots(slots::Mode::QuickSave)),
                QuickLoad => return Ok(Action::Slots(slots::Mode::QuickLoad)),
                Chapter => self.select(Page::Chapter, Chapter),
                Options => self.select(Page::Options, Options),
                Title => self.confirm(Destination::Title),
                Exit => self.confirm(Destination::Exit),
                Manual => {
                    self.manual.request(1, pool, machine)?;
                    self.select(Page::Manual, Manual);
                    return Ok(Action::Wait);
                }
                Back => return Ok(Action::Resume),
                _ => bail!("invalid LUCA system menu button"),
            }
        }
        if before != (self.page, self.index) || self.leaving() {
            self.draw(host, settings)?;
        }
        Ok(Action::Wait)
    }

    pub(super) fn draw_story(&self, layers: &mut Vec<Value>, settings: &Settings) {
        let solid = |color: [u8; 4]| json!({"kind":"solid","color":color});
        let white = [245, 252, 255, 255];
        put(layers, [0, 0, 1920, 1080], solid([5, 14, 28, 168]));
        let labels = match settings.config.language {
            Language::English => [
                "Save",
                "Load",
                "Chapter",
                "Options",
                "Title",
                "Quick Save",
                "Quick Load",
                "Manual",
                "Exit",
                "Resume",
            ],
            Language::Japanese => [
                "セーブ",
                "ロード",
                "チャプター",
                "環境設定",
                "タイトルへ",
                "クイックセーブ",
                "クイックロード",
                "説明書",
                "終了",
                "戻る",
            ],
            Language::SimplifiedChinese => [
                "存档",
                "读档",
                "章节回顾",
                "环境设置",
                "返回标题",
                "快速存档",
                "快速读档",
                "帮助",
                "退出游戏",
                "继续游戏",
            ],
        };
        if let Page::Confirm(target) = self.page {
            let [warning, cancel, failed, saving] = match settings.config.language {
                Language::English => [
                    "Unsaved story progress will be lost.",
                    "Cancel",
                    "Could not leave this scene. Your game is still open.",
                    "Saving progress…",
                ],
                Language::Japanese => [
                    "セーブしていない進行状況は失われます。",
                    "キャンセル",
                    "移動できません。現在のシーンに戻れます。",
                    "保存中…",
                ],
                Language::SimplifiedChinese => [
                    "未保存的剧情进度将丢失。",
                    "取消",
                    "操作失败，当前剧情已保留。",
                    "正在保存进度…",
                ],
            };
            let prompt = if self.leaving() {
                saving
            } else if self.story.as_ref().is_some_and(|s| s.failure.is_some()) {
                failed
            } else {
                warning
            };
            put(layers, [390, 360, 1140, 365], solid([10, 35, 60, 246]));
            put(
                layers,
                [472, 435, 1000, 62],
                text(&settings.config.font, prompt, 35, white),
            );
            let accept = match target {
                Destination::Title => labels[4].to_owned(),
                Destination::Chapter(n) => format!("{}  {:02}", labels[2], n - 1),
                Destination::Exit => labels[8].to_owned(),
            };
            for (i, label) in [cancel, accept.as_str()].into_iter().enumerate() {
                let [x, y, w, h] = rect(i, true);
                put(
                    layers,
                    [x, y, w, h],
                    solid(if i == self.index {
                        [25, 125, 166, 255]
                    } else {
                        [24, 61, 91, 245]
                    }),
                );
                put(
                    layers,
                    [x + 32, y + 20, w - 48, h - 24],
                    text(&settings.config.font, label, 32, white),
                );
            }
        } else {
            for (i, &col) in COLUMNS.iter().enumerate() {
                let y = if self.index == i { 0.5 } else { 0.0 };
                put(layers, rect(i, false), image(&self.paths[0]));
                layers.last_mut().unwrap()["layer"]["uv"] =
                    json!([col as f32 / 10., y, (col + 1) as f32 / 10., y + 0.5]);
            }
            // Keep the selection and close hint clear of a long caption.
            // The underlying MESSAGE may cover the entire screen.
            let (heading, close) = match settings.config.language {
                Language::English => ("System Menu", "Esc   Close"),
                Language::Japanese => ("システムメニュー", "Esc   閉じる"),
                Language::SimplifiedChinese => ("系统菜单", "Esc   关闭"),
            };
            put(layers, [0, 0, 1920, 100], solid([10, 31, 55, 248]));
            put(layers, [64, 28, 6, 44], solid([92, 227, 255, 255]));
            put(
                layers,
                [98, 25, 1320, 64],
                text(
                    &settings.config.font,
                    &format!("{heading}    /    {}", labels[self.index]),
                    36,
                    white,
                ),
            );
            put(
                layers,
                [1668, 30, 230, 56],
                text(&settings.config.font, close, 30, [164, 224, 248, 255]),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_covers_each_system_icon_once() -> Result<()> {
        use GridDirection::*;
        for (i, below) in [5, 6, 7, 8, 9].into_iter().enumerate() {
            assert_eq!(neighbor(i, false, Down)?, below);
            assert_eq!(neighbor(below, false, Up)?, i);
        }
        for count in [2, BUTTONS.len()] {
            for i in 0..count {
                let confirming = count == 2;
                let next = neighbor(i, confirming, Right)?;
                assert_eq!(neighbor(next, confirming, Left)?, i);
                let [x, y, w, h] = rect(i, confirming);
                assert!(x >= 0 && y >= 0 && x + w <= 1920 && y + h <= 1080);
                for j in 0..count {
                    assert_eq!(inside([x + w / 2, y + h / 2], rect(j, confirming)), i == j);
                }
            }
        }
        assert_eq!(BUTTONS.len(), COLUMNS.len());
        let mut columns = COLUMNS;
        columns.sort();
        assert_eq!(columns, std::array::from_fn(|i| i as u32));
        Ok(())
    }
}
