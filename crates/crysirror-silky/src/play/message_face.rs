use super::*;
use crate::portrait::Portrait;
use crate::room::{MessageFace, Room, Wait};

struct Pair {
    banks: [Portrait; 2],
    generation: Option<u64>,
    staged: Option<[String; 2]>,
    drawn: Option<(usize, bool, u8)>,
}

impl Pair {
    fn new(base: u8) -> Self {
        Self {
            banks: [
                Portrait::message_plane(base),
                Portrait::message_plane(base + 1),
            ],
            generation: None,
            staged: None,
            drawn: None,
        }
    }

    fn clear(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if self.generation.is_some() || self.staged.is_some() {
            for bank in &mut self.banks {
                bank.release(host, client)?;
            }
            self.generation = None;
            self.staged = None;
        }
        self.drawn = None;
        Ok(())
    }

    fn bind(
        &mut self,
        face: &MessageFace,
        host: &mut dyn HostServices,
        client: ClientId,
    ) -> Result<()> {
        if self.generation != Some(face.generation) {
            if self.staged.as_ref() == Some(face.models.banks()) {
                self.staged = None;
            } else {
                self.clear(host, client)?;
            }
            self.generation = Some(face.generation);
        }
        Ok(())
    }

    // Decode both banks without advancing the SDK or publishing a partial
    // layer. A generation change cancels any unfinished preparation.
    fn prepare(
        &mut self,
        face: &MessageFace,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<bool> {
        self.bind(face, host, client)?;
        self.decode(face.models.banks(), host, client, pool)
    }

    fn stage(
        &mut self,
        names: &[String; 2],
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<bool> {
        if self.staged.as_ref() != Some(names) {
            self.clear(host, client)?;
            self.staged = Some(names.clone());
        }
        self.decode(names, host, client, pool)
    }

    fn decode(
        &mut self,
        names: &[String; 2],
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<bool> {
        let mut ready = true;
        for (index, bank) in self.banks.iter_mut().enumerate() {
            let name = &names[index];
            if !bank.contains(name) {
                bank.sync(
                    host,
                    client,
                    pool,
                    None,
                    None,
                    None,
                    false,
                    Some(name),
                    false,
                )?;
                ready &= bank.contains(name);
            }
        }
        Ok(ready)
    }

    fn update(
        &mut self,
        face: Option<&MessageFace>,
        page: Option<&crate::story::Page>,
        visible: bool,
        outgoing: bool,
        alpha: u8,
        animate: bool,
        speech: bool,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<()> {
        let Some(face) = face else {
            return self.clear(host, client);
        };
        self.bind(face, host, client)?;
        let active = face.models.active_bank();
        let mut drawn = None;
        for (index, bank) in self.banks.iter_mut().enumerate() {
            let scene = face.bank_scene(index);
            let display = index == active && visible && face.visible;
            bank.set_sampling_only(!display);
            bank.sync(
                host,
                client,
                pool,
                Some(&scene),
                page,
                None,
                animate,
                None,
                speech,
            )?;
            if display && bank.active() == scene.portrait.as_deref() {
                drawn = Some((index, outgoing, alpha));
                if drawn != self.drawn {
                    bank.message_composition(host, client, outgoing, alpha)?;
                }
            }
        }
        self.drawn = drawn;
        Ok(())
    }
}

pub(super) struct Players {
    current: Pair,
    outgoing: Pair,
    restore_pending: bool,
}

impl Default for Players {
    fn default() -> Self {
        Self {
            current: Pair::new(0),
            outgoing: Pair::new(2),
            restore_pending: false,
        }
    }
}

impl Players {
    pub(super) fn invalidate(&mut self) {
        self.restore_pending = true;
    }

    pub(super) fn ready(&self, face: &MessageFace) -> bool {
        !self.restore_pending
            && self.current.generation == Some(face.generation)
            && self
                .current
                .banks
                .iter()
                .zip(face.models.banks())
                .all(|(player, name)| player.contains(name))
    }

    pub(super) fn presented(&self, face: &MessageFace) -> bool {
        self.ready(face)
            && self
                .current
                .drawn
                .is_some_and(|(i, _, _)| i == face.models.active_bank())
    }

    pub(super) fn update(
        &mut self,
        room: Option<&Room>,
        visible: bool,
        animate: bool,
        speech: bool,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<bool> {
        if self.restore_pending {
            self.current.clear(host, client)?;
            self.outgoing.clear(host, client)?;
            self.restore_pending = false;
        }
        let current = room.and_then(|room| room.message_face.as_ref());
        let outgoing = room.and_then(|room| room.outgoing_face.as_ref());
        // A visible replacement promotes the spare to current while the old
        // generation fades out. A previously hidden face has no outgoing layer.
        if outgoing.is_some_and(|face| self.current.generation == Some(face.generation))
            || current
                .is_some_and(|face| self.outgoing.staged.as_ref() == Some(face.models.banks()))
        {
            std::mem::swap(&mut self.current, &mut self.outgoing);
        }
        // A restored utterance must keep its saved VO time and opacity until
        // both generations can draw together. Admit one pair at a time so a
        // slot remains available to the other title services.
        let voice_alpha = room.and_then(|r| r.voice_track.as_ref()?.message_alpha());
        let next = if let Some(room) = room.filter(|r| r.page.is_some() && outgoing.is_none()) {
            room.voice_message_banks()?
        } else {
            None
        };
        if !speech
            && (voice_alpha.is_some()
                || next.is_some()
                || current.is_some_and(|face| face.visible)
                    && room.is_some_and(|r| r.voice_track.is_some()))
        {
            for (pair, face) in [(&mut self.outgoing, outgoing), (&mut self.current, current)] {
                if let Some(face) = face
                    && !pair.prepare(face, host, client, pool)?
                {
                    return Ok(false);
                }
            }
        }
        let alpha = match room.map(|r| &r.wait) {
            Some(Wait::MessageFaceFade { show, step, steps }) => {
                let a = (255 * u16::from(*step) / u16::from(*steps)) as u8;
                if *show { a } else { 255 - a }
            }
            _ => voice_alpha.unwrap_or(if outgoing.is_some() { 0 } else { 255 }),
        };
        let page = room.and_then(|r| r.page.as_ref());
        if let Some(names) = next.filter(|names| current.is_none_or(|f| !f.models.uses(names))) {
            // Reuse the idle pair. Do not start the voice or anchor its clock
            // while either pair is missing, even one tick before the event.
            if !self.outgoing.stage(&names, host, client, pool)? && !speech {
                return Ok(false);
            }
        } else {
            self.outgoing.update(
                outgoing,
                None,
                visible,
                true,
                255 - alpha,
                animate,
                false,
                host,
                client,
                pool,
            )?;
        }
        self.current.update(
            current, page, visible, false, alpha, animate, speech, host, client, pool,
        )?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_restore_defers_the_fourth_bank_without_hiding_storage_errors() -> Result<()> {
        let pool = TaskPool::new("message-banks", 1, 3)?;
        let held = [pool.reserve()?, pool.reserve()?, pool.reserve()?];
        let mut host = crate::sound::tests::AudioHost::default();
        let mut fourth = Portrait::message_plane(3);
        let name = "silky/data/FOURTH.PSB";
        let mut prepare = || {
            fourth.sync(
                &mut host,
                ClientId(1),
                &pool,
                None,
                None,
                None,
                false,
                Some(name),
                false,
            )
        };
        // All three permits are in use. No storage or presentation is available.
        prepare()?;
        assert_eq!(pool.stats().outstanding, 3);
        drop(held);
        let error = prepare().unwrap_err();
        assert!(matches!(
            error.downcast_ref::<crysirror_core::Error>(),
            Some(crysirror_core::Error::Unsupported("client storage handle"))
        ));
        assert_eq!(pool.stats().outstanding, 0);
        assert!(!fourth.contains(name));
        assert!(fourth.active().is_none());
        Ok(())
    }

    #[test]
    fn voice_staging_uses_only_the_spare_and_cancels_on_a_different_binding() -> Result<()> {
        let pool = TaskPool::new("message-spare", 1, 1)?;
        let held = pool.reserve()?;
        let mut host = crate::sound::tests::AudioHost::default();
        let mut spare = Pair::new(2);
        let names = ["a.PSB".into(), "b.PSB".into()];
        assert!(!spare.stage(&names, &mut host, ClientId(1), &pool)?);
        assert_eq!(spare.staged.as_ref(), Some(&names));
        assert!(spare.generation.is_none() && spare.drawn.is_none());
        let other = MessageFace::new(["c.PSB".into(), "d.PSB".into()], 1);
        spare.bind(&other, &mut host, ClientId(1))?;
        assert_eq!(spare.generation, Some(1));
        assert!(spare.staged.is_none());
        assert!(!spare.stage(&names, &mut host, ClientId(1), &pool)?);
        assert!(spare.generation.is_none());
        spare.clear(&mut host, ClientId(1))?;
        assert!(spare.staged.is_none());
        drop(held);
        assert_eq!(pool.stats().outstanding, 0);
        Ok(())
    }

    #[test]
    fn voice_restore_never_presents_an_unprepared_pair() -> Result<()> {
        let pool = TaskPool::new("message-restore", 1, 1)?;
        let held = pool.reserve()?;
        let mut host = crate::sound::tests::AudioHost::default();
        let mut pair = Pair::new(0);
        let face = MessageFace::new(["a.PSB".into(), "b.PSB".into()], 4);
        assert!(!pair.prepare(&face, &mut host, ClientId(1), &pool)?);
        assert_eq!(pair.generation, Some(4));
        assert_eq!(pair.drawn, None);
        assert!(pair.banks.iter().all(|bank| bank.active().is_none()));
        pair.clear(&mut host, ClientId(1))?;
        assert_eq!(pair.generation, None);
        drop(held);
        assert_eq!(pool.stats().outstanding, 0);
        Ok(())
    }
}
