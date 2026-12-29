// SPDX-License-Identifier: MPL-2.0
//! The 0.220 release program's built-in helpers behind `PRODUCT` COM 50,
//! 2000–2002 and 99991–100001 (early dispatcher `0x42e698`; argument slots
//! COM, LET, PINT..PINT8, PSTR).
//!
//! COM 2000–2002 open the program's own modal property dialogs
//! (`IDD_OPT1/2/3_DIALOG`, procedures `0x42f1d4`, `0x42f584`, `0x42f9a0`)
//! over the numeric array named by PINT. Their layouts come from the
//! dialog templates (MS P Gothic 9 pt) at 1.5 pixels per dialog unit;
//! checkboxes, radio buttons and trackbars become shared UI toggles and
//! sliders with the trackbars' integer ranges. COM 50 writes the frame
//! as the program's 800×600 24-bit BMP; COM 99991 copies the selected
//! pad's sixteen button bits into PINT(1..16).
use super::{Runtime, TaskId, syn};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    image_processing::{ImageJob, ImageProcessState},
    path::VfsPath,
    service::{EngineQuery, HostServices, buttons},
};
use serde_json::{Value, json};

const ROOT: u32 = 0x5953_4F00;
const OK: u32 = ROOT + 1;
const CANCEL: u32 = ROOT + 2;
/// Widget id of dialog control `id` (resource ids 1003..1035).
const fn control(id: u32) -> u32 {
    ROOT + 0x10 + id - 1000
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Check,
    Radio,
    /// Trackbar with its `TBM_SETRANGE` maximum (minimum 0).
    Track(u32),
    Group,
    Text,
}

/// One dialog control: resource id, rectangle in dialog units, caption.
struct Control {
    id: u32,
    kind: Kind,
    rect: [i32; 4],
    text: &'static str,
}

const fn c(id: u32, kind: Kind, rect: [i32; 4], text: &'static str) -> Control {
    Control { id, kind, rect, text }
}

/// Template size, OK/Cancel rectangles, caption and controls.
struct Template {
    size: [i32; 2],
    ok: [i32; 4],
    cancel: [i32; 4],
    title: &'static str,
    controls: &'static [Control],
}

const OPT1: Template = Template {
    size: [207, 139],
    ok: [110, 117, 45, 15],
    cancel: [157, 117, 45, 15],
    title: "システム設定",
    controls: &[
        c(1003, Kind::Group, [3, 3, 200, 108], "システム設定項目"),
        c(1004, Kind::Check, [10, 20, 190, 11], "必ずウィンドウモードで起動する"),
        c(1005, Kind::Check, [10, 36, 190, 11], "バックログのデータもセーブ・ロードを行う"),
        c(1006, Kind::Check, [10, 52, 190, 11], "メニュースキップ中、未読テキストもスキップする"),
        c(1007, Kind::Check, [10, 68, 190, 11], "オートプレイ中、ボイス再生終了まで待つ"),
        c(1008, Kind::Check, [10, 84, 190, 11], "一度選択した選択肢の色を変えて表示する"),
    ],
};
const OPT2: Template = Template {
    size: [207, 137],
    ok: [110, 115, 45, 15],
    cancel: [159, 115, 45, 15],
    title: "テキスト設定",
    controls: &[
        c(1012, Kind::Group, [3, 3, 201, 32], "テキスト表示速度"),
        c(1013, Kind::Group, [3, 38, 201, 32], "テキスト文末停止時間"),
        c(1009, Kind::Track(200), [6, 11, 150, 22], ""),
        c(1010, Kind::Track(200), [6, 46, 150, 22], ""),
        c(1016, Kind::Text, [158, 18, 40, 13], ""),
        c(1015, Kind::Text, [158, 53, 40, 13], ""),
        c(1017, Kind::Group, [3, 73, 201, 32], "フォント"),
        c(1025, Kind::Radio, [10, 85, 40, 10], "ゴシック"),
        c(1026, Kind::Radio, [59, 85, 40, 10], "明朝"),
    ],
};
const OPT3: Template = Template {
    size: [207, 147],
    ok: [109, 124, 45, 15],
    cancel: [157, 124, 45, 15],
    title: "サウンド設定",
    controls: &[
        c(1023, Kind::Group, [3, 3, 200, 32], ""),
        c(1024, Kind::Group, [3, 43, 200, 32], ""),
        c(1014, Kind::Group, [3, 83, 200, 32], ""),
        c(1020, Kind::Track(256), [28, 12, 150, 22], ""),
        c(1021, Kind::Track(256), [28, 52, 150, 22], ""),
        c(1022, Kind::Track(256), [28, 92, 150, 22], ""),
        c(1027, Kind::Check, [17, 2, 61, 10], "ＢＧＭを再生する"),
        c(1028, Kind::Check, [17, 42, 65, 10], "効果音を再生する"),
        c(1029, Kind::Check, [17, 82, 58, 10], "音声を再生する"),
        c(1030, Kind::Text, [10, 22, 20, 11], "最小"),
        c(1031, Kind::Text, [10, 62, 20, 11], "最小"),
        c(1032, Kind::Text, [10, 102, 20, 11], "最小"),
        c(1033, Kind::Text, [180, 22, 20, 11], "最大"),
        c(1034, Kind::Text, [180, 62, 20, 11], "最大"),
        c(1035, Kind::Text, [180, 102, 20, 11], "最大"),
    ],
};

