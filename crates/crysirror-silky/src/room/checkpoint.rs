//! CrySirror room slots persist the suspended interpreter and the authored scene.
use super::{Library, Module, Room, Value, Wait};
use crate::profile::{CANVAS, check_asset, dimensions};
use anyhow::{Context, Result, ensure};
use crysirror_core::path::{Mount, VfsPath};
use sha2::{Digest, Sha256};

pub(crate) const LIMIT: usize = 1 << 20;
const MAGIC: &[u8; 4] = b"SK02";
const HEADER: usize = 40;

impl Room {
    pub(crate) fn scenario_name(&self) -> &str {
        &self.scenario
    }

    pub(crate) fn checkpoint(&self) -> Result<Vec<u8>> {
        ensure!(
            matches!(
                self.wait,
                Wait::Action(_)
                    | Wait::Evidence(_)
                    | Wait::Hotspot { .. }
                    | Wait::Navigation { .. }
                    | Wait::Choice { .. }
                    | Wait::Message
            ) && !self.evidence_fade.exiting()
                && self.shift_surface.is_none(),
            "cannot save between room presentations"
        );
        let label = u32::try_from(self.vm.label.context("missing room label")?)?;
        let body = serde_json::to_vec(self)?;
        ensure!(body.len() <= LIMIT - HEADER, "room checkpoint is too large");
        let mut data = Vec::with_capacity(HEADER + body.len());
        data.extend_from_slice(MAGIC);
        data.extend(label.to_le_bytes());
        data.extend(Sha256::digest(&body));
        data.extend(body);
        Ok(data)
    }

    pub(crate) fn checkpoint_label(data: &[u8]) -> Result<u32> {
        ensure!(
            (HEADER..=LIMIT).contains(&data.len()) && data.starts_with(MAGIC),
            "unsupported room checkpoint"
        );
        ensure!(
            Sha256::digest(&data[HEADER..])[..] == data[8..HEADER],
            "damaged room checkpoint"
        );
        Ok(u32::from_le_bytes(data[4..8].try_into()?))
    }

    pub(crate) fn decode_checkpoint(data: &[u8]) -> Result<Self> {
        let label = Self::checkpoint_label(data)?;
        let mut room: Self = serde_json::from_slice(&data[HEADER..])?;
        ensure!(
            room.vm.label == Some(i32::try_from(label)?),
            "room checkpoint label mismatch"
        );
        room.initialize_main_flags(false)?;
        Ok(room)
    }

    pub(crate) fn restore_assets(
        &mut self,
        storage: &dyn crysirror_core::service::ClientStorage,
    ) -> Result<()> {
        // Run on the storage worker, while the slot is still detached. A legal
        // member name alone does not imply the mounted revision contains it.
        self.visit_assets(|path| {
            if path.ends_with(".AKB") {
                ensure!(
                    dimensions(storage, path)? == CANVAS,
                    "invalid room background dimensions"
                );
            } else {
                let asset = storage.open_asset(&VfsPath::new(Mount::Asset, path)?)?;
                ensure!(asset.len()? > 0, "empty room asset");
            }
            Ok(())
        })?;
        self.cg.validate_stable()?;
        for plane in self.cg.planes.iter().flatten() {
            let member = plane
                .portrait
                .as_deref()
                .context("missing saved CG member")?;
            let path = VfsPath::new(Mount::Asset, member)?;
            let source = storage.open_read(&path)?;
            ensure!(
                (4..=(32 << 20)).contains(&source.len()?),
                "invalid saved CG resource size"
            );
        }
        self.vm.rebind_callers(|name| {
            crate::profile::scenarios::load(storage, &format!("silky/script/{name}"))
        })?;
        if self.scenario != crate::profile::scenarios::OPENING {
            self.loaded_module = Some(std::sync::Arc::new(crate::profile::scenarios::load(
                storage,
                &format!("silky/script/{}", self.scenario),
            )?));
        }
        self.cut_in_surface_bounds = self
            .cut_in_surface
            .as_deref()
            .map(|path| crate::profile::cut_in_bounds(storage, path))
            .transpose()?;
        self.cut_in_layer_bounds = if self.cut_in_layer == self.cut_in_surface {
            self.cut_in_surface_bounds
        } else {
            self.cut_in_layer
                .as_deref()
                .map(|path| crate::profile::cut_in_bounds(storage, path))
                .transpose()?
        };
        if let Some(track) = &mut self.voice_track {
            ensure!(
                matches!(self.wait, Wait::Message),
                "saved VO outside a message wait"
            );
            track.rebind(storage)?;
            self.check_transferred_curve(storage)?;
        }
        Ok(())
    }

