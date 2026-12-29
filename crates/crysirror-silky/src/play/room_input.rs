use super::*;
use crate::room::Wait;

pub(crate) fn polled_button_down(key: u16, down: u64) -> Result<bool> {
    let mask = match key {
        0x100 => buttons::ENTER | buttons::MOUSE_LEFT,
        0x101 => buttons::ESCAPE | buttons::DELETE | buttons::MOUSE_RIGHT,
        0x102 => buttons::SHIFT,
        0x103 => buttons::CTRL,
        _ => anyhow::bail!("unsupported Silky input query {key:#x}"),
    };
    Ok(down & mask != 0)
}

fn staff_cancel(input: InputFrame) -> Result<bool> {
    // CStaff dispatches Esc, Delete and right-click to 0x4909e0. Its
    // middle-click slot is a no-op. The fourth scan code 0x52 maps to
    // VK_NUMPAD0 (0x4c5c73), not Insert. The host aliases both zero keys,
    // so do not let the main-row zero interrupt the credits.
    polled_button_down(0x101, input.buttons_pressed)
}

impl Play {
    pub(crate) fn room_line_read(&self) -> bool {
        self.room.as_ref().is_some_and(|room| {
            room.current_line_read() || room.message_key()
                .is_some_and(|(name, label)| self.scenario_reads.contains(name, label))
        })
    }

    pub(crate) fn room_panel(&self, id: u32) -> Option<Screen> {
        match id {
            0xf02 | 0xf03 if self.title_notebook.is_some() => None,
            0xf00 | 0xf01 => Some(Screen::Settings),
            0xf02 if self.log_len() != 0 => Some(Screen::Backlog),
            0xf03 => Some(Screen::Save),
            0xf04 if self.has_save() => Some(Screen::Load),
            0xf05
                if self
                    .room
                    .as_ref()
                    .is_some_and(|room| room.notebook_acquired()) =>
            {
                Some(Screen::Notebook)
            }
            _ => None,
        }
    }

    fn switch_room_panel(&mut self, id: u32, now: u64) {
        let Some(screen) = self.room_panel(id) else {
            return;
        };
        if self.screen == Screen::Investigation {
            self.parent = self.screen;
        } else if self.title_notebook.is_some() {
            self.parent = Screen::Notebook;
        }
        match screen {
            Screen::Backlog => self.log_end = self.log_len(),
            Screen::Settings => self.sound_tab = id == 0xf01,
            Screen::Notebook => self.notebook = Default::default(),
            _ => {}
        }
        self.goto(screen, now);
    }

    pub(super) fn open_notebook(&mut self, now: u64) {
        self.switch_room_panel(0xf05, now);
    }

    pub(super) fn notebook_input(
        &mut self,
        title: &Title,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
        input: InputFrame,
        now: u64,
    ) -> Result<()> {
        let hit = title
            .room_maps
            .notebook_controls
            .iter()
            .find(|a| a.hit(input.pointer_x, input.pointer_y))
            .map(|a| a.id);
        self.dirty |= self.notebook.hover != hit;
        self.notebook.hover = hit;
        let pressed = input.buttons_pressed;
        let click = pressed & buttons::MOUSE_LEFT != 0;
        self.notebook_audio(host, client, hit, pressed)?;
        if pressed & (buttons::ESCAPE | buttons::MOUSE_RIGHT) != 0 || click && hit == Some(0x200) {
            if self.title_notebook.is_some() {
                self.goto(Screen::Bonus, now);
            } else {
                self.back(now);
            }
            return Ok(());
        }
        if click && let Some(id @ 0xf00..=0xf04) = hit {
            self.switch_room_panel(id, now);
            return Ok(());
        }
        let wheel = pressed & (buttons::WHEEL_DOWN | buttons::WHEEL_UP);
        let down = wheel == buttons::WHEEL_DOWN;
        if click && let Some(row @ 0..14) = hit {
            if let Some(vars) = &mut self.title_notebook {
                let index = self.notebook.first + row as usize;
                self.notebook.select_title(vars, row as usize)?;
                if let Some(read) = self.progress.read(vars, index) {
                    self.persist_progress(host, client, pool, vec![read])?;
                }
            } else {
                self.notebook.select(
                    self.room.as_mut().context("missing notebook state")?,
                    row as usize,
                )?;
            }
        } else if click && matches!(hit, Some(0x300 | 0x301)) || wheel != 0 && input.pointer_x < 336
        {
            self.notebook
                .list_scroll(if click { hit == Some(0x301) } else { down });
        } else if click && matches!(hit, Some(0x100 | 0x101)) || wheel != 0 {
            let down = if click { hit == Some(0x101) } else { down };
            let scroll = self.notebook.scroll;
            self.notebook.body_scroll(if down {
                scroll.saturating_add(10)
            } else {
                scroll.saturating_sub(10)
            });
        } else if hit == Some(0x102) && input.buttons_down & buttons::MOUSE_LEFT != 0 {
            self.notebook.track_scroll(input.pointer_y);
        } else {
            return Ok(());
        }
        self.dirty = true;
        Ok(())
    }

