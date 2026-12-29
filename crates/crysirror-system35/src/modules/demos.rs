//! Opening and ending demos. Two titles store them as numbered JPEG frames in
//! an ALK file. The rest are drawn by code of their own that no published
//! source describes, so the script goes on without them.

use std::rc::Rc;

use crate::cg::to_image;
use crate::engine::{Engine, R};
use crate::input::CANCELABLE;
use crate::io::DemoFrames;

const FRAME_MS: u64 = 1000 / 30;

pub(super) type Alk = Rc<dyn DemoFrames>;

impl Engine {
    /// The ALK file of a number, which stands just before its extension.
    pub(super) fn open_alk(&self, no: usize) -> Option<Alk> {
        let mut names = self.files.names();
        names.sort();
        let name = names.into_iter().find(|n| {
            let Some((stem, end)) = n.rsplit_once('.') else {
                return false;
            };
            let digit = stem
                .chars()
                .last()
                .and_then(|c| c.to_digit(10))
                .unwrap_or(0);
            end.eq_ignore_ascii_case("alk") && digit as usize == no
        });
        let Some(name) = name else {
            self.warn(format!("demo file {no} (.alk) is missing"));
            return None;
        };
        self.files
            .demo_frames(&name)
            .map_err(|e| self.warn(format!("{name}: {e}")))
            .ok()
    }

    async fn play_film(&mut self, file: usize, music: i32) -> R {
        let Some(film) = self.open_alk(file) else {
            return Ok(());
        };
        // The demo starts on key-up. The normal release_wait command
        // always sleeps for 50 ms, even when no input is down.
        while self.held_keys() != 0 {
            self.frame().await?;
        }
        if music != 0 {
            self.play_track(music, 0, 100, 0);
        }
        let start = self.now();
        loop {
            let n = (self.now() - start) / FRAME_MS;
            if n >= film.slot_count() as u64 {
                break;
            }
            match film
                .frame(n as usize)
                .and_then(|data| self.codecs.picture(&data).ok())
            {
                Some(p) => {
                    self.gfx.blend_image(&to_image(&p, false), 0, 0, 255);
                    self.gfx.update_all();
                }
                None => self.warn("a demo frame is missing or cannot be decoded"),
            }
            let left = ((n + 1) * FRAME_MS) as i64 - (self.now() - start) as i64;
            if self.key_wait(left.max(1) as i32, CANCELABLE).await? != 0 {
                break;
            }
        }
        if music != 0 {
            self.stop_track(0);
        }
        Ok(())
    }

    /// `Init` of every demo: three handles, then whether it is ready.
    pub(super) fn demo_init(&mut self, ready: i32) -> R {
        self.values::<3>()?;
        let to = self.var()?;
        self.put(to, ready);
        Ok(())
    }

    pub(super) async fn call_demo(&mut self, module: &str, name: &str) -> R<bool> {
        let film = matches!(module, "nightdemondemo" | "tdemo");
        match (module, name) {
            (_, "Init") => self.demo_init(i32::from(!matches!(module, "ndemo" | "ndemoe")))?,
            ("nightdemondemo", "Run") => {
                let [no, _] = self.values()?;
                if let Some(&music) = [0, 1, 85].get(no as usize) {
                    self.play_film(no as usize + 1, music).await?;
                } else {
                    self.warn(format!("unknown NightDemonDemo number {no}"));
                }
            }
            ("tdemo", "Run") => self.play_film(0, 1).await?,
            (_, "SetKeyCancelFlag" | "SetLoopFlag" | "SetDrawStaffFlag") => {
                self.value()?;
            }
            (_, "Run" | "SetWaveNum") if !film => {
                match (module, name) {
                    ("alicelogo", _) => drop(self.values::<2>()?),
                    ("eedemo", _) => drop(self.value()?),
                    _ => {}
                }
                self.missing_function(&format!("{module}.{name}"));
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
