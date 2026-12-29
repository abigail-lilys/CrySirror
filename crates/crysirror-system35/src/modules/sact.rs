//! SACT, the sprite module of System 3.9 titles: its function table.

use std::rc::Rc;

use super::sprites::{Cg, ITEMS, REVERSED_SLOT, SPRITES, TextArea, kind};
use crate::cg::to_image;
use crate::effects::{Effect, Transition};
use crate::engine::{Engine, R};
use crate::io::Kind;
use crate::raster::{Image, Rect};
use crate::script::le32;

const PICTURES: i32 = 65535;

impl Engine {
    /// Run one function. False when it is unknown and read no arguments.
    pub(super) async fn call_sact(&mut self, dll: usize, name: &str) -> R<bool> {
        match name {
            "Init" => self.sact_init(dll)?,

            // Sprites.
            "CreateSprite" => {
                let [no, a, b, c, what] = self.values()?;
                self.create_sprite(no, [a, b, c], what);
            }
            "CreateTextSprite" => {
                let [no, x, y, w, h] = self.values()?;
                if self.usable(no) {
                    let sact = self.sact();
                    let at = (x - sact.origin.0, y - sact.origin.1);
                    if sact.exists(no) {
                        sact.delete(no);
                    }
                    if let Some(s) = sact.slot(no) {
                        (s.kind, s.visible, s.blend, s.home, s.at, s.w, s.h) =
                            (kind::TEXT, true, 255, at, at, w, h);
                        s.text = Some(TextArea {
                            canvas: Image::new(w, h, 0),
                            x: 0,
                            y: 0,
                        });
                    }
                }
            }
            "SetWallPaper" => {
                let no = self.value()?;
                self.set_wall(no);
            }
            "Clear" => self.sact().clear(),
            "Delete" => {
                let no = self.value()?;
                self.sact().delete(no);
            }
            "SpriteDeleteCount" => {
                let [no, count] = self.values()?;
                self.for_sprites(no, count, |s, n| s.delete(n));
            }
            "Draw" => self.sact_draw(true).await?,
            "DrawEffect" => {
                let [what, time] = self.values()?;
                let cancel = self.sact().version < 110 || self.value()? != 0;
                self.sact_effect(what, time, cancel).await?;
            }
            "DrawEffectAlphaMap" => {
                let [mask, time, cancel] = self.values()?;
                self.sact_mask_effect(mask, time, cancel != 0).await?;
            }
            "QuakeScreen" => {
                let [what, a, b, time] = self.values()?;
                let cancel = self.sact().version < 110 || self.value()? != 0;
                if what < 2 {
                    self.sact_shake_screen(what == 1, a, b, time * 10, cancel)
                        .await?;
                }
            }
            "SetOrigin" => {
                let [x, y] = self.values()?;
                self.sact().origin = (x, y);
            }
            "SetShow" => {
                let [no, count, show] = self.values()?;
                self.for_sprites(no, count, |s, n| s.with(n, |s| s.visible = show == 1));
            }
            "SetBlendRate" => {
                let [no, count, rate] = self.values()?;
                self.for_sprites(no, count, |s, n| s.with(n, |s| s.blend = rate));
            }
            "SetPos" => {
                let [no, x, y] = self.values()?;
                let sact = self.sact();
                let at = (x - sact.origin.0, y - sact.origin.1);
                if let Some(s) = sact.slot(no) {
                    (s.home, s.at) = (at, at);
                }
            }
            "SetMove" => {
                let [no, x, y] = self.values()?;
                let sact = self.sact();
                let to = (x - sact.origin.0, y - sact.origin.1);
                if let Some(s) = sact.slot(no) {
                    s.target = to;
                    s.at = s.home;
                    if s.move_ms == 0 && s.speed == 0 {
                        s.speed = 100;
                    }
                    sact.moves.push(no);
                }
            }
            "SetMoveTime" => {
                let [no, time] = self.values()?;
                if let Some(s) = self.sact().slot(no) {
                    (s.move_ms, s.speed) = (time * 10, 0);
                }
            }
            "SetMoveSpeed" | "SetMoveSpeedCount" => {
                let no = self.value()?;
                let count = if name == "SetMoveSpeed" {
                    1
                } else {
                    self.value()?
                };
                let speed = self.value()?.max(1);
                for n in (no..no + count).take(SPRITES as usize) {
                    if let Some(s) = self.sact().slot(n) {
                        (s.speed, s.move_ms) = (speed, 0);
                    }
                }
            }
            "SetSpriteAnimeTimeInterval" => {
                let [no, count, time] = self.values()?;
                self.for_sprites(no, count, |s, n| s.with(n, |s| s.interval = time * 10));
            }
            "AddZKeyHideSprite" => {
                let no = self.value()?;
                self.sact().hide.push(no);
            }
            "ClearZKeyHideSprite" => self.sact().hide.clear(),
            "SpriteFreeze" | "SpriteFreezeCount" => {
                let no = self.value()?;
                let count = if name == "SpriteFreeze" {
                    1
                } else {
                    self.value()?
                };
                let state = self.value()?;
                self.for_sprites(no, count, |s, n| {
                    s.with(n, |s| {
                        s.frozen = state;
                        if let Some(cg) = (state as usize).checked_sub(1).and_then(|i| s.cg.get(i))
                        {
                            s.shown = cg.clone();
                        }
                    })
                });
            }
            "SpriteThaw" | "SpriteThawCount" => {
                let no = self.value()?;
                let count = if name == "SpriteThaw" {
                    1
                } else {
                    self.value()?
                };
                self.for_sprites(no, count, |s, n| s.with(n, |s| s.frozen = 0));
            }
            "QuakeSpriteAdd" => {
                let no = self.value()?;
                self.sact().quake.push(no);
            }
            "QuakeSpriteReset" => self.sact().quake.clear(),
            "QuakeSprite" => {
                let [what, x, y, time] = self.values()?;
                let cancel = self.sact().version >= 110 && self.value()? != 0;
                if !self.is_skipping() {
                    self.sact_shake_sprites(what != 0, (x, y), time * 10, cancel)
                        .await?;
                }
            }

            // Questions about sprites.
            "QuerySpriteIsExist" => {
                let no = self.value()?;
                let to = self.var()?;
                let v = self.sact().exists(no);
                self.put(to, v.into());
            }
            "QuerySpriteInfo" => {
                let no = self.value()?;
                let to = self.vars::<4>()?;
                let v = match self.sact().known(no) {
                    Some(s) => {
                        let cg = |i: usize| s.cg[i].as_ref().map_or(0, |c| c.no);
                        [s.kind, cg(0), cg(1), cg(2)]
                    }
                    None => [0; 4],
                };
                to.into_iter().zip(v).for_each(|(to, v)| self.put(to, v));
            }
            "QuerySpriteShow" => {
                let no = self.value()?;
                let to = self.var()?;
                let v = self.sact().known(no).is_some_and(|s| s.visible);
                self.put(to, v.into());
            }
            "QuerySpritePos" | "QuerySpriteSize" | "QueryTextPos" => {
                let no = self.value()?;
                let [a, b] = self.vars()?;
                let v = self.sact().known(no).and_then(|s| {
                    Some(match name {
                        "QuerySpritePos" => s.home,
                        "QuerySpriteSize" => (s.w, s.h),
                        _ => {
                            let t = s.text.as_ref()?;
                            (t.x + s.home.0, t.y + s.home.1)
                        }
                    })
                });
                let (x, y) = v.unwrap_or_default();
                self.put(a, x);
                self.put(b, y);
            }

            // Pictures.
            "CG_Clear" => self.sact().store.clear(),
            "CG_Reset" => {
                let no = self.value()?;
                self.sact().store.remove(&no);
            }
            "CG_QueryType" => {
                let no = self.value()?;
                let to = self.var()?;
                let made = self.sact().store.get(&no).map(|c| c.origin);
                let v = made.unwrap_or_else(|| self.cg_linked(no).into());
                self.put(to, v.into());
            }
            "CG_QuerySize" => {
                let no = self.value()?;
                let [w, h] = self.vars()?;
                let cg = if self.sact().store.contains_key(&no) || self.cg_linked(no) {
                    self.sact_cg(no)
                } else {
                    None
                };
                let (a, b) = cg.map_or((0, 0), |c| (c.image.w, c.image.h));
                self.put(w, a);
                self.put(h, b);
            }
            "CG_QueryBpp" | "CG_ExistAlphaMap" => {
                let no = self.value()?;
                let to = self.var()?;
                let alpha = self.sact().store.get(&no).map(|c| c.alpha);
                let v = match (alpha, name) {
                    (Some(a), "CG_QueryBpp") => 24 + 8 * i32::from(a),
                    (a, "CG_ExistAlphaMap") => (a == Some(true)).into(),
                    _ => 0,
                };
                self.put(to, v);
            }
            "CG_Create" => {
                let [no, w, h, r, g, b, a] = self.values()?;
                let c = (a as u32 & 255) << 24
                    | (r as u32 & 255) << 16
                    | (g as u32 & 255) << 8
                    | b as u32 & 255;
                self.keep_cg(no, 2, Image::new(w, h, c), true);
            }
            "CG_CreateReverse" => {
                let [no, from, x, y] = self.values()?;
                if let Some(cg) = self.sact_cg(from) {
                    let mut image = cg.image.clone();
                    image.flip(image.bounds(), x != 0, y != 0);
                    self.keep_cg(no, 3, image, cg.alpha);
                }
            }
            "CG_CreateStretch" => {
                let [no, w, h, from] = self.values()?;
                if let Some(cg) = self.sact_cg(from) {
                    let mut image = Image::new(w, h, 0);
                    let all = [0., 0., cg.image.w as f32, cg.image.h as f32];
                    image.stretch(&cg.image, all, image.bounds(), |t, s| *t = s);
                    self.keep_cg(no, 4, image, cg.alpha);
                }
            }
            "CG_CreateBlend" => {
                let [no, base, x, y, over, mode] = self.values()?;
                if let (Some(base), Some(over)) = (self.sact_cg(base), self.sact_cg(over)) {
                    let mut image = base.image.clone();
                    let bounds = over.image.bounds();
                    image.zip(&over.image, bounds, x, y, |t, s| {
                        let a = if over.alpha { s >> 24 } else { *t >> 24 };
                        let alpha = if mode != 0 {
                            ((*t >> 24) + (s >> 24)).min(255)
                        } else {
                            *t >> 24
                        };
                        *t = alpha << 24 | crate::raster::mix(s, *t, a) & 0xff_ffff;
                    });
                    self.keep_cg(no, 2, image, true);
                }
            }
            "CG_CreateText" => {
                let [no, size, r, g, b, text] = self.values()?;
                let text = self.str_utf8(text);
                self.text_cg(no, size, [r, g, b], &text).await?;
            }
            "CG_CreateTextNum" => {
                let [no, size, r, g, b, width, zero, n] = self.values()?;
                self.text_cg(no, size, [r, g, b], &digits(n, width, zero != 0))
                    .await?;
            }
            "CG_Copy" => {
                let [to, from] = self.values()?;
                if let Some(cg) = self.sact_cg(from) {
                    self.keep_cg(to, 2, cg.image.clone(), cg.alpha);
                }
            }
            "CG_Cut" | "CG_PartCopy" => {
                let [to, from, x, y, w, h] = self.values()?;
                if let Some(cg) = self.sact_cg(from) {
                    let part = Rect::new(x, y, w, h);
                    if name == "CG_Cut" {
                        let mut image = Image::new(w, h, if cg.alpha { 0 } else { 0xff00_0000 });
                        image.copy(&cg.image, part, 0, 0);
                        self.keep_cg(to, 2, image, cg.alpha);
                    } else {
                        // The size stays. Everything outside becomes clear.
                        let mut image = Image::new(cg.image.w, cg.image.h, 0);
                        image.copy(&cg.image, part, x, y);
                        self.keep_cg(to, 2, image, true);
                    }
                }
            }

            // Waits.
            "WaitKeySimple" => {
                let to = self.var()?;
                self.sact_draw(true).await?;
                let key = self.sact_wait_key(None).await?;
                self.put(to, key.unwrap_or(0));
            }
            "WaitKeySimpleTimeOut" => {
                let [to, late] = self.vars()?;
                let time = self.value()?;
                let key = self.sact_wait_key(Some(time * 10)).await?;
                self.put(late, key.is_none().into());
                self.put(to, key.unwrap_or(0));
            }
            "WaitKeyMessage" => {
                let [a, b] = self.values()?;
                if self.sact().version >= 120 {
                    self.value()?;
                }
                self.sact_wait_message(a, b).await?;
            }
            "WaitKeySprite" => {
                let to = self.vars::<4>()?;
                let v = self.sact_wait_sprite(None).await?;
                to.into_iter().zip(v).for_each(|(to, v)| self.put(to, v));
            }
            "WaitKeySpriteTimeOut" => {
                let to = self.vars::<5>()?;
                let time = self.value()?;
                let v = self.sact_wait_sprite(Some(time * 10)).await?;
                to.into_iter().zip(v).for_each(|(to, v)| self.put(to, v));
            }
            "WaitMsgSkipKeyUp" => {
                while self.is_down(crate::io::vk::CTRL) {
                    self.frame().await?;
                }
            }
            "PeekKey" => {
                let code = self.value()?;
                let to = self.var()?;
                let last = std::mem::replace(&mut self.sact().last_peek, code);
                if code <= last {
                    self.held_keys();
                }
                let v = self.is_down(code as usize);
                self.put(to, v.into());
            }
            "QueryMessageSkip" => {
                let to = self.var()?;
                self.put(to, self.is_skipping().into());
            }

            // Messages.
            "RegistReplaceString" => {
                let [from, to] = self.values()?;
                if from != to {
                    let pair = (
                        self.v.text(from as usize).to_vec(),
                        self.v.text(to as usize).to_vec(),
                    );
                    self.sact().replace.push(pair);
                }
            }
            "MessageOutput" | "MessageOutputEx" => {
                let [no, size, r, g, b, mincho, speed, gap] = self.values()?;
                let version = self.sact().version;
                let align = if version >= 110 { self.value()? } else { 0 };
                let ruby = if name == "MessageOutputEx" {
                    self.values()?
                } else {
                    [0; 3]
                };
                let length = if version >= 120 {
                    Some(self.var()?)
                } else {
                    None
                };
                let empty = self.sact().text.is_empty();
                self.sact_output(
                    no,
                    size,
                    [r, g, b].map(|c| c as u8),
                    mincho == 1,
                    speed,
                    gap,
                    align,
                    ruby,
                )
                .await?;
                if let Some(to) = length.filter(|_| !empty) {
                    self.put(to, 0);
                }
            }
            "MessageNewLine" => {
                let [no, size] = self.values()?;
                if self.sact().known(no).is_some_and(|s| s.text.is_some()) {
                    self.sact_message(&[b'\n', size as u8]);
                }
            }
            "MessageClear" => {
                let no = self.value()?;
                self.sact_clear_text(no);
            }
            "MessageIsEmpty" => {
                let to = self.var()?;
                let v = self.sact().text.is_empty();
                self.put(to, v.into());
            }
            "MessagePeek" => {
                let to = self.var()?;
                let first = self.value()?;
                let lines = self.sact().peek_lines();
                self.put(to, lines.len() as i32);
                for (i, l) in lines.into_iter().enumerate() {
                    self.v.set_text(first as usize + i, l);
                }
            }
            "Log_Stop" | "Log_Start" => self.sact().logging = name == "Log_Start",

            // Answers.
            "MenuClear" => self.sact().items.iter_mut().for_each(Vec::clear),
            "MenuAdd" => {
                let [text, at] = self.values()?;
                if (1..ITEMS as i32 - 1).contains(&at) {
                    let text = self.v.text(text as usize).to_vec();
                    self.sact().items[at as usize] = text;
                }
            }
            "MenuOpen" => {
                let to = self.var()?;
                let [no, size, margin, gap, preset] = self.values()?;
                if self.sact().version >= 110 {
                    self.value()?;
                }
                let v = self.sact_menu(no, size, margin, gap, preset).await?;
                self.put(to, v);
            }
            "XMenuClear" => {
                let s = self.sact();
                s.title.clear();
                s.entries.iter_mut().for_each(|e| *e = Default::default());
            }
            "XMenuRegister" => {
                let [at, id] = self.values()?;
                let s = self.sact();
                let text = std::mem::take(&mut s.text);
                if let Some(e) = s.entries.get_mut(at as usize) {
                    *e = (id, text);
                }
            }
            "XMenuGetNum" => {
                let at = self.value()?;
                let to = self.var()?;
                let v = self.sact().entries.get(at as usize).map_or(0, |e| e.0);
                self.put(to, v);
            }
            "XMenuGetText" => {
                let [at, to] = self.values()?;
                let text = self
                    .sact()
                    .entries
                    .get(at as usize)
                    .map(|e| e.1.clone())
                    .unwrap_or_default();
                self.v.set_text(to as usize, text);
            }
            "XMenuTitleRegister" => {
                let s = self.sact();
                s.title = std::mem::take(&mut s.text);
            }
            "XMenuTitleGet" => {
                let to = self.value()?;
                let text = self.sact().title.clone();
                self.v.set_text(to as usize, text);
            }

            // Strings and numbers.
            "PushString" => {
                let no = self.value()?;
                let text = self.v.text(no as usize).to_vec();
                self.sact().stack.push(text);
            }
            "PopString" => {
                let no = self.value()?;
                if let Some(text) = self.sact().stack.pop() {
                    self.v.set_text(no as usize, text);
                }
            }
            "NumToStr" => {
                let [to, width, zero, n] = self.values()?;
                self.v.set_text(to as usize, digits(n, width, zero != 0));
            }
            "ChartPos" => {
                let to = self.var()?;
                let [a, b, low, high, n] = self.values()?;
                self.put(
                    to,
                    if low == high {
                        0
                    } else {
                        (b - a) * (n - low) / (high - low) + a
                    },
                );
            }
            "Numeral_SetCG" => {
                let [no, digit, cg] = self.values()?;
                if let Some(c) = self
                    .sact()
                    .numerals
                    .entry(no)
                    .or_default()
                    .cg
                    .get_mut(digit as usize)
                {
                    *c = cg;
                }
            }
            "Numeral_GetCG" => {
                let [no, digit] = self.values()?;
                let to = self.var()?;
                let v = self
                    .sact()
                    .numeral(no)
                    .cg
                    .get(digit as usize)
                    .copied()
                    .unwrap_or(0);
                self.put(to, v);
            }
            "Numeral_SetPos" => {
                let [no, x, y] = self.values()?;
                self.sact().numerals.entry(no).or_default().at = (x, y);
            }
            "Numeral_GetPos" => {
                let no = self.value()?;
                let [x, y] = self.vars()?;
                let at = self.sact().numeral(no).at;
                self.put(x, at.0);
                self.put(y, at.1);
            }
            "Numeral_SetSpan" => {
                let [no, span] = self.values()?;
                self.sact().numerals.entry(no).or_default().span = span;
            }
            "Numeral_GetSpan" => {
                let no = self.value()?;
                let to = self.var()?;
                let v = self.sact().numeral(no).span;
                self.put(to, v);
            }
            "ExpSp_Clear" => self
                .sact()
                .sprites
                .values_mut()
                .for_each(|s| s.explains.clear()),
            "ExpSp_Add" => {
                let [no, shown] = self.values()?;
                if let Some(s) = self.sact().slot(no) {
                    s.explains.push(shown);
                }
            }
            "ExpSp_Del" => {
                let no = self.value()?;
                self.sact().with(no, |s| s.explains.clear());
            }

            // Time.
            "TimerSet" => {
                let [no, count] = self.values()?;
                let now = self.now();
                if let Some(t) = self.sact().timers.get_mut(no as usize) {
                    *t = now.wrapping_sub(count as u64 * 10);
                }
            }
            "TimerGet" => {
                let no = self.value()?;
                let to = self.var()?;
                self.clock_checked();
                let v = self.sact_timer(no);
                self.put(to, v);
            }
            "TimerWait" => {
                let [no, count] = self.values()?;
                let ms = (i64::from(count) - i64::from(self.sact_timer(no))) * 10;
                if ms > 0 {
                    self.sact_pause(ms as i32).await?;
                }
            }
            "Wait" => {
                let time = self.value()?;
                self.sact_pause(time * 10).await?;
            }

            // Sound.
            "SoundPlay" => {
                let no = self.value()?;
                self.sact_play(no);
            }
            "SoundPrepare" => {
                let no = self.value()?;
                self.sact_prepare(no);
            }
            "SoundStop" => {
                let [no, time] = self.values()?;
                self.sact_stop(Some(no), time * 10);
            }
            "SoundStopAll" => {
                let time = self.value()?;
                self.sact_stop(None, time * 10);
            }
            "SoundWait" => {
                let no = self.value()?;
                self.sact_wait_slot(no).await?;
            }
            "SoundWaitKey" => {
                let no = self.value()?;
                let to = self.var()?;
                let v = match self.sact_find_slot(no) {
                    None => 0,
                    Some(_) if self.sact_hurry() => crate::input::RETURN,
                    Some(slot) => self.sact_wait_sound(slot).await?.unwrap_or(0),
                };
                self.put(to, v);
            }
            "SoundPrepareLR" | "SoundPlayLR" => {
                let no = self.value()?;
                if self.load_wave(REVERSED_SLOT, no) {
                    self.swap_wave(REVERSED_SLOT);
                    if name == "SoundPlayLR" {
                        self.play_wave(REVERSED_SLOT, 1);
                    }
                }
            }
            "SoundGetLinkNum" => {
                let channel = self.value()?;
                let to = self.var()?;
                let v = self.sact_linked(channel);
                self.put(to, v);
            }
            "SpriteSound" => {
                let [no, count, a, b, c] = self.values()?;
                for n in (no..no + count).take(SPRITES as usize) {
                    if let Some(s) = self.sact().slot(n) {
                        s.sounds = [a, b, c];
                    }
                }
            }
            "SpriteSoundWait" => {
                let list: Vec<i32> = self
                    .sact()
                    .sprites
                    .values()
                    .flat_map(|s| s.sounds)
                    .filter(|&n| n != 0)
                    .collect();
                for no in list {
                    self.sact_wait_slot(no).await?;
                }
            }
            "SpriteSoundOB" => self.sact().outside_sound = self.value()?,
            "MusicCheck" => {
                let no = self.value()?;
                let to = self.var()?;
                let v = usize::try_from(no - 1).is_ok_and(|n| self.files.exists(Kind::Music, n));
                self.put(to, v.into());
            }
            "MusicGetLength" => {
                let no = self.value()?;
                let to = self.var()?;
                let v = self.music_length_ticks(no);
                self.put(to, v as i32);
            }
            "MusicGetPos" => {
                let no = self.value()?;
                let to = self.var()?;
                let v = self.music_ticks(no);
                self.put(to, v as i32);
            }
            "MusicPlay" => {
                let [no, time, volume] = self.values()?;
                let repeat = self.track_repeat(no);
                self.play_track(no, repeat, volume, time * 10);
            }
            "MusicStop" => {
                let [no, time] = self.values()?;
                self.stop_number(no, time * 10);
            }
            "MusicStopAll" => {
                let time = self.value()?;
                self.stop_track(time * 10);
            }
            "MusicFade" => {
                let [no, time, volume] = self.values()?;
                if self.track_playing(no) {
                    self.set_volume(crate::io::Voice::Music, volume, time * 10, false);
                }
            }
            "MusicWait" => {
                let no = self.value()?;
                let time = if self.sact().version >= 110 {
                    self.value()?
                } else {
                    0
                };
                let end = self.now() + time as u64 * 10;
                while self.now() < end && self.track_playing(no) {
                    self.frame().await?;
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn sact_init(&mut self, dll: usize) -> R {
        self.value()?;
        let count = self
            .ain
            .modules
            .get(dll)
            .and_then(|m| m.functions.iter().find(|f| f.name == "MessageOutput"));
        let version = match count.map(|f| f.args.len()) {
            Some(8) => 100,
            Some(9) => 110,
            Some(10) => 120,
            _ => return self.fault("the SACT module has an unknown version"),
        };
        let masks = self.files.loose("SACTEFAM.KLD");
        self.dll.sact = None;
        let now = self.now();
        let sact = self.sact();
        sact.version = version;
        sact.masks = masks;
        sact.logging = version >= 120;
        sact.timers.fill(now);
        self.set_wall(0);
        self.msg.redirect = true;
        self.msg.width_mode = 2;
        self.text.antialias = true;
        Ok(())
    }
    fn usable(&self, no: i32) -> bool {
        let ok = (0..SPRITES).contains(&no);
        if !ok {
            self.warn("sprite number is out of range");
        }
        ok
    }
    fn for_sprites(
        &mut self,
        first: i32,
        count: i32,
        mut f: impl FnMut(&mut super::sprites::Sact, i32),
    ) {
        let sact = self.sact();
        let list: Vec<i32> = sact
            .sprites
            .range(first..first.saturating_add(count.max(0)))
            .map(|(&n, _)| n)
            .collect();
        for n in list {
            f(sact, n);
        }
    }
    fn create_sprite(&mut self, no: i32, cg: [i32; 3], what: i32) {
        if !self.usable(no) {
            return;
        }
        let cg = cg.map(|n| if n == 0 { None } else { self.sact_cg(n) });
        let now = self.now();
        let sact = self.sact();
        if sact.exists(no) {
            sact.delete(no);
        }
        let Some(s) = sact.slot(no) else { return };
        (s.w, s.h) = cg[0].as_ref().map_or((0, 0), |c| (c.image.w, c.image.h));
        s.shown = cg[0].clone();
        s.cg = cg;
        (s.kind, s.visible, s.blend, s.frozen) = (what, true, 255, 0);
        (s.home, s.at) = ((0, 0), (0, 0));
        s.start_clock(now);
    }
    fn set_wall(&mut self, no: i32) {
        let cg = if no == 0 { None } else { self.sact_cg(no) };
        let (w, h) = cg
            .as_ref()
            .map_or((self.gfx.width(), self.gfx.height()), |c| {
                (c.image.w, c.image.h)
            });
        if let Some(s) = self.sact().slot(0) {
            (s.kind, s.visible, s.blend, s.at, s.w, s.h) = (kind::WALL, true, 255, (0, 0), w, h);
            s.shown = cg;
        }
    }

    fn cg_linked(&self, no: i32) -> bool {
        no < PICTURES && usize::try_from(no - 1).is_ok_and(|n| self.files.linked(Kind::Graphics, n))
    }
    fn sact_cg(&mut self, no: i32) -> Option<Rc<Cg>> {
        if let Some(cg) = self.sact().store.get(&no) {
            return Some(cg.clone());
        }
        if !(1..PICTURES).contains(&no) {
            return None;
        }
        let p = self.load_picture(no as usize - 1)?;
        let cg = Rc::new(Cg {
            no,
            origin: 1,
            image: to_image(&p, false),
            alpha: p.alpha.is_some(),
        });
        self.sact().store.insert(no, cg.clone());
        Some(cg)
    }
    fn keep_cg(&mut self, no: i32, origin: u16, image: Image, alpha: bool) {
        if (0..PICTURES).contains(&no) {
            self.sact().store.insert(
                no,
                Rc::new(Cg {
                    no,
                    origin,
                    image,
                    alpha,
                }),
            );
        } else {
            self.warn("picture number is out of range");
        }
    }
    async fn text_cg(&mut self, no: i32, size: i32, color: [i32; 3], text: &str) -> R {
        if text.is_empty() {
            return Ok(());
        }
        let style = self.sact_style(false, size);
        let line = self.text_image(text, color.map(|c| c as u8), style).await?;
        let mut image = Image::new(line.w, size, 0);
        image.copy(&line, line.bounds(), 0, 0);
        self.keep_cg(no, 2, image, true);
        Ok(())
    }
    fn sact_timer(&mut self, no: i32) -> i32 {
        let now = self.now();
        self.sact()
            .timers
            .get(no as usize)
            .map_or(0, |&t| (now.wrapping_sub(t) / 10) as i32)
    }

    async fn sact_effect(&mut self, what: i32, time: i32, cancel: bool) -> R {
        if self.sact_hurry() {
            return self.sact_draw(true).await;
        }
        self.sact_draw(false).await?;
        let view = self.gfx.view;
        let kind = Transition::for_sact(what).unwrap_or_else(|| {
            self.missing(&format!("SACT.DrawEffect {what}"));
            Transition::Crossfade
        });
        let all = Rect::new(0, 0, view.w, view.h);
        let effect = Effect::new(kind, all, self.gfx.screen.clone(), self.gfx.snapshot(view));
        self.run_effect(effect, time * 10, cancel).await?;
        self.gfx.update_all();
        Ok(())
    }
    async fn sact_mask_effect(&mut self, no: i32, time: i32, cancel: bool) -> R {
        let mask = self.sact().masks.clone().and_then(|d| {
            let n = le32(&d, 0) as usize;
            let at = (0..n.min(d.len() / 16)).find(|i| le32(&d, 16 + i * 16) as i32 == no)?;
            let data = d.get(le32(&d, 16 + at * 16 + 8) as usize..)?;
            self.codecs.picture(data).ok()
        });
        let levels = mask.and_then(|p| match p.pixels {
            crate::io::Pixels::Indexed(v) => Some((v, p.width, p.height)),
            _ => None,
        });
        let (Some((levels, w, h)), false) = (levels, self.sact_hurry()) else {
            return self.sact_draw(true).await;
        };
        self.sact_draw(false).await?;
        let effect = Effect::mask(
            self.gfx.screen.clone(),
            self.gfx.snapshot(self.gfx.view),
            levels,
            w,
            h,
        );
        self.run_effect(effect, time * 10, cancel).await?;
        self.gfx.update_all();
        Ok(())
    }
}

/// Right-aligned decimal digits.
fn digits(n: i32, width: i32, zero: bool) -> String {
    let width = width.clamp(0, 200) as usize;
    if zero {
        format!("{n:0width$}")
    } else {
        format!("{n:width$}")
    }
}