    fn visit_assets(&self, mut visit: impl FnMut(&str) -> Result<()>) -> Result<()> {
        let mut check = |path: &str, scope: &str, suffix: &str| -> Result<()> {
            check_asset(path, scope, suffix)?;
            visit(path).with_context(|| format!("saved room asset {path}"))
        };
        for path in std::iter::once(&self.scene.background)
            .chain(&self.pending_background)
            .chain(&self.staged_background)
        {
            check(path, "layer", ".AKB")?;
        }
        if let Some(shake) = &self.shake {
            let path = shake
                .background
                .as_deref()
                .context("missing shake background")?;
            ensure!(shake.active, "inactive saved shake");
            check(path, "layer", ".AKB")?;
        }
        if let Some(spin) = &self.spin {
            check(&spin.source, "layer", ".AKB")?;
        }
        ensure!(
            self.revealed_strips.len() <= 64,
            "too many saved surface regions"
        );
        for (path, _) in &self.revealed_strips {
            check(path, "layer", ".AKB")?;
        }
        // The worker reads the full bounds of these layers separately.
        for path in self.cut_in_surface.iter().chain(&self.cut_in_layer) {
            check_asset(path, "layer", ".AKB")?;
        }
        if let Some(n) = self.scene.music {
            check(&format!("silky/music/KIMA_{n:02}.WAV"), "music", ".WAV")?;
        }
        if let Some(change) = &self.standing_change {
            let path = change
                .source
                .portrait
                .as_deref()
                .context("missing outgoing standing object")?;
            check(path, "data", ".PSB")?;
        }
        if let Some(path) = &self.scene.portrait {
            check(path, "data", ".PSB")?;
        }
        let standing = self.model.iter().map(|(_, models)| models.banks());
        let faces = self.message_face.iter().chain(&self.outgoing_face);
        for banks in standing
            .chain(faces.map(|f| f.models.banks()))
            .chain(&self.retained_lip_banks)
        {
            for path in banks {
                check(path, "data", ".PSB")?;
            }
        }
        if let Some(path) = &self.voice {
            check(path, "voice", ".OGG")?;
        }
        for path in self.lip_curve.iter().chain(&self.retained_lip_curve) {
            check(path, "data", ".CSV")?;
        }
        if let Some(page) = &self.page {
            if let Some(path) = &page.voice {
                check(path, "voice", ".OGG")?;
            }
            if let Some(path) = &page.lip_curve {
                check(path, "data", ".CSV")?;
            }
            if let Some(path) = &page.effect {
                check(path, "effect", ".WAV")?;
            }
        }
        Ok(())
    }