/// Control ↔ array element bindings of each dialog.
const OPT1_BIND: [(u32, usize); 5] = [(1004, 321), (1008, 322), (1005, 323), (1006, 324), (1007, 644)];
const OPT2_BIND: [(u32, usize); 2] = [(1009, 641), (1010, 642)];
const OPT2_FONT: usize = 643;
const OPT3_CHECK: [(u32, usize); 3] = [(1027, 961), (1028, 962), (1029, 963)];
const OPT3_TRACK: [(u32, usize); 3] = [(1020, 964), (1021, 965), (1022, 966)];
/// Sound layers driven by each OPT3 trackbar (`BGM.1-2`, `SE.11-22`, `VO.1-8`).
const OPT3_SOUNDS: [(&str, std::ops::RangeInclusive<u32>); 3] = [("BGM", 1..=2), ("SE", 11..=22), ("VO", 1..=8)];

/// An open 0.220 property dialog.
pub(super) struct OptionDialog {
    com: i64,
    task: Option<TaskId>,
    array: String,
    /// Control states: toggle 0/1 or trackbar position.
    values: std::collections::BTreeMap<u32, u32>,
    /// OPT3 trackbar positions at open, restored on cancel.
    initial: [u32; 3],
}

/// A COM 50 frame capture waiting to be written.
pub(super) struct PendingBitmap {
    job: ImageJob,
    path: VfsPath,
}

fn px(v: i32) -> i32 {
    v * 3 / 2
}
fn rect(r: [i32; 4]) -> [i32; 4] {
    [px(r[0]), px(r[1]), px(r[2]).max(1), px(r[3]).max(1)]
}

/// The 0.220 PRODUCT array argument: `@A` or `@A()`.
fn array_name(raw: &str) -> Result<String> {
    let v = raw.trim();
    let v = v.strip_prefix('@').context("PRODUCT array argument needs @A")?;
    Ok(v.strip_suffix("()").unwrap_or(v).to_ascii_uppercase())
}

