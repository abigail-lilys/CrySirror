// SPDX-License-Identifier: MPL-2.0
//! `WINDOW[]`, `WINDOWINFO[]`, `WINDOWEND[]` of compiled projects (manual
//! `window/*.html`, plus the 0.5xx keys `WSX`/`WSY`, `MAXIMIZE`, `RESIZE`,
//! `FLASH`, `FULLSCREEN2`). Window 0 is the host's game window: caption,
//! full screen, minimise and topmost go to the host; geometry is the
//! canvas. Sub-windows 1–3 (the engine's debugging views) keep their state
//! but are not presented.
use super::{Runtime, syn};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::service::HostServices;
use serde_json::json;

#[derive(Clone, Debug, Default)]
pub(super) struct WindowState {
    pub exists: bool,
    pub caption: String,
    pub e: bool,
    pub x: i64,
    pub y: i64,
    pub z: i64,
    pub size: Option<[i64; 2]>,
    pub frame: Option<[i64; 2]>,
    pub fullscreen: bool,
    pub fullscreen_button: bool,
    pub minimized: bool,
    pub maximized: bool,
    /// `MAXMODE`/`MINMODE` (window bytes +27/+28): whether a title-bar
    /// maximize/minimize request is carried out (0x45d54c); otherwise it
    /// only sets `_WINDOW_EXEC_MAX`/`_MIN`. CrySirror's host window offers
    /// games no such buttons, so no request arrives.
    pub max_mode: i64,
    pub min_mode: i64,
    pub resizable: bool,
    pub close_mode: i64,
    pub cg: Option<String>,
    pub menu: Option<String>,
}

impl Runtime {
    fn window(&mut self, no: usize) -> &mut WindowState {
        let canvas = self.config.canvas;
        let w = &mut self.windows[no];
        if no == 0 && !w.exists {
            *w = WindowState { exists: true, e: true, fullscreen_button: true, size: Some([i64::from(canvas[0]), i64::from(canvas[1])]), ..Default::default() };
        }
        w
    }

    pub(super) fn window_command(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let no = a.get("NO").map(|v| self.value(v).map(|v| v.int())).transpose()?.unwrap_or(0);
        ensure!((0..=3).contains(&no), "WINDOW NO {no}");
        let no = no as usize;
        let mut ui = Vec::new();
        let mut text = Vec::new();
        let mut nums = Vec::new();
        for (k, v) in &a {
            match k.as_str() {
                "NO" => {}
                "CAPTION" | "CGID" | "MENUID" | "REGIONID" | "DRAGID" => text.push((k.clone(), self.cg_text(v)?)),
                _ => nums.push((k.clone(), self.value(v)?.int())),
            }
        }
        if no > 0 && !self.windows[no].exists {
            ensure!(text.iter().any(|(k, _)| k == "CAPTION") || text.iter().any(|(k, _)| k == "CGID"), "WINDOW {no} creation needs CAPTION");
            self.windows[no] = WindowState { exists: true, e: true, ..Default::default() };
        }
        let topmost_before = self.window(no).z;
        for (k, v) in text {
            let w = self.window(no);
            match k.as_str() {
                "CAPTION" => {
                    w.caption = v.clone();
                    if no == 0 {
                        ui.push(json!({"op":"set_title","text":v}));
                    }
                }
                "CGID" => w.cg = Some(v),
                "MENUID" => w.menu = Some(v),
                // Shaped and draggable windows keep the host frame.
                _ => {}
            }
        }
        for (k, v) in nums {
            let w = self.window(no);
            match k.as_str() {
                "E" => w.e = v != 0,
                "A" => w.e = v != 0,
                "X" => w.x = v,
                "Y" => w.y = v,
                "Z" => w.z = v,
                "SX" => w.size.get_or_insert([0, 0])[0] = v,
                "SY" => w.size.get_or_insert([0, 0])[1] = v,
                "WSX" => w.frame.get_or_insert([0, 0])[0] = v,
                "WSY" => w.frame.get_or_insert([0, 0])[1] = v,
                "ACTIVE" | "FLASH" | "FLASHTIME" => {}
                "FULLSCREEN" => {
                    w.fullscreen = v != 0;
                    if no == 0 {
                        ui.push(json!({"op":"set_fullscreen","enabled":v != 0}));
                    }
                }
                "FULLSCREENBUTTON" => w.fullscreen_button = v != 0,
                "MAXIMIZE" => w.maximized = v != 0,
                "RESIZE" => w.resizable = v != 0,
                "MINIMIZE" => {
                    w.minimized = v == 1;
                    if no == 0 {
                        ui.push(json!({"op":"set_window_minimized","minimized":v == 1}));
                    }
                }
                "CLOSEMODE" => w.close_mode = v,
                "MAXMODE" => w.max_mode = v & 0xff,
                "MINMODE" => w.min_mode = v & 0xff,
                other => bail!("unsupported WINDOW attribute {other}"),
            }
        }
        if no == 0 {
            let z = self.window(0).z;
            if z != topmost_before && (z == 1 || topmost_before == 1) {
                host.request_game_window_topmost(self.id, z == 1)?;
            }
        }
        if !ui.is_empty() {
            host.submit_engine(self.id, 1, &serde_json::to_vec(&json!({"ui": ui}))?)?;
        }
        Ok(())
    }