    /// Called on detached state. No input is acknowledged and no sound is dispatched here.
    pub(crate) fn validate(&self, scenario: &Module, library: &Library) -> Result<()> {
        use Value::{Bytes, Int};
        if let Some(soot) = &self.soot {
            soot.validate()?;
        }
        let surface_effects = [
            self.spin.is_some(),
            self.burst.is_some(),
            self.lights.is_some(),
            self.soot.is_some(),
            self.canvas_effect.is_some(),
        ];
        ensure!(
            surface_effects.into_iter().filter(|active| *active).count() <= 1,
            "conflicting saved surface effects"
        );
        self.vm
            .validate_callers(scenario, library, &self.scenario)?;
        let scenario = self.loaded_module.as_deref().unwrap_or(scenario);
        ensure!(
            self.scenario == scenario.name(),
            "room checkpoint belongs to a different scenario"
        );
        let id = self.vm.validate_wait(scenario, library)?;
        ensure!(
            self.notices.len() <= 32 && self.notices.iter().all(|s| s.len() <= 1536),
            "oversized saved notebook notifications"
        );
        let args = self.vm.arguments();
        let matches_wait = match (&self.wait, id, args) {
            (Wait::Evidence(_), 29, [Int(46)]) => self.wait == self.evidence_wait()?,
            (Wait::Choice { topics, options }, 1 | 29, [Int(selector)]) => {
                ((*topics && id == 29 && *selector == 45)
                    || (!*topics && id == 1 && *selector == 2))
                    && *options == self.vm.choice_options(scenario)?
                    && options.len() <= 5
            }
            (Wait::Navigation { .. }, 29, [Int(mode @ (0 | 1)), Int(43)]) => {
                self.wait == self.navigation(*mode)
            }
            (Wait::Action(options), 29, [Int(0 | 1), Int(42)]) => {
                *options == std::array::from_fn(|i| self.vm.vars.byte(i) != 0)
            }
            (Wait::Hotspot { member, count }, 29, [Int(n), Bytes(name), Int(41)]) => {
                super::hotspot_count(member, *n)? == *count
                    && name.eq_ignore_ascii_case(member.as_bytes())
            }
            (Wait::Message, 22, [Int(3)]) => true,
            _ => false,
        };
        ensure!(
            matches_wait
                && (matches!(self.wait, Wait::Choice { topics: false, .. })
                    || self.page.is_some() == matches!(self.wait, Wait::Message)),
            "saved host call does not match its wait"
        );
        // Check namespace and filename constraints even for an in-memory restore.
        self.visit_assets(|_| Ok(()))?;
        self.cg.validate_stable()?;
        ensure!(self.scene.standing_plane < 4, "invalid saved plane number");
        if let Some(change) = &self.standing_change {
            ensure!(
                change.step <= change.steps
                    && change.steps <= i32::MAX as u32
                    && scenario.fetch(change.pc)?.0.op == 0x18
                    && change.source.standing_plane < 4,
                "invalid saved standing transition"
            );
        }
        for (_, rect) in &self.revealed_strips {
            ensure!(
                (super::RuleMask {
                    index: 0,
                    rect: *rect
                })
                .valid(),
                "invalid saved surface region"
            );
        }
        ensure!(
            self.message_face
                .as_ref()
                .is_none_or(|face| face.generation != 0 && face.generation == self.face_generation),
            "invalid saved message portrait generation"
        );
        for face in self.message_face.iter().chain(self.outgoing_face.iter()) {
            face.validate()?;
            for pc in [face.scene.pose_pc, face.scene.idle_pc]
                .into_iter()
                .flatten()
            {
                ensure!(
                    scenario.fetch(pc)?.0.op == 0x18,
                    "invalid saved message motion PC"
                );
            }
        }
        if self.wait == Wait::Message {
            self.validate_message_track(scenario, library)?;
        }
        let track = self.voice_track.as_ref();
        ensure!(
            self.outgoing_face.is_some() == track.is_some_and(|t| t.has_message_crossfade()),
            "saved voice crossfade requires its outgoing portrait"
        );
        if track.is_some_and(|t| t.message_alpha().is_some()) {
            ensure!(
                self.wait == super::Wait::Message
                    && self.message_face.as_ref().is_some_and(|face| face.visible)
                    && self.outgoing_face.as_ref().is_none_or(|face| face.visible
                        && face.generation.checked_add(1) == Some(self.face_generation)),
                "invalid message portrait transition in stable checkpoint"
            );
        }
        if let Some((plane, model)) = &self.model {
            ensure!((0..4).contains(plane), "invalid saved standing plane");
            model.validate()?;
        }

        ensure!(
            self.text.len() <= 8192 && self.speaker.as_ref().is_none_or(|s| s.len() <= 4096),
            "oversized saved dialogue buffer"
        );
        if let Some(page) = &self.page {
            ensure!(
                page.pc == self.vm.pc
                    && page.scene == self.scene
                    && page.text.len() <= 8192
                    && page.speaker.as_ref().is_none_or(|s| s.len() <= 4096)
                    && page.mouth.len() <= 7200
                    && page.mouth.iter().all(|v| v.is_finite()),
                "invalid saved dialogue presentation"
            );
        }
        Ok(())
    }
}
