use super::*;

impl crate::portrait::Portrait {
    // The VO exit is a transform of the *existing* player. Keep the authored
    // origin in the page and in SK02, including across a panel or a cold load.
    pub(super) fn sync_voice_standing(
        &mut self,
        room: &crate::room::Room,
        animate: bool,
        speech: bool,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<()> {
        let page = room.page.as_ref().context("missing VO page")?;
        // Both message banks may have spent several updates warming up.
        // Pose and speech begin together when the prepared page is published.
        if !speech {
            self.hold_for_voice(host.presentation_time_ms());
        }
        let exit = room.voice_track.as_ref().and_then(|v| v.standing_exit());
        let shifted = exit.map(|(dx, _)| {
            let mut scene = page.scene.clone();
            scene.standing_offset[0] = scene.standing_offset[0].wrapping_add(dx);
            scene
        });
        self.sync(
            host,
            client,
            pool,
            Some(shifted.as_ref().unwrap_or(&page.scene)),
            Some(page),
            None,
            animate,
            None,
            speech,
        )?;
        if self.active().is_some() && (exit.is_some() || !speech) {
            self.set_opacity(host, client, exit.map_or(255, |(_, alpha)| alpha))?;
        }
        Ok(())
    }
}

impl Play {
    pub(super) fn prepare_room_standing(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<()> {
        let change = self
            .room
            .as_ref()
            .filter(|_| self.screen == Screen::Investigation)
            .and_then(|room| room.standing_change.as_ref());
        let pc = change.map(|change| change.pc);
        if self.room_pair_pc != pc {
            if self.room_pair_pc.is_some() {
                self.previous_portrait
                    .sync(host, client, pool, None, None, None, false, None, false)?;
                self.previous_portrait.set_player_gain(128);
                self.portrait.set_player_gain(128);
                if self.portrait.active().is_some() {
                    self.portrait.set_composition(host, client, 1, 255)?;
                }
            }
            if let Some(change) = change
                && self.portrait.active().is_some()
                && self.portrait.active() == change.source.portrait.as_deref()
            {
                std::mem::swap(&mut self.previous_portrait, &mut self.portrait);
            }
            self.room_pair_pc = pc;
        }
        if let Some(change) = change {
            self.previous_portrait
                .set_player_gain(change.channel(128, 255));
            self.portrait.set_player_gain(change.channel(255, 128));
            self.previous_portrait.sync(
                host,
                client,
                pool,
                Some(&change.source),
                None,
                None,
                self.settings.stand_animation,
                None,
                false,
            )?;
            if self.previous_portrait.active().is_some() {
                self.previous_portrait
                    .set_composition(host, client, 1, change.channel(255, 0))?;
            }
        }
        Ok(())
    }

    pub(super) fn present_room_standing(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
        skip: bool,
    ) -> Result<bool> {
        let Some(room) = self.room.as_mut().filter(|_| self.room_pair_pc.is_some()) else {
            return Ok(true);
        };
        let change = room
            .standing_change
            .as_mut()
            .context("missing scheduled standing change")?;
        let incoming = self.portrait.active();
        if incoming.is_some() {
            self.portrait
                .set_composition(host, client, 2, change.channel(0, 255))?;
        }
        if incoming.is_none()
            || self.previous_portrait.active() != change.source.portrait.as_deref()
        {
            return Ok(false);
        }
        if change.step == change.steps {
            self.previous_portrait
                .sync(host, client, pool, None, None, None, false, None, false)?;
            self.previous_portrait.set_player_gain(128);
            self.portrait.set_composition(host, client, 1, 255)?;
            room.standing_change = None;
            self.room_pair_pc = None;
        } else {
            change.step = if skip { change.steps } else { change.step + 1 };
        }
        Ok(true)
    }
}
