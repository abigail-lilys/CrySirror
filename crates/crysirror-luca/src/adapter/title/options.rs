// SPDX-License-Identifier: MPL-2.0
//! Harmonia MANUAL 11–12. Changes apply to the running session.
use super::*;

const VOICE: usize = 2 + Group::ALL.len();
const SKIP: usize = VOICE + 1;
const TEXT_BUTTON: [i32; 4] = [732, 102, 246, 66];
const VOICE_BUTTON: [i32; 4] = [1000, 102, 492, 66];
const BAR: i32 = 920;
const WIDTH: i32 = 416;
const RESET: [i32; 4] = [428, 924, 452, 64];
const CHOICES: [[i32; 4]; 2] = [[570, 565, 370, 84], [980, 565, 370, 84]];

fn row(i: usize, back_row: usize, voices: bool) -> [i32; 4] {
    if i == back_row {
        [1112, 924, 380, 64]
    } else if voices {
        [428, 235 + 118 * i as i32, 1064, 68]
    } else {
        [428, 196 + 81 * i as i32, 1064, 68]
    }
}

fn slider(settings: &Settings, i: usize) -> (u8, u8) {
    match i {
        0 => (settings.config.auto_timing.base, 12),
        1 => (settings.config.auto_timing.per_unit, 15),
        VOICE => (u8::from(settings.keep_voice), 1),
        SKIP => (u8::from(settings.skip_read_only), 1),
        _ => (settings.levels[i - 2], settings::STEPS),
    }
}

fn text_slider(settings: &Settings, i: usize) -> (u8, u8) {
    match i {
        0 => (
            settings.style(),
            settings
                .fonts
                .as_ref()
                .map_or(0, |f| f.styles().len() as u8 - 1),
        ),
        1 => (16 - ((settings.text.window_alpha + 8) / 16) as u8, 16),
        2 => (u8::from(settings.text.mark_read), 1),
        3 => (settings.text.color, 19),
        _ => (17 - settings.text.speed, 17),
    }
}

impl Menu {
    pub(super) fn font_failure(
        &mut self,
        host: &mut dyn HostServices,
        settings: &mut Settings,
        window: &Window,
        error: anyhow::Error,
    ) -> Result<()> {
        settings.set_style(window.faces.as_ref().context("missing active font")?.style);
        self.page = Page::Options;
        self.index = 0;
        self.settings_error = Some(format!("{error:#}"));
        self.draw(host, settings)
    }

    pub(super) fn save_options(
        &mut self,
        host: &mut dyn HostServices,
        settings: &Settings,
        pool: &TaskPool,
    ) -> Result<()> {
        match settings.save(host, self.client, pool) {
            Ok(task) => self.saving = task,
            Err(err) => {
                self.settings_error = Some(format!("{err:#}"));
                self.draw(host, settings)?;
            }
        }
        Ok(())
    }

    fn preview(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let mut sample = self.index;
        if sample == speakers::GROUPS.len() - 1 {
            sample += usize::from(self.alternate_sample);
            self.alternate_sample = !self.alternate_sample;
        }
        let clip = self
            .speakers
            .as_ref()
            .and_then(|s| s.samples.get(sample))
            .context("missing LUCA voice preview")?
            .clone();
        self.audio.begin(
            host,
            AudioRequest::Play {
                channel: SAMPLE,
                source: clip.source,
                intro: None,
                parameters: AudioParameters {
                    bus: PcmBus::Voice,
                    decode_gain: clip.gain,
                    mix_group: Some(speakers::GROUPS[self.index].into()),
                    ..Default::default()
                },
            },
        )?;
        Ok(())
    }

