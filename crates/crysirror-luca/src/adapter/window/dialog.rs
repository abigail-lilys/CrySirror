// SPDX-License-Identifier: MPL-2.0
//! Win64 DIALOG and SELECT. 0x189B8B maps script type 2 to native type 9.
//! 0x1B1AA0 binds two buttons for type 0 and one for type 9.
use super::*;

const FIRST: u32 = PANEL + 7;
const WIDTH: i32 = 240;
const TOP: i32 = 634;
const HEIGHT: i32 = 74;

pub(in crate::adapter) struct Dialog {
    event: Event,
    destination: u16,
    prompt: Option<String>,
    labels: Vec<String>,
    selected: usize,
    disabled: Vec<usize>,
    original: Vec<usize>,
    timeout: Option<(u64, usize)>,
    history: Option<(u16, usize)>,
}

impl Dialog {
    pub(in crate::adapter) fn open(
        host: &mut dyn HostServices,
        vm: &Scenario,
        config: &Config,
        event: Event,
    ) -> Result<Self> {
        ensure!(vm.owns(&event), "stale LUCA dialog");
        let Operation::Native { opcode, operands } = &event.operation else {
            bail!("expected LUCA dialog")
        };
        let mut data = operands.as_slice();
        let destination = crate::script::word(&mut data)?;
        ensure!(
            destination < 32768 && destination / 2000 != 12,
            "invalid LUCA dialog destination"
        );
        let mut history = None;
        let mut disabled = vec![];
        let mut original = vec![];
        let mut timeout = None;
        let (prompt, labels) = match *opcode {
            crate::profile::LB_ACCESSORY => {
                let mut labels = vec![];
                while !data.is_empty() {
                    let pair = [
                        crate::script::string(&mut data)?,
                        crate::script::string(&mut data)?,
                    ];
                    let label = &pair[usize::from(config.language == Language::English)];
                    if label.is_empty() {
                        disabled.push(labels.len());
                        labels.push("—".into());
                    } else {
                        labels.push(label.clone());
                    }
                }
                ensure!(
                    (3..=4).contains(&labels.len()) && disabled.len() < labels.len(),
                    "no selectable accessory"
                );
                (None, labels)
            }
            0x28 => {
                ensure!(destination > 0, "missing LUCA SELECT destination");
                let mut rows = choices(data, config.language, vm.lb_en(), |s| {
                    vm.choice_condition(s)
                })?;
                history = rows.history;
                disabled = rows.disabled;
                original = rows.original;
                // 0x5164A0 appends an invisible answer after the last
                // source row and arms a 180-frame countdown.
                timeout = rows
                    .timed
                    .take()
                    .map(|answer| (host.now_ms().saturating_add(3000), answer));
                (None, rows.labels)
            }
            0x7e => {
                let mode = crate::script::word(&mut data)?;
                let prompt = crate::script::string(&mut data)?;
                ensure!(
                    data.is_empty() && !prompt.is_empty(),
                    "invalid LUCA dialog prompt"
                );
                let labels: &'static [&'static str] = match (mode, config.language) {
                    (0, Language::English) => &["Yes", "No"],
                    (0, Language::Japanese) => &["はい", "いいえ"],
                    (0, Language::SimplifiedChinese) => &["是", "否"],
                    (2, Language::English) => &["OK"],
                    (2, Language::Japanese) => &["決定"],
                    (2, Language::SimplifiedChinese) => &["确定"],
                    _ => bail!("unsupported LUCA dialog mode {mode}"),
                };
                (Some(prompt), labels.iter().map(|s| s.to_string()).collect())
            }
            _ => bail!("invalid LUCA dialog opcode"),
        };
        if original.is_empty() {
            original.extend(0..labels.len());
        }
        let dialog = Self {
            event,
            destination,
            prompt,
            selected: history
                .and_then(|(base, _)| vm.lb_choices.get(&base)?.last().copied())
                .and_then(|index| original.iter().position(|&v| v == index))
                .filter(|i| !disabled.contains(i))
                .unwrap_or_else(|| {
                    (0..labels.len())
                        .find(|i| !disabled.contains(i))
                        .unwrap_or(0)
                }),
            disabled,
            original,
            timeout,
            history,
            labels,
        };
        dialog.draw(host, vm.client, &config.font)?;
        Ok(dialog)
    }

    fn button(&self, index: usize) -> [i32; 4] {
        let offset = 2 * index as i32 + 1 - self.labels.len() as i32;
        if self.prompt.is_some() {
            [960 - WIDTH / 2 + offset * 144, TOP, WIDTH, HEIGHT]
        } else {
            [400, 540 - HEIGHT / 2 + offset * 48, 1120, HEIGHT]
        }
    }

    fn draw(&self, host: &mut dyn HostServices, client: ClientId, font: &str) -> Result<()> {
        let mut layers = Vec::new();
        let mut put = |rect: [i32; 4], paint: serde_json::Value| {
            let index = layers.len() as u32;
            layers.push(json!({"op":"put","layer":{"id":FIRST+index,"order":[10,index],"rect":rect,"paint":paint}}));
        };
        let text = |s: &str| json!({"kind":"text","text":s,"font":font,"size":36,"color":[255,255,255,255]});
        if let Some(prompt) = &self.prompt {
            put(
                [360, 330, 1200, 420],
                json!({"kind":"solid","color":[10,26,48,248]}),
            );
            put([412, 384, 1096, 222], text(prompt));
        }
        for (i, label) in self.labels.iter().enumerate() {
            let [x, y, w, h] = self.button(i);
            let color = if self.disabled.contains(&i) {
                [30, 36, 40, 160]
            } else if self.selected == i {
                [28, 112, 158, 255]
            } else {
                [52, 68, 84, 255]
            };
            put([x, y, w, h], json!({"kind":"solid","color":color}));
            put([x + 36, y + 12, w - 52, h - 12], text(label));
        }
        submit(host, client, json!(layers))
    }

    pub(in crate::adapter) fn close(
        &self,
        host: &mut dyn HostServices,
        client: ClientId,
    ) -> Result<()> {
        let count = self.labels.len() + usize::from(self.prompt.is_some());
        let layers: Vec<_> = (0..2 * count as u32)
            .map(|i| json!({"op":"remove","id":FIRST+i}))
            .collect();
        submit(host, client, json!(layers))
    }

    pub(in crate::adapter) fn poll(
        &mut self,
        host: &mut dyn HostServices,
        vm: &mut Scenario,
        input: InputFrame,
        font: &str,
    ) -> Result<bool> {
        let keys = input.buttons_pressed;
        // 0x1B00B4 stores a one-based button number. Cancel at 0x1B0353 writes zero.
        let base = usize::from(self.prompt.is_some());
        let choice = if let Some((until, answer)) = self.timeout
            && host.now_ms() >= until
        {
            answer
        } else if keys & (buttons::ESCAPE | buttons::MOUSE_RIGHT) != 0 {
            if self.prompt.is_none() {
                return Ok(false);
            }
            0
        } else if keys & buttons::MOUSE_LEFT != 0 {
            let Some(index) = (0..self.labels.len()).find(|&i| {
                let [x, y, w, h] = self.button(i);
                (x..x + w).contains(&input.pointer_x) && (y..y + h).contains(&input.pointer_y)
            }) else {
                return Ok(false);
            };
            if self.disabled.contains(&index) {
                return Ok(false);
            }
            self.original[index] + base
        } else if keys & (buttons::ENTER | buttons::SPACE) != 0 {
            self.original[self.selected] + base
        } else {
            let n = self.labels.len();
            let step = if keys & (buttons::LEFT | buttons::UP) != 0 {
                n - 1
            } else if keys & (buttons::RIGHT | buttons::DOWN) != 0 {
                1
            } else {
                0
            };
            if step != 0 {
                for _ in 0..n {
                    self.selected = (self.selected + step) % n;
                    if !self.disabled.contains(&self.selected) {
                        break;
                    }
                }
                self.draw(host, vm.client, font)?;
            }
            return Ok(false);
        };
        self.close(host, vm.client)?;
        vm.answer_dialog(&self.event, self.destination, choice as i32)?;
        // Win32 0x5164A0. The direct profile has no installed save
        // backing, so repeated choices are remembered for this session.
        if let Some((base, slots)) = self.history {
            let answers = vm.lb_choices.entry(base).or_default();
            if answers.len() < slots && !answers.contains(&choice) {
                answers.push(choice);
            }
        }
        Ok(true)
    }

    pub(in crate::adapter) fn finish(self, vm: &mut Scenario) -> Result<()> {
        vm.complete(self.event)
    }
}

