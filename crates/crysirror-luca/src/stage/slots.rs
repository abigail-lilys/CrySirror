// SPDX-License-Identifier: MPL-2.0
//! Slot commands that depend on the currently presented picture.
use super::*;
use crysirror_scene::layer::LayerSpec;

impl Stage {
    // 0x11EFF0 settles position only. Opacity and scale keep running.
    pub(super) fn skip_move(&mut self, host: &mut dyn HostServices, a: Address) -> Result<()> {
        ensure!(
            !self.arcs.contains_key(&a) && self.effects.cycle(a).is_none(),
            "unsupported LUCA MOVE_SKIP during a composite movement"
        );
        let mut commands = vec![];
        for property in [Property::X, Property::Y] {
            if let Some(motion) = self.motions.get(&(a, property)) {
                commands.push(json!({"op":"begin_motion","id":a.id(),"track":{"property":property,"to":motion.target,"duration":0,"external":true}}));
            }
        }
        self.send(host, commands)?;
        for property in [Property::X, Property::Y] {
            self.motions.remove(&(a, property));
        }
        Ok(())
    }

    pub(super) fn spline_end(
        &mut self,
        host: &mut dyn HostServices,
        a: Address,
        point: [i16; 2],
    ) -> Result<()> {
        let rect = match self.changes.get(&a) {
            Some(Some(p)) if !p.update => p.rect,
            None if self.live.contains_key(&a) => {
                let layer: LayerSpec = serde_json::from_slice(
                    &host.query_engine(self.client, EngineQuery::Layer(a.id()))?,
                )?;
                layer.rect
            }
            _ => bail!("LUCA SPLINE requires a positioned slot"),
        };
        for (i, p) in [Property::X, Property::Y].into_iter().enumerate() {
            let key = (a, p);
            let change = self.tracks.get(&key);
            let from = change
                .and_then(|c| c.target.map(|v| v.0).or(c.initial))
                .or_else(|| self.motions.get(&key).map(|m| m.target))
                .unwrap_or(rect[i]);
            self.tracks.remove(&key);
            self.track(a, p, from + position(f32::from(point[i])), 0, 0, false);
        }
        Ok(())
    }

    // 0x108960 preserves the two draw keys while exchanging the resources.
    // Validate both slots before replacing either, including host layer state.
    pub(super) fn swap(
        &mut self,
        host: &mut dyn HostServices,
        a: Address,
        b: Address,
    ) -> Result<()> {
        let keys = [a, b];
        ensure!(
            !self.effects.dirty()
                && keys.iter().all(|key| {
                    self.effects.unfiltered(*key)
                        && !self.effects.transient(*key)
                        && self.effects.cycle(*key).is_none()
                        && !self.shakes.contains_key(key)
                        && !self.queued_shakes.contains_key(key)
                        && !self.arcs.contains_key(key)
                        && !self.queued_arcs.contains_key(key)
                        && self.live.get(key).is_none_or(|p| {
                            matches!(p.resource, Resource::Still(..) | Resource::Solid(..))
                        })
                })
                && !self
                    .motions
                    .keys()
                    .chain(self.tracks.keys())
                    .any(|(k, _)| keys.contains(k)),
            "unsupported LUCA SWAP on moving or filtered slots"
        );
        if a == b {
            return Ok(());
        }
        match (self.changes.get(&a), self.changes.get(&b)) {
            (Some(x), Some(y))
                if [x, y].iter().all(|slot| {
                    slot.as_ref().is_none_or(|p| {
                        !p.update && matches!(p.resource, Resource::Still(..) | Resource::Solid(..))
                    })
                }) =>
            {
                let first = self.changes.remove(&a).unwrap();
                let second = self.changes.insert(b, first).unwrap();
                self.changes.insert(a, second);
                return Ok(());
            }
            (None, None) => {}
            _ => bail!("incompatible staged LUCA SWAP slots"),
        }
        let read = |host: &mut dyn HostServices, key: Address| -> Result<Option<LayerSpec>> {
            if !self.live.contains_key(&key) {
                return Ok(None);
            }
            let layer = serde_json::from_slice(
                &host.query_engine(self.client, EngineQuery::Layer(key.id()))?,
            )?;
            Ok(Some(layer))
        };
        let left = read(host, a)?;
        let right = read(host, b)?;
        let left_order = left.as_ref().map_or(a.draw_order(0), |layer| layer.order);
        let right_order = right.as_ref().map_or(b.draw_order(0), |layer| layer.order);
        let mut commands = vec![];
        for (key, slot, order) in [(a, right, left_order), (b, left, right_order)] {
            if let Some(mut layer) = slot {
                layer.id = key.id();
                layer.order = order;
                commands.push(json!({"op":"put","layer":layer}));
            } else if self.live.contains_key(&key) {
                commands.push(json!({"op":"remove","id":key.id()}));
            }
        }
        self.send(host, commands)?;
        let left = self.live.remove(&a);
        if let Some(right) = self.live.remove(&b) {
            self.live.insert(a, right);
        }
        if let Some(left) = left {
            self.live.insert(b, left);
        }
        Ok(())
    }
}
