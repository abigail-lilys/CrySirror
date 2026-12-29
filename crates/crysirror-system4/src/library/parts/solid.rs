//! Parts that show a scene of the 3D engine.
use super::super::{
    Answer, Desk, int,
    reign::{Engine, Reign},
    truth,
};
use super::{
    Parts,
    faces::{Body, Solid, look},
};
use anyhow::Result;

impl Parts {
    /// Whether a function is about such scenes.
    pub(in crate::library) fn is_about_scenes(name: &str) -> bool {
        name.ends_with("Parts3DLayerPluginID")
    }
    pub(in crate::library) fn scenes(
        &mut self,
        name: &str,
        desk: &mut Desk<'_>,
        reign: &mut Reign,
    ) -> Answer {
        self.learn(desk);
        let name = name.strip_prefix("Parts_").unwrap_or(name);
        let number = desk.int(0)?;
        let look = look(desk, 1)?;
        let known = self.scene.get(number).zip(look).and_then(|(part, look)| {
            match &part.faces[look].body {
                Body::Solid(solid) => solid.scene,
                _ => None,
            }
        });
        match name {
            "GetParts3DLayerPluginID" => int(known.unwrap_or(-1)),
            "CreateParts3DLayerPluginID" => {
                let (Some(look), None) = (look, known) else {
                    return truth(false);
                };
                let scene = reign.layer(desk)?;
                self.scene.part(number).solid(look).scene = (scene >= 0).then_some(scene);
                truth(scene >= 0)
            }
            "ReleaseParts3DLayerPluginID" => {
                if let (Some(look), Some(_)) = (look, known) {
                    *self.scene.part(number).solid(look) = Solid::default();
                    self.keep_scenes(reign);
                }
                truth(known.is_some())
            }
            _ => Ok(None),
        }
    }
    fn solids(&mut self) -> impl Iterator<Item = (i32, usize, &mut Solid)> {
        let parts = self.scene.all_mut().chain(self.back.all_mut());
        parts.flat_map(|(number, part)| {
            part.faces
                .iter_mut()
                .enumerate()
                .filter_map(move |(look, face)| match &mut face.body {
                    Body::Solid(solid) => Some((number, look, solid)),
                    _ => None,
                })
        })
    }
    /// Writes the scenes down, before parts are saved.
    pub(in crate::library) fn write_scenes(&mut self, reign: &Reign) {
        for (_, _, solid) in self.solids() {
            solid.saved = solid
                .scene
                .and_then(|n| reign.saved(n))
                .unwrap_or_default()
                .into_bytes();
        }
    }
    /// Brings back the scenes of parts that come out of a save, and lets go those
    /// that no part shows any more.
    pub(in crate::library) fn read_scenes(&mut self, reign: &mut Reign) {
        for (number, _, solid) in self.solids() {
            let saved = std::mem::take(&mut solid.saved);
            if solid.scene.is_some() || saved.is_empty() {
                continue;
            }
            let engine = std::str::from_utf8(&saved)
                .map_err(anyhow::Error::from)
                .and_then(Engine::saved);
            match engine {
                Ok(engine) => solid.scene = Some(reign.wake(engine)).filter(|n| *n >= 0),
                Err(error) => log::warn!(
                    "System4 parts: the 3D scene of part {number} cannot be read: {error:#}"
                ),
            }
        }
        self.keep_scenes(reign);
    }
    fn keep_scenes(&mut self, reign: &mut Reign) {
        let used = self
            .solids()
            .filter_map(|(_, _, solid)| solid.scene)
            .collect::<Vec<_>>();
        reign.keep_layers(&used);
    }
    /// Takes over the pictures that the 3D engine has drawn.
    pub(in crate::library) fn show_scenes(
        &mut self,
        desk: &mut Desk<'_>,
        reign: &mut Reign,
    ) -> Result<()> {
        let mut new = Vec::new();
        for (number, look, solid) in self.solids() {
            let Some(scene) = solid.scene else { continue };
            solid.paused = reign.is_paused(scene);
            if let Some(image) = reign.take_picture(desk, scene)? {
                new.push((number, look, scene, image));
            }
        }
        for (number, look, scene, image) in new {
            let shown = self.shelf.show(desk, image)?;
            let size = shown.size.map(|n| n as i32);
            for place in [&mut self.scene, &mut self.back] {
                let Some(part) = place.get_mut(number) else {
                    continue;
                };
                if let Body::Solid(solid) = &mut part.faces[look].body
                    && solid.scene == Some(scene)
                {
                    solid.picture = Some(shown.clone());
                    part.resize(look, size);
                }
            }
        }
        Ok(())
    }
}