    pub(super) fn room_input(
        &mut self,
        title: &Title,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
        input: InputFrame,
        now: u64,
    ) -> Result<()> {
        if self.action_skip_input(title, host, client, pool, input, now)? {
            return Ok(());
        }
        // Opening the player starts playback immediately. A cover can be
        // moving before the script reaches 23/3, which alone polls skip.
        if self.movie_surface.is_some()
            && self.room.as_ref().is_some_and(|r| matches!(r.wait, Wait::Cover { .. }))
        {
            self.movie_phase(host, client)?;
        }
        if let Some(room) = &mut self.room {
            room.wheel_motion(
                input.buttons_pressed & buttons::WHEEL_UP != 0,
                input.buttons_pressed & buttons::WHEEL_DOWN != 0,
            );
        }
        let Some(room) = self.room.as_ref() else {
            return Ok(());
        };
        if let Wait::ReturnTitle(article) = room.wait {
            return self.commit_ending(host, client, pool, article);
        }
        if room.wait == Wait::TextEffect {
            let read = self.room_line_read();
            let fast_forward = self.forward == Forward::All
                || self.forward == Forward::Read && read
                || input.buttons_down & buttons::CTRL != 0 && (!self.settings.read_only_skip || read);
            let room = self.room.as_mut().unwrap();
            if fast_forward {
                room.text_effect.finish();
                self.dirty = true;
            } else {
                self.dirty |= room.text_effect.update(host, client, now)?;
            }
            if room.text_effect.finished() {
                room.reply(&title.opening.script, &title.library, None)?;
                self.room_presentation(host, client, pool, now)?;
            }
            return Ok(());
        }
        if room.wait == Wait::Staff {
            let cancel = staff_cancel(input)?;
            let room = self.room.as_mut().unwrap();
            let (changed, result) = room.advance_staff(now.saturating_sub(self.entered), cancel)?;
            self.dirty |= changed;
            if let Some(result) = result {
                room.reply(&title.opening.script, &title.library, Some(result))?;
                self.room_presentation(host, client, pool, now)?;
            }
            return Ok(());
        }
        if let Wait::MovieOpen(path) = &room.wait {
            let storage = host.storage(client)?;
            let path = path.clone();
            self.io = Some(pool.spawn(move |cancel| {
                cancel.check()?;
                Ok(Completion::RoomMovie(super::room_movie::open(storage.as_ref(), &path)?))
            })?);
            return Ok(());
        }
        if room.wait == Wait::MovieWait {
            if let Some(answer) = self.movie_result(host, client, input)? {
                self.room.as_mut().unwrap().reply(&title.opening.script, &title.library, Some(answer))?;
                self.room_presentation(host, client, pool, now)?;
            }
            return Ok(());
        }
        // The script may join 23/2 even if the movie setting bypassed
        // 23/0. The native close tolerates an empty slot (0x4b69ab).
        if room.wait == Wait::MovieClose && self.movie_surface.is_some() {
            host.media_request(client, crysirror_core::service::MediaRequest::Remove { id: super::room_movie::ID })?;
            self.movie_surface = None;
            self.movie_visible = false;
        }
        if let Wait::LoadModule(path) = &room.wait {
            let storage = host.storage(client)?;
            let path = path.clone();
            let location = format!(
                "room transfer at {:#x}, label {:?}",
                room.wait_pc(),
                room.label()
            );
            self.io = Some(pool.spawn(move |cancel| {
                cancel.check()?;
                let module = if path == crate::profile::TITLE_SCRIPT {
                    crate::profile::read(storage.as_ref(), &path, 1 << 20)
                        .and_then(crate::profile::title_module)
                } else {
                    crate::profile::scenarios::load(storage.as_ref(), &path)
                };
                Ok(Completion::RoomModule(module.with_context(|| location)?))
            })?);
            return Ok(());
        }
        if let Wait::LoadVoice(member) = &room.wait {
            let storage = host.storage(client)?;
            let member = member.clone();
            let location = format!("room VO at {:#x}, label {:?}", room.wait_pc(), room.label());
            self.io = Some(pool.spawn(move |cancel| {
                cancel.check()?;
                Ok(Completion::RoomVoice(
                    crate::room::VoiceTrack::load(storage.as_ref(), member)
                        .with_context(|| location)?,
                ))
            })?);
            return Ok(());
        }
        let skip = self.forward == Forward::All
            || input.buttons_down & buttons::CTRL != 0 && !self.settings.read_only_skip;
        if let Wait::ConfirmDelay { held } = room.wait {
            let confirm = input.buttons_down & (buttons::ENTER | buttons::MOUSE_LEFT) != 0;
            if !skip && input.buttons_down & buttons::SHIFT == 0 {
                if confirm {
                    self.room.as_mut().unwrap().wait = Wait::ConfirmDelay { held: true };
                    return Ok(());
                }
                if !held { return Ok(()); }
            }
            self.room.as_mut().unwrap().reply(&title.opening.script, &title.library, None)?;
            return self.room_presentation(host, client, pool, now);
        }
        if room.wait == Wait::ClearStandingCache {
            self.portrait.clear_idle(host, client)?;
            self.previous_portrait.clear_idle(host, client)?;
            self.room.as_mut().unwrap().reply(&title.opening.script, &title.library, None)?;
            return self.room_presentation(host, client, pool, now);
        }
        if matches!(room.wait, Wait::CgLoad | Wait::CgTransition) {
            if !self.room_cg.ready(&room.cg, self.settings.cg_animation) { return Ok(()); }
            let room = self.room.as_mut().unwrap();
            if let Some(ramp) = &mut room.cg.ramp && ramp.step < ramp.steps {
                ramp.advance_at(&mut self.effect_clock, host.presentation_time_ms(), skip || !self.settings.cg_animation);
                return Ok(());
            }
            room.reply(&title.opening.script, &title.library, None)?;
            return self.room_presentation(host, client, pool, now);
        }
        if let Wait::LoadCutInSurface(path) | Wait::PrepareCutInLayer(path) = &room.wait {
            let storage = host.storage(client)?;
            let images = host.image_metadata(client)?;
            let path = path.clone();
            self.io = Some(pool.spawn(move |cancel| {
                cancel.check()?;
                let size = images.size(&path).with_context(|| format!("reading cut-in surface {path}"))?;
                ensure!(size == crate::profile::CANVAS, "unexpected cut-in surface dimensions {size:?}");
                cancel.check()?;
                let bounds = crate::profile::cut_in_bounds(storage.as_ref(), &path)?;
                Ok(Completion::RoomCutInReady(path, bounds))
            })?);
            return Ok(());
        }
        if matches!(room.wait, Wait::Evidence(_)) && room.evidence_fade.active() {
            let room = self.room.as_mut().unwrap();
            let before = room.evidence_fade.opacity();
            let answer = room.evidence_fade.advance(
                &mut self.effect_clock,
                host.presentation_time_ms(),
                skip,
            );
            self.dirty |= before != room.evidence_fade.opacity();
            if let Some(id) = answer {
                room.reply(&title.opening.script, &title.library, Some(id))?;
                self.room_presentation(host, client, pool, now)?;
            }
            return Ok(());
        }
        if let Wait::EvidenceCards(mut cards) = room.wait {
            let room = self.room.as_mut().unwrap();
            if !cards.finished() {
                cards.advance(skip);
                room.wait = Wait::EvidenceCards(cards);
                self.dirty = true;
                return Ok(());
            }
            room.reply(&title.opening.script, &title.library, None)?;
            return self.room_presentation(host, client, pool, now);
        }
        if let Wait::CutIn { entering, step } = room.wait {
            if step < 8 {
                self.room.as_mut().unwrap().wait = Wait::CutIn { entering, step: if skip { 8 } else { step + 1 } };
                self.dirty = true;
                return Ok(());
            }
            self.room.as_mut().unwrap().reply(&title.opening.script, &title.library, None)?;
            return self.room_presentation(host, client, pool, now);
        }
        if matches!(room.wait, Wait::MessageFaceLoad | Wait::MessageFaceFade { .. }) {
            let face = room.message_face.as_ref().context("message portrait wait without a model")?;
            if !self.message_faces.ready(face) { return Ok(()); }
            if let Wait::MessageFaceFade { show, step, steps } = room.wait {
                if show && !self.message_faces.presented(face) { return Ok(()); }
                if step < steps {
                    self.room.as_mut().unwrap().wait = Wait::MessageFaceFade {
                        show, step: if skip { steps } else { step + 1 }, steps,
                    };
                    return Ok(());
                }
            }
            self.room.as_mut().unwrap().reply(&title.opening.script, &title.library, None)?;
            return self.room_presentation(host, client, pool, now);
        }
        if room.wait == Wait::DismissNotices {
            self.room_notices.clear();
        }
        if room.wait == Wait::ShowNotices {
            self.room_notices
                .extend(crate::room::notebook::present_notices(&room.notices, now));
        }
        if room.wait == Wait::NotebookHint {
            let step = (now.saturating_sub(self.entered) / 400).min(5) as u8;
            self.dirty |= step != self.notebook_hint_step;
            self.notebook_hint_step = step;
            if step < 5 && !skip {
                return Ok(());
            }
        }
        for (slot, loaded) in self.room_rules.iter().enumerate() {
            let Some((rule, incoming)) = room.requested_rule(slot) else { continue; };
            if loaded.as_ref().is_some_and(|(mask, _)| *mask != rule) {
                self.dirty = true;
                return Ok(());
            }
            if loaded.is_none() {
                let storage = host.storage(client)?;
                let incoming = incoming.to_owned();
                let allow_alpha = matches!(room.wait, Wait::RuleFlash { .. } | Wait::DisplayFlash(_));
                self.io = Some(pool.spawn(move |cancel| {
                    cancel.check()?;
                    Ok(Completion::RoomRule(
                        slot,
                        rule,
                        crate::room::read_rule(storage.as_ref(), client, rule, &incoming, allow_alpha)?,
                    ))
                })?);
                return Ok(());
            }
        }
        if let Wait::PresentationFade { step, steps } = room.wait {
            let room = self.room.as_mut().unwrap();
            if step < steps {
                let next = self.effect_clock.advance(host.presentation_time_ms(), step, steps, skip);
                room.wait = Wait::PresentationFade { step: next, steps };
                self.dirty |= next != step;
                return Ok(());
            }
            room.reply(&title.opening.script, &title.library, None)?;
            return self.room_presentation(host, client, pool, now);
        }
        if let Wait::DisplayFlash(flash) = room.wait {
            let room = self.room.as_mut().unwrap();
            if !flash.finished() {
                let cancel = skip || input.buttons_down & buttons::SHIFT != 0;
                self.dirty |= room.advance_flash(&mut self.effect_clock, host.presentation_time_ms(), self.settings.effects, cancel)?;
                return Ok(());
            }
            room.reply(&title.opening.script, &title.library, None)?;
            return self.room_presentation(host, client, pool, now);
        }
        if let Wait::RuleFlash { step } = room.wait {
            if step < 11 {
                let next = self.effect_clock.advance(host.presentation_time_ms(), u32::from(step), 11, false) as u8;
                self.room.as_mut().unwrap().wait = Wait::RuleFlash { step: next };
                self.dirty |= next != step;
            } else {
                self.room.as_mut().unwrap().reply(&title.opening.script, &title.library, None)?;
                self.room_presentation(host, client, pool, now)?;
            }
            return Ok(());
        }
        if let Wait::LightExit { step } = room.wait {
            if step == 48 {
                self.room.as_mut().unwrap().reply(&title.opening.script, &title.library, None)?;
                return self.room_presentation(host, client, pool, now);
            }
            if step == 0 {
                self.sound.room_effect(host, client, 0, "silky/effect/SEG_025A.WAV")?;
            }
            let cancel = skip || input.buttons_down & buttons::SHIFT != 0;
            let stride = match self.settings.effects { 1 => 2, 2 => 48, _ => 1 };
            let next = self.effect_clock.advance(host.presentation_time_ms(), u32::from(step) / stride, 48 / stride, cancel);
            self.room.as_mut().unwrap().wait = Wait::LightExit { step: (next * stride) as u8 };
            self.dirty |= next * stride != u32::from(step);
            return Ok(());
        }
        if let Wait::ZoomFlash { step } = room.wait {
            if step == 8 {
                self.room.as_mut().unwrap().reply(&title.opening.script, &title.library, None)?;
                return self.room_presentation(host, client, pool, now);
            }
            let next = self.effect_clock.advance(host.presentation_time_ms(), u32::from(step), 8, false) as u8;
            self.room.as_mut().unwrap().wait = Wait::ZoomFlash { step: next };
            self.dirty |= next != step;
            return Ok(());
        }
        if let Wait::RevealStrip { frames, step, hold_ms, .. } = room.wait {
            let pressed = input.buttons_pressed & (buttons::MOUSE_LEFT | buttons::ENTER | buttons::SPACE) != 0;
            let frames = match self.settings.effects { 1 => (frames / 2).max(1), 2 => 1, _ => frames };
            if let Wait::RevealStrip { step: progress, frames: duration, .. } = &mut self.room.as_mut().unwrap().wait {
                // Apply the display-effect speed only on entry.
                if step == 0 { *duration = frames; }
                if *progress < *duration {
                    // Keep the script's post-reveal hold distinct from the
                    // 60 Hz mask updates, including on high-refresh displays.
                    let next = self.effect_clock.advance(host.presentation_time_ms(), *progress, *duration, skip || pressed);
                    self.dirty |= next != *progress;
                    *progress = next;
                    if next == *duration { self.entered = now; }
                    return Ok(());
                }
            }
            if !skip && !pressed && now.saturating_sub(self.entered) <= u64::from(hold_ms) { return Ok(()); }
            self.room.as_mut().unwrap().reply(&title.opening.script, &title.library, None)?;
            return self.room_presentation(host, client, pool, now);
        }
        if room.wait == Wait::Surface {
            let (_, tween) = room.surface_tween().context("missing surface transition")?;
            if !tween.done() {
                self.room.as_mut().unwrap().advance_surface(skip)?;
                self.dirty = true;
                return Ok(());
            }
            self.room
                .as_mut()
                .unwrap()
                .reply(&title.opening.script, &title.library, None)?;
            return self.room_presentation(host, client, pool, now);
        }
        match &room.wait {
            Wait::PlayVoice(path) => {
                self.sound.voice(host, client, Some(path), &self.settings)?;
            }
            Wait::StopVoice { lane, fade_steps } => {
                self.sound.stop_room_voice(host, client, *lane, fade_steps.unwrap_or(0))?;
            }
            Wait::PlayEffect { lane, path } => self.sound.room_effect(host, client, *lane, path)?,
            Wait::StopEffect { lane, fade_steps } => {
                self.sound
                    .stop_room_effect(host, client, *lane, fade_steps.unwrap_or(0))?
            }
            _ => {}
        }
        match room.wait {
            Wait::Cover { step, steps, .. } if step < steps => {
                let Wait::Cover { step, .. } = &mut self.room.as_mut().unwrap().wait else {
                    unreachable!()
                };
                let next = self.effect_clock.advance(host.presentation_time_ms(), *step, steps, skip);
                self.dirty |= next != *step;
                *step = next;
                return Ok(());
            }
            Wait::Delay(ms) if !skip && now.saturating_sub(self.entered) < u64::from(ms) => {
                return Ok(());
            }
            // Native 0x43173d holds each position for 28 ms, including (0,0).
            Wait::ScreenShift { .. } if !skip && now.saturating_sub(self.entered) < 28 => {
                return Ok(());
            }
            Wait::Cover { .. }
            | Wait::Delay(_)
            | Wait::ScreenShift { .. }
            | Wait::PlayEffect { .. }
            | Wait::PlayVoice(_) | Wait::StopVoice { .. } | Wait::VoicePlaying | Wait::EffectPlaying(_) | Wait::PollInput(_)
            | Wait::StopEffect { .. }
            | Wait::DismissNotices
            | Wait::MovieClose | Wait::MovieSetting
            | Wait::SkipActive
            | Wait::NoticesActive
            | Wait::ShowNotices
            | Wait::NotebookHint
            | Wait::AutoRead | Wait::CgAnimation => {
                let answer = match room.wait {
                    Wait::VoicePlaying => Some(i32::from(self.sound.voice_busy(host, client)?)),
                    Wait::EffectPlaying(lane) => Some(i32::from(
                        self.sound.room_effect_busy(host, client, lane)?,
                    )),
                    Wait::PollInput(key) => {
                        Some(i32::from(polled_button_down(key, input.buttons_down)?))
                    }
                    Wait::SkipActive => Some(i32::from(matches!(self.forward, Forward::Read | Forward::All))),
                    Wait::AutoRead => Some(i32::from(self.settings.auto)),
                    Wait::CgAnimation => Some(i32::from(self.settings.cg_animation)),
                    Wait::MovieSetting => Some(i32::from(self.settings.movies)),
                    Wait::NoticesActive => Some(i32::from(!self.room_notices.is_empty())),
                    _ => None,
                };
                self.room
                    .as_mut()
                    .unwrap()
                    .reply(&title.opening.script, &title.library, answer)?;
                return self.room_presentation(host, client, pool, now);
            }
            _ => {}
        }
        let click = input.buttons_pressed & buttons::MOUSE_LEFT != 0;
        let (x, y) = (input.pointer_x, input.pointer_y);
        let action_menu = matches!(room.wait, Wait::Action(_) | Wait::Evidence(_) | Wait::Hotspot { .. } | Wait::Navigation { .. } | Wait::Choice { topics: true, .. });
        let command = if click && action_menu {
            title
                .room_maps
                .controls(&room.wait)
                .iter()
                .find(|area| area.hit(x, y))
                .map(|area| area.id)
        } else {
            None
        };
        if !matches!(room.wait, Wait::Frame)
            && (input.buttons_pressed & buttons::F6 != 0 || command == Some(0xf03))
        {
            self.menu(Screen::Save, now);
            return Ok(());
        }
        if (input.buttons_pressed & buttons::F8 != 0 || command == Some(0xf04)) && self.has_save() {
            self.menu(Screen::Load, now);
            return Ok(());
        }
        if let Some(id @ 0xf00..=0xf07) = command {
            if self.room_footer_enabled(id) {
                match id {
                    0xf05 => {
                        self.sound.quick_effect(host, client, false)?;
                        self.save_quick(host, client, pool)?;
                    }
                    0xf06 => {
                        self.sound.quick_effect(host, client, true)?;
                        self.load_quick(0, now, host, client, pool)?;
                    }
                    0xf07 => self.open_notebook(now),
                    _ => self.switch_room_panel(id, now),
                }
            }
            return Ok(());
        }
        if input.buttons_pressed & buttons::F2 != 0 {
            self.switch_room_panel(0xf00, now);
            return Ok(());
        }
        let answer = match &room.wait {
            Wait::Frame | Wait::InputFrame => None,
            Wait::Message => {
                if !self.room_message_input(title, host, client, pool, input, now)? {
                    return Ok(());
                }
                let (name, label) = self.room.as_ref().and_then(crate::room::Room::message_key)
                    .context("missing story read position")?;
                if !self.scenario_reads.contains(name, label) {
                    let name = name.to_owned();
                    let storage = host.storage(client)?;
                    self.io = Some(pool.spawn(move |cancel| {
                        cancel.check()?;
                        ScenarioReads::store(storage.as_ref(), &name, label)?;
                        Ok(Completion::ScenarioLineRead(name, label))
                    })?);
                    return Ok(());
                }
                None
            }
            wait => {
                let hit = title.room_maps.at(wait, x, y);
                if room.hover != hit {
                    self.room.as_mut().unwrap().hover = hit;
                    self.dirty = true;
                }
                if matches!(self.room.as_ref().unwrap().wait, Wait::Hotspot { .. } | Wait::Navigation { cancel: true, .. } | Wait::Choice { topics: true, .. })
                    && input.buttons_pressed & (buttons::ESCAPE | buttons::MOUSE_RIGHT) != 0
                {
                    Some(100)
                } else if matches!(self.room.as_ref().unwrap().wait, Wait::Navigation { .. } | Wait::Evidence(_)) {
                    let room = self.room.as_mut().unwrap();
                    let was_pressed = room.pressed_door;
                    let answer = room.navigation_click(hit, click, input.buttons_down & buttons::MOUSE_LEFT != 0);
                    self.dirty |= room.pressed_door != was_pressed;
                    if matches!(room.wait, Wait::Evidence(_)) && let Some(id) = answer {
                        room.evidence_fade.dismiss(id);
                        room.hover = None;
                        self.dirty = true;
                        return Ok(());
                    }
                    if answer.is_none() { return Ok(()); }
                    answer
                } else if click && hit.is_some() {
                    hit
                } else {
                    return Ok(());
                }
            }
        };
        let room = self.room.as_mut().unwrap();
        room.reply(&title.opening.script, &title.library, answer)?;
        self.room_presentation(host, client, pool, now)
    }