    pub(super) fn option_step(
        &mut self,
        host: &mut dyn HostServices,
        settings: &mut Settings,
        input: InputFrame,
        moved: bool,
    ) -> Result<Action> {
        let voices = self.page == Page::Speakers;
        let typography = self.page == Page::Text;
        let back_row = if typography {
            5
        } else if voices {
            speakers::GROUPS.len()
        } else {
            SKIP + 1
        };
        let key = input.buttons_pressed;
        let point = [input.pointer_x, input.pointer_y];
        let click = key & buttons::MOUSE_LEFT != 0;
        let back = key & BACK != 0;
        let select = key & CONFIRM != 0;
        let horizontal = key & (buttons::LEFT | buttons::RIGHT) != 0;
        let reset = key & buttons::KEY_W != 0;
        if let Some(mut yes) = self.reset {
            let hit = CHOICES.iter().position(|&rect| inside(point, rect));
            if horizontal {
                yes = !yes;
            }
            if (click || moved && key == 0)
                && let Some(i) = hit
            {
                yes = i == 1;
            }
            if back || reset || select || click && hit.is_some() {
                if yes && !back && !reset {
                    if typography {
                        if settings.fonts.is_some() {
                            settings.set_style(0);
                        }
                        settings.text = TextOptions::default();
                    } else {
                        for group in Group::ALL {
                            settings.set_level(
                                host,
                                self.client,
                                group,
                                settings::DEFAULT_LEVELS[group as usize],
                            )?;
                        }
                        for i in 0..speakers::GROUPS.len() {
                            settings.set_speaker(host, self.client, i, settings::STEPS)?;
                        }
                        settings.keep_voice = false;
                        settings.skip_read_only = true;
                        settings.config.auto_timing = AutoTiming::default();
                    }
                    self.cue(host, Cue::Toggle)?;
                } else {
                    self.cue(host, Cue::Cancel)?;
                }
                self.reset = None;
            } else if self.reset != Some(yes) {
                self.reset = Some(yes);
                self.cue(host, Cue::Cursor)?;
            } else {
                return Ok(Action::Wait);
            }
        } else {
            let hit = (0..=back_row).find(|&i| inside(point, row(i, back_row, voices)));
            if back
                || select && self.index == back_row
                || click && hit == Some(back_row)
                || voices && key & buttons::KEY_V != 0
                || typography && key & buttons::KEY_T != 0
            {
                if typography {
                    self.page = Page::Options;
                    self.index = 0;
                } else if voices {
                    self.audio.stop(host, SAMPLE, 0.)?;
                    self.page = Page::Options;
                    self.index = 2 + Group::Dialogue as usize;
                } else {
                    self.select(Page::Main, Options);
                }
            } else if self.page == Page::Options
                && (key & buttons::KEY_T != 0 || click && inside(point, TEXT_BUTTON))
            {
                self.page = Page::Text;
                self.index = usize::from(settings.fonts.is_none());
            } else if self.page == Page::Options
                && self.speakers.is_some()
                && (key & buttons::KEY_V != 0 || click && inside(point, VOICE_BUTTON))
            {
                self.page = Page::Speakers;
                self.index = 0;
            } else if reset || click && inside(point, RESET) {
                self.reset = Some(false);
                self.cue(host, Cue::Enter)?;
            } else if let Some(dir) = direction(key) {
                self.index =
                    grid_neighbor(self.index as i32, (back_row + 1) as u32, 1, dir)? as usize;
            } else {
                let previous = self.index;
                if (click || moved && key == 0)
                    && let Some(i) = hit
                {
                    self.index = i;
                }
                if voices
                    && self.index < back_row
                    && (select || click && hit.is_some() && point[0] < BAR - 12)
                {
                    self.preview(host)?;
                } else if self.index < back_row && (horizontal || select || click && hit.is_some())
                {
                    let (old, max) = if typography {
                        text_slider(settings, self.index)
                    } else if voices {
                        (settings.speakers[self.index], settings::STEPS)
                    } else {
                        slider(settings, self.index)
                    };
                    let value = if typography && self.index == 0 && (select || click) {
                        (old + 1) % (max + 1)
                    } else if self.index >= VOICE || typography && self.index == 2 {
                        if horizontal {
                            u8::from(key & buttons::RIGHT != 0)
                        } else {
                            1 - old
                        }
                    } else if click && (BAR - 12..=BAR + WIDTH + 12).contains(&point[0]) {
                        (((point[0] - BAR).clamp(0, WIDTH) * i32::from(max) + WIDTH / 2) / WIDTH)
                            as u8
                    } else if key & buttons::LEFT != 0 || click && point[0] < BAR {
                        old.saturating_sub(1)
                    } else {
                        (old + 1).min(max)
                    };
                    match self.index {
                        0 if typography && settings.fonts.is_none() => return Ok(Action::Wait),
                        0 if typography => settings.set_style(value),
                        1 if typography => settings.text.window_alpha = 16 * u16::from(16 - value),
                        2 if typography => settings.text.mark_read = value != 0,
                        3 if typography => settings.text.color = value,
                        4 if typography => settings.text.speed = 17 - value,
                        i if voices => settings.set_speaker(host, self.client, i, value)?,
                        0 => settings.config.auto_timing.base = value,
                        1 => settings.config.auto_timing.per_unit = value,
                        VOICE => settings.keep_voice = value != 0,
                        SKIP => settings.skip_read_only = value != 0,
                        i => settings.set_level(host, self.client, Group::ALL[i - 2], value)?,
                    }
                    self.cue(host, Cue::Toggle)?;
                } else if self.index == previous {
                    return Ok(Action::Wait);
                }
            }
        }
        self.draw(host, settings)?;
        Ok(Action::Wait)
    }