// 0x20E040 consumes one $d-separated list per language. 0x20D938
// adds the startup base (zero at 0x2D44F7) to the original row index.
// A nonnegative history ID needs the persistent selection table.
#[derive(Default)]
struct Rows {
    labels: Vec<String>,
    original: Vec<usize>,
    disabled: Vec<usize>,
    history: Option<(u16, usize)>,
    timed: Option<usize>,
}

fn choices(
    mut data: &[u8],
    language: Language,
    lb: bool,
    mut condition: impl FnMut(&str) -> Result<bool>,
) -> Result<Rows> {
    use crate::script::{string, word};
    let history = word(&mut data)? as i16;
    let mode = word(&mut data)?;
    let read_base = word(&mut data)?;
    ensure!(
        (history == -1 && mode == 0 && read_base == 0) || (lb && history >= 0),
        "unsupported LUCA SELECT history or mode"
    );
    let mut rows = Rows::default();
    let mut count = None;
    for lang in 0..3 {
        let text = string(&mut data)?;
        let text = text.strip_suffix("$d").unwrap_or(&text);
        let mut n = 0;
        for label in text.split("$d") {
            n += 1;
            // 0x4C4DE0 filters before building the visible-to-original
            // mapping. The second predicate disables a visible button.
            let mut label = label;
            let mut visible = true;
            let mut disabled = false;
            if lb && let Some(raw) = label.strip_prefix('[') {
                let (prefix, body) = raw.split_once(']').context("missing LB choice delimiter")?;
                let (show, lock) = prefix.split_once(',').context("invalid LB choice gates")?;
                if lang == language as usize {
                    visible = show.is_empty() || condition(show)?;
                    disabled = visible && !lock.is_empty() && condition(lock)?;
                }
                label = body;
            }
            if lb {
                label = label.strip_prefix("$S024").unwrap_or(label);
            }
            ensure!(
                n <= 9 && !label.trim().is_empty() && !label.contains(['[', '$', '\n', '\r']),
                "unsupported LUCA SELECT label"
            );
            if lang == language as usize && visible {
                if disabled {
                    rows.disabled.push(rows.labels.len());
                }
                rows.original.push(n - 1);
                rows.labels.push(label.to_owned());
            }
        }
        ensure!(
            count.is_none_or(|c| c == n),
            "LUCA SELECT language count mismatch"
        );
        count = Some(n);
    }
    ensure!(
        rows.disabled.len() < rows.labels.len(),
        "no available LUCA choices"
    );
    if lb && history >= 0 {
        // The third header word is a selection ID and the fourth a
        // read flag. The separate first trailer word selects timed UI.
        let &[timed @ 0..=1, 0, slots @ 1..=10, 0, 0, 0] = data else {
            bail!("unsupported LB_EN SELECT mode");
        };
        rows.history = Some((history as u16, slots as usize));
        rows.timed = count.filter(|_| timed == 1);
        return Ok(rows);
    }
    ensure!(
        matches!(data, [] | [0, 0] | [0, 0, 0, 0]),
        "unsupported LUCA SELECT options"
    );
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions_preserve_original_indices_and_timeout_answer() -> Result<()> {
        let mut data = vec![3, 0, 1, 0, 0, 0];
        for _ in 0..3 {
            crate::profile::put_string(&mut data, "[(0),]hide$d[,(1)]lock$d$S024play")?;
        }
        data.extend([1, 0, 4, 0, 0, 0]);
        let rows = choices(&data, Language::English, true, |expr| Ok(expr == "(1)"))?;
        assert_eq!(rows.labels, ["lock", "play"]);
        assert_eq!(rows.original, [1, 2]);
        assert_eq!(rows.disabled, [0]);
        assert_eq!(rows.timed, Some(3));
        Ok(())
    }

    #[test]
    fn select_validates_all_languages_and_rejects_unimplemented_options() {
        let encode = |third: &str| {
            let mut data = vec![255, 255, 0, 0, 0, 0];
            for text in ["A$dB", "C$dD", third] {
                data.extend((-(text.len() as i16)).to_le_bytes());
                data.extend(text.as_bytes());
                data.push(0);
            }
            data
        };
        let parse = |data: &[u8]| {
            choices(data, Language::English, false, |_| unreachable!()).map(|v| v.labels)
        };
        let mut valid = encode("E$dF$d");
        assert_eq!(parse(&valid).unwrap(), ["C", "D"]);
        for invalid in ["E", "[1,1]E$dF", "E$d$dF", "E$dF$dG"] {
            assert!(parse(&encode(invalid)).is_err());
        }
        for len in 0..valid.len() {
            assert!(parse(&valid[..len]).is_err());
        }
        valid.extend([1, 0]);
        assert!(parse(&valid).is_err());
        let mut persistent = encode("E$dF");
        persistent[..2].fill(0);
        assert!(parse(&persistent).is_err());
        persistent.extend([0, 0, 3, 0, 0, 0]);
        assert!(parse(&persistent).is_err());
        let lb = |data: &[u8]| choices(data, Language::English, true, |_| unreachable!());
        let Rows {
            labels, history, ..
        } = lb(&persistent).unwrap();
        assert_eq!(labels, ["C", "D"]);
        assert_eq!(history, Some((0, 3)));
        let mode = persistent.len() - 6;
        persistent[mode] = 1;
        assert_eq!(lb(&persistent).unwrap().timed, Some(2));
        persistent[mode] = 2;
        assert!(lb(&persistent).is_err());
    }
}