    pub(super) fn room_presentation(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
        now: u64,
    ) -> Result<()> {
        let room = self.room.as_mut().context("missing room presentation")?;
        self.entered = now;
        self.next_skip = now.saturating_add(220 - 2 * u64::from(self.settings.skip_speed));
        self.message_press_pending = false;
        self.voice_repeat = false;
        self.hover = None;
        self.visible = 0;
        if room.wait == Wait::Message && let Some(page) = &mut room.page {
            if let Some(path) = page.lip_curve.take() {
                let storage = host.storage(client)?;
                self.io = Some(pool.spawn(move |cancel| {
                    cancel.check()?;
                    let bytes = crate::profile::read(storage.as_ref(), &path, 128 << 10)?;
                    Ok(Completion::RoomMouth(crate::story::parse_mouth_curve(
                        &bytes,
                    )?))
                })?);
            } else {
                self.new_speech = Some(SpeechStart::Normal);
            }
        }
        self.dirty = true;
        Ok(())
    }

    // A linked portrait can start on a page the reader is already seeing.
    // Input runs before its first draw. Keep a tap until publication, using
    // the normal mouse-up gate, but consume a text-reveal edge immediately.
    fn defer_handoff_press(&mut self, total: usize, enter: bool, click: bool) {
        if enter || click {
            if self.visible < total {
                self.visible = total;
                self.dirty = true;
            } else {
                self.message_press_pending = true;
            }
        }
    }