    pub(super) fn window_info(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        let no = a.get("NO").map(|v| self.value(v).map(|v| v.int())).transpose()?.unwrap_or(0);
        ensure!((0..=3).contains(&no), "WINDOWINFO NO {no}");
        let out = a.get("LET").context("WINDOWINFO needs LET")?.clone();
        let mut flags = Vec::new();
        for (k, v) in &a {
            if !matches!(k.as_str(), "NO" | "LET") && self.value(v)?.int() != 0 {
                flags.push(k.clone());
            }
        }
        let key = flags.first().context("WINDOWINFO without a query")?.clone();
        let canvas = self.config.canvas.map(i64::from);
        let w = self.window(no as usize).clone();
        if key == "CAPTION" {
            return self.store_string(&out, w.caption, false, false);
        }
        let value = match key.as_str() {
            "EXIST" => i64::from(w.exists),
            "E" => i64::from(w.e),
            "ACTIVE" => i64::from(no == 0),
            "X" => w.x,
            "Y" => w.y,
            "SX" => w.size.map_or(canvas[0], |s| s[0]),
            "SY" => w.size.map_or(canvas[1], |s| s[1]),
            "WSX" => w.frame.map_or(canvas[0], |s| s[0]),
            "WSY" => w.frame.map_or(canvas[1], |s| s[1]),
            "FULLSCREEN" | "FULLSCREEN2" => i64::from(w.fullscreen),
            "FULLSCREENBUTTON" => i64::from(w.fullscreen_button),
            "MINIMIZE" => i64::from(w.minimized),
            "MAXIMIZE" => i64::from(w.maximized),
            "CLOSEMODE" => w.close_mode,
            "MAXMODE" => w.max_mode,
            "MINMODE" => w.min_mode,
            // The canvas is shown on one display.
            "DISPLAYNO" => 0,
            other => bail!("unsupported WINDOWINFO query {other}"),
        };
        self.store_number(&out, syn::Value::Int(value))
    }

    pub(super) fn window_end(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        let no = a.get("NO").map(|v| self.value(v).map(|v| v.int())).transpose()?.context("WINDOWEND needs NO")?;
        ensure!((1..=3).contains(&no), "WINDOWEND NO {no}");
        self.windows[no as usize] = WindowState::default();
        Ok(())
    }
}

impl Runtime {
    /// 0.5xx `SYSTEM[]`: background execution and screensaver policy (the
    /// host keeps presenting; recorded only), and the screen size.
    pub(super) fn system_command(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        for (k, v) in &a {
            let v = self.value(v)?.int();
            match k.as_str() {
                "BACKGROUNDEXEC" | "SCREENSAVER" => {}
                "TIMECOUNT" | "TIMECOUNT2" | "TIMECOUNT3" | "TIMECOUNT4" => {
                    let clock = k.strip_prefix("TIMECOUNT").unwrap().parse::<usize>().unwrap_or(1) - 1;
                    let elapsed = self.now.saturating_sub(self.start_ms.unwrap_or(self.now));
                    self.clocks.set_running(clock, v != 0, elapsed);
                }
                "SX" => ensure!(v == i64::from(self.config.canvas[0]), "SYSTEM SX {v} differs from the canvas"),
                "SY" => ensure!(v == i64::from(self.config.canvas[1]), "SYSTEM SY {v} differs from the canvas"),
                other => bail!("unsupported SYSTEM attribute {other}"),
            }
        }
        Ok(())
    }
}