/// The 0.220 BMP header as the program writes it (`0x42e698`): bfSize is
/// the byte 'M' followed by three bytes of uninitialized stack (written
/// as zero here), biSizeImage and the resolution fields are zero.
pub(super) fn bitmap(rgba: &[u8], size: [u32; 2]) -> Result<Vec<u8>> {
    ensure!(size == [800, 600] && rgba.len() == 800 * 600 * 4, "YU-RIS 0.220 COM=50 needs the 800×600 frame");
    let mut out = Vec::with_capacity(54 + 800 * 600 * 3);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&[b'M', 0, 0, 0]);
    out.extend_from_slice(&[0; 4]);
    for v in [54u32, 40, 800, 600] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    // The back buffer is a bottom-up BGR DIB.
    for row in (0..600).rev() {
        for p in rgba[row * 3200..(row + 1) * 3200].chunks_exact(4) {
            out.extend_from_slice(&[p[2], p[1], p[0]]);
        }
    }
    Ok(out)
}

impl Runtime {
    /// Run one 0.220 PRODUCT helper; COM numbers without one return.
    pub(super) fn product_220(&mut self, com: i64, a: &syn::Args, host: &mut dyn HostServices) -> Result<()> {
        let pint = || a.get("PINT").map(|v| array_name(v)).transpose();
        match com {
            50 => {
                let name = self.string_expr(a.get("PSTR").context("PRODUCT COM=50 needs PSTR")?)?;
                let path = super::saves::file_path(&name.replace('\\', "/"))?;
                ensure!(path.mount() == crysirror_core::path::Mount::Save, "PRODUCT COM=50 write outside the save namespace");
                ensure!(self.com50.is_none(), "YU-RIS COM=50 capture already pending");
                self.com50 = Some(PendingBitmap { job: host.begin_frame_capture(self.id)?, path });
            }
            2000..=2002 => {
                ensure!(self.options.is_none() && self.dialog.is_none(), "YU-RIS dialog already open");
                // Without PINT the program reuses the last referenced
                // variable; that stale reference is not reproduced.
                let array = pint()?.context("PRODUCT option dialog needs PINT")?;
                self.open_options(com, array, host)?;
            }
            99991 => {
                let array = pint()?.context("PRODUCT COM=99991 needs PINT")?;
                let pad = self.pad_select;
                for bit in 0..16 {
                    let held = self.controls.pad(pad, bit).is_some_and(|v| v > 0);
                    self.set_element(&array, bit + 1, i64::from(held))?;
                }
            }
            // keybd_event: Ctrl+V, Up, Down, Left, Right, Ctrl+Z, Ctrl+Y,
            // Enter.
            99992 | 99995..=100001 => self.synthesize_key(com),
            // The path separator into PSTR.
            99993 => {
                if let Some(out) = a.get("PSTR") {
                    self.store_string(out, "\\".into(), false, false)?;
                }
            }
            99994 => {
                if let Some(v) = a.get("PINT") {
                    let pad = self.value(v)?.int();
                    if (0..16).contains(&pad) {
                        self.pad_select = pad;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Write element `index` of a numeric array; out-of-range or missing
    /// arrays are ignored like the program's `0x42f154`.
    fn set_element(&mut self, array: &str, index: usize, value: i64) -> Result<()> {
        let Some(arr) = self.numeric_array_mut(array) else { return Ok(()) };
        if index < arr.len {
            let value = match arr.get(index) {
                Some(syn::Value::Flt(_)) => syn::Value::Flt(value as f64),
                _ => syn::Value::Int(value),
            };
            arr.set(index, value)?;
        }
        Ok(())
    }
    fn element(&self, array: &str, index: usize) -> i64 {
        self.numeric_array(array).and_then(|a| (index < a.len).then(|| a.get(index)).flatten()).map_or(0, |v| v.int())
    }

    /// `keybd_event` press and release pairs. The synthesized keys reach
    /// the focused window, which is the game's own: they arrive as press
    /// edges of this runtime's key counters on the next script frame.
    fn synthesize_key(&mut self, com: i64) {
        const CTRL: u32 = 0x11;
        let keys: &[u32] = match com {
            99992 => &[CTRL, 0x56],
            99995 => &[0x26],
            99996 => &[0x28],
            99997 => &[0x25],
            99998 => &[0x27],
            99999 => &[CTRL, 0x5A],
            100000 => &[CTRL, 0x59],
            _ => &[0x0D],
        };
        if self.keyboard_enabled {
            self.controls.inject(keys);
        }
    }

    fn open_options(&mut self, com: i64, array: String, host: &mut dyn HostServices) -> Result<()> {
        let t = match com {
            2000 => &OPT1,
            2001 => &OPT2,
            _ => &OPT3,
        };
        let mut values = std::collections::BTreeMap::new();
        let mut initial = [0; 3];
        match com {
            2000 => {
                for (id, k) in OPT1_BIND {
                    values.insert(id, u32::from(self.element(&array, k) != 0));
                }
            }
            2001 => {
                for (id, k) in OPT2_BIND {
                    values.insert(id, self.element(&array, k).clamp(0, 200) as u32);
                }
                let font = self.element(&array, OPT2_FONT);
                values.insert(1025, u32::from(font == 0));
                values.insert(1026, u32::from(font == 1));
            }
            _ => {
                for (id, k) in OPT3_CHECK {
                    values.insert(id, u32::from(self.element(&array, k) != 0));
                }
                for (i, (id, k)) in OPT3_TRACK.into_iter().enumerate() {
                    initial[i] = self.element(&array, k).clamp(0, 256) as u32;
                    values.insert(id, initial[i]);
                }
            }
        }
        let canvas = self.config.canvas;
        let (w, h) = (px(t.size[0]), px(t.size[1]) + 24);
        let (x, y) = ((canvas[0] as i32 - w) / 2, (canvas[1] as i32 - h) / 2);
        let font = self.text.font.clone();
        let mut ui = vec![
            json!({"op":"put","widget":{"id":ROOT,"kind":"panel","rect":[x,y,w,h],"color":[236,233,216,255],"modal":true,"z":30000}}),
            json!({"op":"put","widget":{"id":ROOT + 3,"parent":ROOT,"kind":"label","rect":[0,0,w,24],"text":t.title,"font":font,"text_size":13,"color":[10,36,106,255],"text_color":[255,255,255,255],"text_inset":[6,4]}}),
        ];
        let at = |r: [i32; 4]| {
            let r = rect(r);
            [r[0], r[1] + 24, r[2], r[3]]
        };
        for c in t.controls {
            let id = control(c.id);
            let widget = match c.kind {
                Kind::Group => json!({"id":id,"parent":ROOT,"kind":"label","rect":at(c.rect),"text":c.text,"font":font,"text_size":12,"color":[0,0,0,0],"text_color":[0,0,0,255]}),
                Kind::Text => json!({"id":id,"parent":ROOT,"kind":"label","rect":at(c.rect),"text":c.text,"font":font,"text_size":12,"color":[0,0,0,0],"text_color":[0,0,0,255]}),
                Kind::Check | Kind::Radio => json!({"id":id,"parent":ROOT,"kind":"toggle","rect":at(c.rect),"text":c.text,"font":font,"text_size":12,"value":values.get(&c.id).copied().unwrap_or(0) as f32}),
                Kind::Track(max) => json!({"id":id,"parent":ROOT,"kind":"slider","rect":at(c.rect),"value":values.get(&c.id).copied().unwrap_or(0) as f32 / max as f32}),
            };
            ui.push(json!({"op":"put","widget":widget}));
        }
        ui.push(json!({"op":"put","widget":{"id":OK,"parent":ROOT,"kind":"button","rect":at(t.ok),"text":"OK","font":font,"text_size":12}}));
        ui.push(json!({"op":"put","widget":{"id":CANCEL,"parent":ROOT,"kind":"button","rect":at(t.cancel),"text":"ｷｬﾝｾﾙ","font":font,"text_size":12}}));
        ui.push(json!({"op":"focus","id":OK}));
        host.submit_engine(self.id, 1, &serde_json::to_vec(&json!({"ui":ui}))?)?;
        self.options = Some(OptionDialog { com, task: self.current_id.clone(), array, values, initial });
        self.options_refresh(host)?;
        Ok(())
    }

    /// The dialogs' WM_INITDIALOG/WM_HSCROLL/BN_CLICKED side effects:
    /// OPT2's value readouts and OPT3's enable state and live volumes.
    fn options_refresh(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let Some(d) = &self.options else { return Ok(()) };
        let v = |id: u32| d.values.get(&id).copied().unwrap_or(0);
        let mut ui = Vec::new();
        let mut volumes = Vec::new();
        match d.com {
            2001 => {
                ui.push(json!({"op":"set_text","id":control(1016),"text":format!("{:3} ", v(1009))}));
                ui.push(json!({"op":"set_text","id":control(1015),"text":format!("{:4} ", 50 * v(1010) + 500)}));
            }
            2002 => {
                for (i, ((check, _), (track, _))) in OPT3_CHECK.into_iter().zip(OPT3_TRACK).enumerate() {
                    let on = v(check) == 1;
                    ui.push(json!({"op":"set_enabled","id":control(track),"enabled":on}));
                    volumes.push((i, if on { v(track) } else { 0 }));
                }
            }
            _ => {}
        }
        if !ui.is_empty() {
            host.submit_engine(self.id, 1, &serde_json::to_vec(&json!({"ui":ui}))?)?;
        }
        for (group, volume) in volumes {
            self.options_volume(group, volume, host)?;
        }
        Ok(())
    }

    fn options_volume(&mut self, group: usize, volume: u32, host: &mut dyn HostServices) -> Result<()> {
        let (prefix, range) = &OPT3_SOUNDS[group];
        for n in range.clone() {
            self.sound_volume(&format!("{prefix}.{n}"), i64::from(volume), host)?;
        }
        Ok(())
    }

    /// Poll the open dialog; `true` while the script waits for it.
    pub(super) fn options_pump(&mut self, pressed: u64, host: &mut dyn HostServices) -> Result<bool> {
        if let Some(b) = &mut self.com50 {
            match b.job.poll()? {
                ImageProcessState::Pending => return Ok(true),
                ImageProcessState::Failed(e) => bail!("YU-RIS COM=50 frame capture: {e}"),
                ImageProcessState::Ready(image) => {
                    let bytes = bitmap(&image.rgba(), image.size())?;
                    let path = self.com50.take().unwrap().path;
                    self.stage_write(host, path, bytes)?;
                }
            }
        }
        let Some(com) = self.options.as_ref().map(|d| d.com) else { return Ok(false) };
        let events: Vec<Value> = serde_json::from_slice(&host.query_engine(self.id, EngineQuery::UiSubtreeEvents(ROOT))?)?;
        let mut result = (pressed & buttons::ESCAPE != 0).then_some(2);
        let mut changed = None;
        for e in &events {
            let Some(id) = e["widget"]["id"].as_u64().map(|v| v as u32) else { continue };
            match (e["kind"].as_str(), id) {
                (Some("activate"), OK) => result = Some(1),
                (Some("activate"), CANCEL) => result = result.or(Some(2)),
                (Some("change"), _) => {
                    let value = e["value"].as_f64().unwrap_or(0.) as f32;
                    let template = match com {
                        2000 => &OPT1,
                        2001 => &OPT2,
                        _ => &OPT3,
                    };
                    let Some(c) = template.controls.iter().find(|c| control(c.id) == id) else { continue };
                    let d = self.options.as_mut().unwrap();
                    match c.kind {
                        Kind::Track(max) => {
                            let pos = (value.clamp(0., 1.) * max as f32).round() as u32;
                            d.values.insert(c.id, pos);
                            if com == 2002 {
                                // WM_HSCROLL sets the group's volume directly.
                                let group = OPT3_TRACK.iter().position(|(t, _)| *t == c.id).unwrap();
                                self.options_volume(group, pos, host)?;
                            }
                        }
                        Kind::Radio => {
                            // Auto radio buttons: a click selects one.
                            for other in [1025, 1026] {
                                d.values.insert(other, u32::from(other == c.id));
                            }
                            let ui: Vec<_> = [1025u32, 1026].iter().map(|o| json!({"op":"set_value","id":control(*o),"value":if *o == c.id { 1. } else { 0. }})).collect();
                            host.submit_engine(self.id, 1, &serde_json::to_vec(&json!({"ui":ui}))?)?;
                        }
                        _ => {
                            d.values.insert(c.id, u32::from(value > 0.5));
                        }
                    }
                    changed = Some(());
                }
                _ => {}
            }
        }
        if changed.is_some() && com != 2002 || changed.is_some() && events.iter().any(|e| e["kind"] == "change" && OPT3_CHECK.iter().any(|(c, _)| e["widget"]["id"] == control(*c))) {
            self.options_refresh(host)?;
        }
        let Some(result) = result else { return Ok(true) };
        let d = self.options.take().unwrap();
        host.submit_engine(self.id, 1, &serde_json::to_vec(&json!({"ui":[{"op":"remove","id":ROOT}]}))?)?;
        let v = |id: u32| i64::from(d.values.get(&id).copied().unwrap_or(0));
        let task = d.task.clone();
        let run = |rt: &mut Self| -> Result<()> {
            if result == 1 {
                match d.com {
                    2000 => {
                        for (id, k) in OPT1_BIND {
                            rt.set_element(&d.array, k, v(id))?;
                        }
                    }
                    2001 => {
                        for (id, k) in OPT2_BIND {
                            rt.set_element(&d.array, k, v(id))?;
                        }
                        // Neither radio checked keeps the stored font.
                        let font = if v(1025) == 1 { Some(0) } else if v(1026) == 1 { Some(1) } else { None };
                        if let Some(font) = font {
                            rt.set_element(&d.array, OPT2_FONT, font)?;
                        }
                    }
                    _ => {
                        for (id, k) in OPT3_CHECK.into_iter().chain(OPT3_TRACK) {
                            rt.set_element(&d.array, k, v(id))?;
                        }
                    }
                }
            }
            Ok(())
        };
        match task {
            Some(id) if self.tasks.contains_key(&id) => {
                let slot = self.tasks.get_mut(&id).unwrap();
                std::mem::swap(&mut self.current, slot);
                let res = run(self);
                let slot = self.tasks.get_mut(&id).unwrap();
                std::mem::swap(&mut self.current, slot);
                res?;
            }
            Some(_) => {}
            None => run(self)?,
        }
        if result == 2 && d.com == 2002 {
            // IDCANCEL restores every group to its opening trackbar value,
            // whatever its checkbox.
            for (group, volume) in d.initial.into_iter().enumerate() {
                self.options_volume(group, volume, host)?;
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmap_matches_the_release_header_and_row_order() {
        let mut rgba = vec![0u8; 800 * 600 * 4];
        rgba[..4].copy_from_slice(&[1, 2, 3, 255]);
        let b = bitmap(&rgba, [800, 600]).unwrap();
        assert_eq!(b.len(), 54 + 0x15F900);
        assert_eq!(&b[..10], b"BMM\0\0\0\0\0\0\0");
        assert_eq!(u32::from_le_bytes(b[10..14].try_into().unwrap()), 54);
        assert_eq!(u16::from_le_bytes(b[28..30].try_into().unwrap()), 24);
        // The top-left pixel is the first pixel of the last row.
        let last = 54 + 599 * 2400;
        assert_eq!(&b[last..last + 3], &[3, 2, 1]);
        assert!(bitmap(&rgba[..16], [2, 2]).is_err());
    }
}
