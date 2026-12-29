// SPDX-License-Identifier: MPL-2.0
use super::{
    module::{Flags, Module, Script},
    save::Transfer,
    scenario::{Action, Modal, Scene, line},
};
use anyhow::{Context, Result, ensure};

// CMAP:LoadMap stores map-space targets indexed by the original destination ID.
pub(super) const POINTS: [[i32; 2]; 14] = [
    [617, 811],
    [856, 752],
    [958, 846],
    [533, 878],
    [929, 848],
    [783, 753],
    [881, 645],
    [1036, 659],
    [1140, 377],
    [10, 900],
    [780, 814],
    [621, 665],
    [686, 560],
    [773, 488],
];

impl Scene {
    fn panel(&mut self, kind: Modal, labels: &[&str]) {
        self.modal = Some(kind);
        self.options = labels
            .iter()
            .enumerate()
            .map(|(i, s)| (i as i32, (*s).to_owned()))
            .collect();
        self.cursor = 0;
        self.cancel = true;
        self.waiting = true;
    }
    pub fn pause_menu(&mut self, resume_wait: bool) {
        self.ui_wait = resume_wait;
        let labels = ["Hide text", "Load", "Return to title"];
        let count = if self.exit_disabled { 2 } else { 3 };
        self.panel(Modal::Pause, &labels[..count]);
    }
    pub fn hide_text(&mut self) {
        self.panel(Modal::Hide, &[]);
        self.text_hidden = true;
    }
    pub fn log(&mut self) {
        self.panel(Modal::Log, &[]);
        self.page = Some(0);
    }
    pub fn close_view(&mut self) {
        self.page = None;
        self.text_hidden = false;
        self.modal = None;
        self.waiting = self.ui_wait;
        self.ui_wait = false;
    }
    pub fn slots(&mut self, load: bool, result: Option<u32>, legacy: bool) {
        self.panel(
            Modal::Slots {
                load,
                result,
                legacy,
            },
            &[],
        );
        let title = if load { "Load" } else { "Save" };
        for i in 0..if legacy { 11 } else { 16 } {
            self.options.push((
                i,
                if legacy && i == 10 {
                    format!("{title}  Auto")
                } else {
                    format!("{title}  #{:02}", i + 1)
                },
            ));
        }
    }
    pub fn standalone_menu(&mut self) {
        self.panel(
            Modal::Standalone,
            &["Standalone", "Normal", "Select scenario", "Load"],
        );
    }
    pub fn list_sections(&mut self, m: &Module, page: usize) {
        self.panel(Modal::Section(page), &[]);
        self.options.extend(
            m.scripts
                .iter()
                .filter(|(n, s)| **n > 0 && s.bytes.contains(&b'@'))
                .skip(page * 14)
                .take(15)
                .map(|(id, _)| (*id, format!("SC{id:04}"))),
        );
        if self.options.len() == 15 {
            self.options.pop();
            self.options.push((-2, "Next".into()));
        }
        if page > 0 {
            self.options.push((-3, "Previous".into()));
        }
    }
    pub fn map_view(&mut self, script: &Script, flags: &Flags) -> Result<()> {
        self.map = true;
        self.message.clear();
        self.hidden = false;
        self.dest = Some(flags.address("S", 34)?);
        let mask = flags.get(flags.address("M", 34)?)?;
        let last = flags.get(self.dest.unwrap())?;
        // The text-only fallback has the same first eleven names. The
        // graphical map splits its file entry into save, load and exit.
        let mut pc = script
            .bytes
            .windows(8)
            .rposition(|s| s.eq_ignore_ascii_case(b"@SelectC"))
            .context("map needs location list")?;
        line(&script.bytes, &mut pc)?;
        for i in 0..14 {
            let name = if i < 11 {
                line(&script.bytes, &mut pc)?
            } else {
                ["Save", "Load", "Return"][i - 11].to_owned()
            };
            if mask & (1 << i) == 0 {
                self.options.push((i as i32 + 1, name));
            }
        }
        ensure!(!self.options.is_empty(), "empty CLW map");
        self.cursor = self
            .options
            .iter()
            .position(|(n, _)| *n == last)
            .unwrap_or(0);
        self.cancel = false;
        self.waiting = true;
        Ok(())
    }
    pub fn request(
        &mut self,
        f: &Flags,
        slot: usize,
        load: bool,
        result: Option<u32>,
    ) -> Result<()> {
        let data = if load {
            None
        } else {
            Some(self.history.encode(f, self.next)?)
        };
        self.transfer = Some(Transfer { slot, data, result });
        Ok(())
    }
    pub fn choose_modal(&mut self, f: &mut Flags, n: i32) -> Result<()> {
        self.options.clear();
        self.cursor = 0;
        self.waiting = self.ui_wait;
        match self.modal.take().context("missing panel")? {
            Modal::Pause => match n {
                0 => self.hide_text(),
                1 => self.slots(true, None, false),
                2 => self.request_title(f)?,
                _ => {}
            },
            Modal::Slots {
                load,
                result,
                legacy,
            } => {
                if n < 0 {
                    if let Some(a) = result {
                        f.set(a, -1)?;
                    }
                } else if legacy {
                    f.set(f.address("F", 910)?, n + 1)?;
                    self.panel(
                        Modal::Confirm {
                            load,
                            slot: if n == 10 && load { 15 } else { n as usize },
                        },
                        &["Confirm", "Cancel"],
                    );
                } else {
                    self.request(f, n as usize, load, result)?;
                }
            }
            Modal::Confirm { load, slot } => {
                if n == 0 {
                    self.request(f, slot, load, None)?;
                } else {
                    self.slots(load, None, true);
                }
            }
            Modal::Standalone => match n {
                0 | 1 => self.standalone = n == 0,
                2 => self.queue.push_back(Action::Sections),
                3 => self.slots(true, None, true),
                _ => {}
            },
            Modal::Section(page) => {
                if n > 0 {
                    self.next = Some(n);
                } else if n < -1 {
                    self.modal = Some(Modal::Section(if n == -2 {
                        page + 1
                    } else {
                        page.saturating_sub(1)
                    }));
                }
            }
            Modal::Log | Modal::Hide => self.close_view(),
        }
        if self.modal.is_none() {
            self.ui_wait = false;
        }
        Ok(())
    }
}