    fn draw_text_preview(&self, layers: &mut Vec<Value>, settings: &Settings) {
        let labels = match settings.config.language {
            Language::English => ["New dialogue", "Previously read dialogue"],
            Language::Japanese => ["未読のメッセージ", "既読のメッセージ"],
            Language::SimplifiedChinese => ["未读文本", "已读文本"],
        };
        let preview = self.font_preview.as_ref();
        if preview.is_some_and(|faces| faces.style != settings.style()) {
            // A previous selection can now be released without a layer
            // referencing its alias while the new strikes are prepared.
            return;
        }
        let rect = [428, 600, 1064, 246];
        put(
            layers,
            rect,
            json!({"kind":"solid","color":[68,130,152,255]}),
        );
        put(
            layers,
            rect,
            json!({"kind":"solid","color":[10,16,28,settings.text.window_alpha.min(255)]}),
        );
        for (i, label) in labels.into_iter().enumerate() {
            let (alias, size) = preview.map_or((settings.config.font.as_str(), 40), |faces| {
                faces.select(false)
            });
            put(
                layers,
                [480, 620 + 100 * i as i32, 950, 80],
                text(alias, label, size, settings.text.ink(i == 1)),
            );
        }
    }

    pub(super) fn draw_options(&self, layers: &mut Vec<Value>, settings: &Settings) {
        let (heading, labels, [stop, keep, all, read, reset, back, prompt, cancel, accept]) =
            match settings.config.language {
                Language::English => (
                    "Options",
                    [
                        "Auto delay",
                        "Delay per unit",
                        "Master volume",
                        "Music",
                        "Sound effects",
                        "Voice",
                        "System sounds",
                        "Voice on advance",
                        "Fast-forward",
                    ],
                    [
                        "Stop",
                        "Continue",
                        "All text",
                        "Read text only",
                        "W    Reset defaults",
                        "Esc    Back",
                        "Restore the default settings?",
                        "Cancel",
                        "Reset",
                    ],
                ),
                Language::Japanese => (
                    "環境設定",
                    [
                        "オート固定待ち時間",
                        "文字ごとの待ち時間",
                        "マスター音量",
                        "ＢＧＭ",
                        "効果音",
                        "ボイス",
                        "システム音",
                        "ページ送り時のボイス",
                        "スキップ対象",
                    ],
                    [
                        "停止",
                        "継続",
                        "すべて",
                        "既読のみ",
                        "W    初期設定に戻す",
                        "Esc    戻る",
                        "設定を初期値に戻しますか？",
                        "キャンセル",
                        "初期化",
                    ],
                ),
                Language::SimplifiedChinese => (
                    "环境设置",
                    [
                        "自动阅读基础等待",
                        "每字等待",
                        "总音量",
                        "背景音乐",
                        "音效",
                        "角色语音",
                        "系统提示音",
                        "翻页时的语音",
                        "快进范围",
                    ],
                    [
                        "停止",
                        "继续播放",
                        "全部文本",
                        "仅已读文本",
                        "W    恢复默认设置",
                        "Esc    返回",
                        "确认恢复默认设置？",
                        "取消",
                        "恢复默认",
                    ],
                ),
            };
        let solid = |c: [u8; 4]| json!({"kind":"solid","color":c});
        let ink = |s: &str, size| text(&settings.config.font, s, size, [239, 249, 255, 255]);
        let panel = |selected| {
            solid(if selected {
                [25, 112, 152, 255]
            } else {
                [24, 61, 91, 255]
            })
        };
        let accent = solid([108, 231, 246, 255]);
        put(layers, [0, 0, 1920, 1080], solid([6, 17, 37, 172]));
        put(layers, [370, 76, 1180, 930], solid([12, 37, 64, 249]));
        put(layers, [430, 116, 8, 44], accent.clone());
        let (speaker_title, shortcut, hint) = match settings.config.language {
            Language::English => (
                "Voice levels",
                "V    Voice levels",
                "Space or click a name to play a sample",
            ),
            Language::Japanese => (
                "キャラクター別音量",
                "V    キャラクター別音量",
                "スペースキーまたは名前をクリックして試聴",
            ),
            Language::SimplifiedChinese => (
                "角色语音音量",
                "V    角色语音音量",
                "按空格键或点击角色名试听",
            ),
        };
        let voices = self
            .speakers
            .as_ref()
            .filter(|_| self.page == Page::Speakers);
        let typography = self.page == Page::Text;
        let [mark, palette, off, on, speed, instant] = match settings.config.language {
            Language::English => [
                "Mark read text",
                "Read text color",
                "Off",
                "On",
                "Text speed",
                "Instant",
            ],
            Language::Japanese => [
                "既読文字の色分け",
                "既読文字色",
                "しない",
                "する",
                "文字速度",
                "一括",
            ],
            Language::SimplifiedChinese => [
                "已读内容颜色标记",
                "已读颜色",
                "关闭",
                "开启",
                "文字速度",
                "瞬间",
            ],
        };
        let (text_title, text_button, style, alpha, custom) = match settings.config.language {
            Language::English => (
                "Text",
                "T    Text",
                "Font",
                "Window transparency",
                "Project font",
            ),
            Language::Japanese => (
                "テキスト設定",
                "T    文字",
                "フォント",
                "ウィンドウ透明度",
                "指定フォント",
            ),
            Language::SimplifiedChinese => {
                ("文字设置", "T    文字", "字体", "窗口透明度", "项目字体")
            }
        };
        let back_row = if typography {
            5
        } else if voices.is_some() {
            speakers::GROUPS.len()
        } else {
            labels.len()
        };
        put(
            layers,
            [462, 108, 970, 70],
            ink(
                if typography {
                    text_title
                } else if voices.is_some() {
                    speaker_title
                } else {
                    heading
                },
                44,
            ),
        );
        if voices.is_some() {
            put(layers, [455, 814, 1000, 62], ink(hint, 30));
        }
        for i in 0..back_row {
            let rect @ [x, y, _, _] = row(i, back_row, voices.is_some());
            let (label, (v, max)) = if typography {
                (
                    [style, alpha, mark, palette, speed][i],
                    text_slider(settings, i),
                )
            } else if let Some(profile) = voices {
                (
                    profile.labels[i].as_str(),
                    (settings.speakers[i], settings::STEPS),
                )
            } else {
                (labels[i], slider(settings, i))
            };
            put(layers, rect, panel(self.index == i));
            put(layers, [x + 28, y + 14, 446, 50], ink(label, 31));
            if typography && i == 0 {
                let name = settings
                    .fonts
                    .as_ref()
                    .map_or(custom, |f| f.styles()[v as usize]);
                put(layers, [BAR, y + 14, 494, 50], ink(name, 31));
                continue;
            }
            if typography && i == 3 {
                for (index, [r, g, b]) in settings::READ_PALETTE.into_iter().enumerate() {
                    let x = BAR + index as i32 * WIDTH / 19;
                    if index == usize::from(v) {
                        put(layers, [x - 11, y + 9, 22, 50], solid([255; 4]));
                    }
                    put(layers, [x - 8, y + 14, 16, 40], solid([r, g, b, 255]));
                }
                put(
                    layers,
                    [1370, y + 16, 122, 46],
                    ink(&format!("{}/20", v + 1), 28),
                );
                continue;
            }
            if i >= VOICE || typography && i == 2 {
                let [off, on] = if typography {
                    [off, on]
                } else if i == VOICE {
                    [stop, keep]
                } else {
                    [all, read]
                };
                put(
                    layers,
                    [BAR, y + 14, 494, 50],
                    ink(if v == 0 { off } else { on }, 30),
                );
                continue;
            }
            let progress = WIDTH * i32::from(v) / i32::from(max);
            put(layers, [BAR, y + 30, WIDTH, 8], solid([8, 35, 60, 255]));
            if progress > 0 {
                put(layers, [BAR, y + 30, progress, 8], accent.clone());
            }
            put(
                layers,
                [BAR + progress - 5, y + 19, 10, 30],
                solid([236, 250, 255, 255]),
            );
            let value = if typography && i == 4 && v == max {
                instant.to_owned()
            } else if typography && i == 4 || !typography && voices.is_none() && i < 2 {
                format!("{v} / {max}")
            } else {
                format!("{}%", (u16::from(v) * 100 + 8) / 16)
            };
            put(layers, [1370, y + 16, 122, 46], ink(&value, 28));
        }
        if typography {
            self.draw_text_preview(layers, settings);
        }
        let mut button = |rect: [i32; 4], caption: &str, selected: bool| {
            put(layers, rect, panel(selected));
            put(
                layers,
                [rect[0] + 30, rect[1] + 17, rect[2] - 48, 52],
                ink(caption, 30),
            );
        };
        button(RESET, reset, false);
        button(
            row(back_row, back_row, voices.is_some()),
            back,
            self.index == back_row,
        );
        if self.page == Page::Options {
            button(TEXT_BUTTON, text_button, false);
        }
        if self.page == Page::Options && self.speakers.is_some() {
            button(VOICE_BUTTON, shortcut, false);
        }
        if let Some(yes) = self.reset {
            put(layers, [0, 0, 1920, 1080], solid([5, 14, 28, 174]));
            put(layers, [390, 360, 1140, 365], solid([10, 35, 60, 255]));
            put(layers, [472, 435, 1000, 62], ink(prompt, 35));
            for (i, caption) in [cancel, accept].into_iter().enumerate() {
                let rect = CHOICES[i];
                put(layers, rect, panel(i == usize::from(yes)));
                put(
                    layers,
                    [rect[0] + 32, rect[1] + 20, 322, 60],
                    ink(caption, 32),
                );
            }
        }
    }
}