    fn room_message_input(
        &mut self,
        title: &Title,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
        input: InputFrame,
        now: u64,
    ) -> Result<bool> {
        let click = input.buttons_pressed & buttons::MOUSE_LEFT != 0;
        let enter = input.buttons_pressed & (buttons::ENTER | buttons::SPACE) != 0;
        let right = input.buttons_pressed & buttons::MOUSE_RIGHT != 0;
        let (x, y) = (input.pointer_x, input.pointer_y);
        if right || self.message_hidden && (click || enter) || click && ui::hide_message_at(x, y) {
            self.message_hidden = !self.message_hidden;
            self.message_press_pending = false;
            self.forward = Forward::Manual;
            self.dirty = true;
            return Ok(false);
        }
        if self.message_hidden {
            return Ok(false);
        }
        if input.buttons_pressed & buttons::WHEEL_UP != 0 && self.log_len() > 0 {
            self.switch_room_panel(0xf02, now);
            return Ok(false);
        }
        let hover = ui::button_at(x, y, self.collapsed);
        if hover != self.hover {
            self.hover = hover;
            self.dirty = true;
        }
        if click && let Some(button) = hover {
            if button.enabled(self, title) {
                self.toolbar(button, title, host, client, pool, now)?;
            }
            return Ok(false);
        }
        let room = self.room.as_ref().context("missing room")?;
        let page = room.page.as_ref().context("message wait without a page")?;
        let total = page.text.chars().count();
        if room.message_face.as_ref().is_some_and(|face| face.visible && !self.message_faces.presented(face)) {
            if room.voice_track.as_ref().is_some_and(|track| {
                track.transfers_speech() && track.message_alpha().is_some()
            }) {
                self.defer_handoff_press(total, enter, click);
            }
            return Ok(false);
        }
        let elapsed = now.saturating_sub(self.entered);
        let visible = self.message_clock.reveal(&self.settings, &page.text, self.visible, now);
        if visible > self.visible {
            self.visible = visible;
            self.dirty = true;
        }
        let ctrl = input.buttons_down & buttons::CTRL != 0;
        let read = self.room_line_read();
        if ctrl && (!self.settings.read_only_skip || read)
            || self.forward == Forward::All
            || self.forward == Forward::Read && read
        {
            return Ok(now >= self.next_skip);
        }
        if self.forward == Forward::Auto && self.new_speech.is_none()
            && self.message_clock.advance(self.entered, now, self.settings.auto_message_ready(
                &page.text, elapsed, self.visible == total, self.sound.page_voice_busy(host, client, page)?,
            ))
        {
            return Ok(true);
        }
        Ok(self.message_acknowledged(
            total,
            enter,
            click,
            input.buttons_down & buttons::MOUSE_LEFT != 0,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_publication_preserves_one_press_without_reusing_a_reveal() {
        for (enter, click) in [(true, false), (false, true)] {
            let mut play = Play::default();
            play.defer_handoff_press(5, enter, click);
            assert_eq!(play.visible, 5);
            assert!(!play.message_acknowledged(5, false, false, false));
            play.defer_handoff_press(5, false, false);
            assert!(!play.message_acknowledged(5, false, false, false));
            play.defer_handoff_press(5, enter, click);
            if click {
                assert!(!play.message_acknowledged(5, false, false, true));
            }
            assert!(play.message_acknowledged(5, false, false, false));
            play.goto(Screen::Settings, 100);
            assert!(!play.message_acknowledged(5, false, false, false));
        }
    }

    #[test]
    fn staff_only_cancels_on_supported_cancel_edges() -> Result<()> {
        for key in [buttons::ESCAPE, buttons::DELETE, buttons::MOUSE_RIGHT] {
            assert!(staff_cancel(InputFrame { buttons_pressed: key, ..Default::default() })?);
            assert!(!staff_cancel(InputFrame { buttons_down: key, ..Default::default() })?);
        }
        for key in [
            buttons::INSERT, buttons::MOUSE_MIDDLE, buttons::KEY_0,
            buttons::ENTER, buttons::MOUSE_LEFT, buttons::CTRL, buttons::SPACE, buttons::SHIFT,
        ] {
            assert!(!staff_cancel(InputFrame { buttons_pressed: key, ..Default::default() })?);
        }
        Ok(())
    }

    #[test]
    fn sound_wait_cancel_checks_escape_delete_and_secondary_mouse() -> Result<()> {
        for button in [buttons::ESCAPE, buttons::DELETE, buttons::MOUSE_RIGHT] {
            assert!(polled_button_down(0x101, button)?);
        }
        assert!(!polled_button_down(0x101, buttons::ENTER | buttons::MOUSE_LEFT)?);
        assert!(!polled_button_down(0x101, 0)?);
        Ok(())
    }

    #[test]
    fn reading_panels_retain_only_their_own_investigation_clock() {
        for panel in [Screen::Settings, Screen::Notebook, Screen::Backlog, Screen::Save, Screen::Load] {
            assert!(panel.runs_investigation_events(Screen::Investigation));
            assert!(!panel.runs_investigation_events(Screen::Story));
        }
        assert!(!Screen::Title.runs_investigation_events(Screen::Investigation));
        assert!(Screen::Investigation.runs_investigation_events(Screen::Title));
    }

    #[test]
    fn investigation_panels_return_to_the_running_interpreter() {
        let mut play = Play::default();
        play.screen = Screen::Investigation;
        play.history.push(4);
        play.switch_room_panel(0xf01, 10);
        assert_eq!(play.screen, Screen::Settings);
        assert!(play.sound_tab);
        play.back(11);
        assert_eq!(play.screen, Screen::Investigation);
        play.menu(Screen::Notebook, 12);
        play.switch_room_panel(0xf03, 13);
        assert_eq!(play.screen, Screen::Save);
        play.back(14);
        assert_eq!(play.screen, Screen::Investigation);
        play.switch_room_panel(0xf02, 15);
        assert_eq!(play.log_end, 1);
        play.back(16);
        assert_eq!(play.screen, Screen::Investigation);
        play.switch_room_panel(0xf05, 17);
        assert_eq!(play.screen, Screen::Investigation);
    }
}
