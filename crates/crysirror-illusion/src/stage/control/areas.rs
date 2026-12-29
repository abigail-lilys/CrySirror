// SPDX-License-Identifier: MPL-2.0
//! Explicit scene bindings for the native 11-area object search at 0x4a9c50.
use super::{Controller, Destination, GroundMap, Place};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone)]
pub(super) struct Area {
    pub map: Arc<GroundMap>,
    pub entry: usize,
    pub places: BTreeMap<Destination, Vec<Place>>,
    exclusions: Vec<[f32; 4]>,
}
impl Area {
    pub fn new(map: Arc<GroundMap>, entry: usize) -> Self {
        Self {
            map,
            entry,
            places: BTreeMap::new(),
            exclusions: vec![],
        }
    }
    fn allowed(&self, key: Destination, place: Place) -> bool {
        let p = self.map.nodes()[place.node].position;
        !matches!(key, Destination::Object { .. })
            || !self.exclusions.iter().any(|&[left, top, right, bottom]| {
                left < p.x && p.x < right && top < p.z && p.z < bottom
            })
    }
}
impl Controller {
    pub fn area(&self) -> u8 {
        self.area
    }
    /// The entry node is the scene owner's arrival point on this map.
    pub fn bind_area(&mut self, id: u8, map: Arc<GroundMap>, entry: usize) -> Result<()> {
        ensure!(
            id < 11 && entry < map.nodes().len() && !self.areas.contains_key(&id),
            "invalid or duplicate AI2 area"
        );
        Arc::make_mut(&mut self.areas).insert(id, Area::new(map, entry));
        Ok(())
    }
    pub fn exclude_rect(&mut self, id: u8, rect: [f32; 4]) -> Result<()> {
        let [x, z, x2, z2] = rect;
        ensure!(
            rect.iter().all(|v| v.is_finite()) && x < x2 && z < z2,
            "invalid AI2 exclusion"
        );
        let area = Arc::make_mut(&mut self.areas)
            .get_mut(&id)
            .context("unbound AI2 exclusion map")?;
        ensure!(
            area.exclusions.len() < 4,
            "too many AI2 exclusion rectangles"
        );
        area.exclusions.push(rect);
        Ok(())
    }
    pub fn bind(&mut self, key: Destination, place: Place) -> Result<()> {
        let id = if let Destination::Object { map, .. } = key {
            map
        } else {
            self.area
        };
        self.bind_in(id, key, place)
    }
    pub fn bind_in(&mut self, id: u8, key: Destination, place: Place) -> Result<()> {
        ensure!(
            match key {
                Destination::Object { map, .. } => map == id,
                Destination::Fixed(_) | Destination::Approach => true,
                _ => false,
            },
            "invalid AI2 location key"
        );
        let area = Arc::make_mut(&mut self.areas)
            .get_mut(&id)
            .context("unbound AI2 location map")?;
        ensure!(
            place.node < area.map.nodes().len() && place.yaw.is_finite(),
            "invalid AI2 place"
        );
        let values = area.places.entry(key).or_default();
        ensure!(values.len() < 255, "too many AI2 transforms");
        values.push(place);
        Ok(())
    }
    pub(super) fn search(&mut self, group: u8, kind: u8) -> Result<Destination> {
        const LEVEL: [u8; 11] = [0, 0, 1, 4, 3, 2, 2, 2, 1, 1, 3];
        let limit = LEVEL[self.area as usize];
        let mut keys = Vec::new();
        for (&map, area) in &*self.areas {
            if limit != 0 && LEVEL[map as usize] >= limit {
                continue;
            }
            let key = Destination::Object { map, group, kind };
            if area
                .places
                .get(&key)
                .is_some_and(|places| places.iter().any(|p| area.allowed(key, *p)))
            {
                keys.push(key);
            }
        }
        ensure!(
            !keys.is_empty(),
            "no eligible AI2 map for object {group}/{kind}"
        );
        Ok(keys[self.planner.sample(keys.len())])
    }
    pub(crate) fn choose(&mut self, key: Destination) -> Result<Place> {
        let area = &self.areas[&self.area];
        let choices = area
            .places
            .get(&key)
            .with_context(|| format!("unbound AI2 destination {key:?}"))?;
        let valid = choices.iter().copied().filter(|&p| area.allowed(key, p));
        let count = valid.clone().count();
        ensure!(count != 0, "all AI2 transforms excluded for {key:?}");
        // Sampling among allowed transforms avoids an unbounded rejection loop.
        let index = if count == 1 {
            0
        } else {
            self.planner.sample(count)
        };
        valid.into_iter().nth(index).context("AI2 transform index")
    }
}
