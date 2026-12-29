// SPDX-License-Identifier: MPL-2.0
//! E-mote layers of compiled projects: `CG[FILE=….psb]` (CG file type 9,
//! `0x40dc..` type probe and `0x40e1c0` load in 0.495), `EMOTE[]` and
//! `EMOTEINFO[]`. The original hands the model to `YSEmote.dll` (0.495) or
//! its built-in player (0.555); here the shared E-mote player
//! (`crysirror-puppet-eluna`) runs it and its frame is presented on the
//! layer's host id. The model surface is the canvas, centred on the layer
//! (`0x40ae99` sets the player centre to half the layer size).
use super::{Runtime, cg::CgImage, syn};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::HostServices,
};
use crysirror_puppet::PuppetSource;
use crysirror_puppet_eluna::ElunaPuppet;
use std::sync::{Arc, mpsc};

const MAX_PSB_BYTES: usize = 64 * 1024 * 1024;
type Textures = Vec<(u32, u32, Arc<[u8]>)>;
type Loaded = std::result::Result<(Box<ElunaPuppet>, Textures), String>;

pub(super) struct EmoteLayer {
    puppet: Box<ElunaPuppet>,
    /// Uploaded texture resources, in model order, and their pixels for
    /// CPU captures (CGACT/CGINFO reading the layer).
    textures: Vec<String>,
    pixels: Vec<crysirror_puppet::cpu_snapshot::SnapshotTexture>,
    last_ms: Option<u64>,
    /// HAIR, BUST and PARTS gains (0.495 `+1568…+1576`).
    gains: [f32; 3],
    /// Label of the main (`+1588`) and difference (`+1592`) timelines.
    main: Option<String>,
    diff: Option<String>,
}

/// A model load the issuing fiber waits for (the original loads in CG).
pub(super) struct EmoteLoad {
    path: String,
    rx: mpsc::Receiver<Loaded>,
}

fn load(bytes: Vec<u8>) -> Loaded {
    let run = || -> Result<(Box<ElunaPuppet>, Textures)> {
        let key = crate::emote::psb_key(&bytes);
        let puppet = ElunaPuppet::from_psb(&[&bytes], Some(key))?;
        let count = puppet.texture_names().len();
        ensure!(count <= 256, "E-mote texture count");
        let mut total = 0usize;
        let textures = (0..count)
            .map(|i| {
                let (w, h, data) = puppet.texture_rgba(i as u32).context("missing E-mote texture")?;
                total += data.len();
                ensure!(total <= 256 << 20, "E-mote decoded texture budget");
                Ok((w, h, Arc::from(data)))
            })
            .collect::<Result<_>>()?;
        Ok((Box::new(puppet), textures))
    };
    run().map_err(|e| format!("{e:#}"))
}

impl Runtime {
    /// The `.psb` asset a CG FILE names, if any (`.psb` is the last type
    /// the engine probes for a name without extension).
    pub(super) fn emote_asset(&self, host: &mut dyn HostServices, name: &str) -> Result<Option<String>> {
        let name = name.replace('\\', "/");
        super::source::relative(&name)?;
        let storage = host.storage(self.id)?;
        let lower = name.to_ascii_lowercase();
        let key = if lower.ends_with(".psb") { name.clone() } else if name.rsplit('/').next().is_some_and(|f| f.contains('.')) { return Ok(None) } else { format!("{name}.psb") };
        Ok(storage.metadata(Mount::Asset, &key)?.filter(|m| !m.is_directory).map(|_| key))
    }

    /// Start loading a model for the layer at `path`; the issuing fiber
    /// waits until it is ready.
    pub(super) fn emote_begin(&mut self, host: &mut dyn HostServices, path: &str, asset: &str) -> Result<CgImage> {
        ensure!(self.emote_load.is_none(), "E-mote model load while another is pending");
        let storage = host.storage(self.id)?;
        let reader = storage.open_asset(&VfsPath::new(Mount::Asset, asset)?)?;
        let n = usize::try_from(reader.len()?)?;
        ensure!((16..=MAX_PSB_BYTES).contains(&n), "E-mote PSB size {asset}");
        let mut bytes = vec![0; n];
        let mut at = 0;
        while at < n {
            let got = reader.read_at(at as u64, &mut bytes[at..])?;
            ensure!(got > 0 && got <= n - at, "incomplete E-mote PSB read");
            at += got;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new().name("yuris-emote-load".into()).spawn(move || {
            let _ = tx.send(load(bytes));
        })?;
        if let Some(old) = self.emotes.remove(path) {
            for t in old.textures {
                host.release_image_resource(self.id, &t)?;
            }
        }
        self.emote_load = Some(EmoteLoad { path: path.to_owned(), rx });
        Ok(CgImage::Emote { size: self.config.canvas })
    }

    /// Collect a finished load; `true` while the issuing fiber still waits.
    pub(super) fn emote_pump(&mut self, host: &mut dyn HostServices) -> Result<bool> {
        let Some(load) = &self.emote_load else { return Ok(false) };
        let loaded = match load.rx.try_recv() {
            Ok(l) => l,
            Err(mpsc::TryRecvError::Empty) => return Ok(true),
            Err(mpsc::TryRecvError::Disconnected) => bail!("E-mote load worker stopped"),
        };
        let load = self.emote_load.take().unwrap();
        let (mut puppet, textures) = loaded.map_err(anyhow::Error::msg).with_context(|| format!("E-mote model for {}", load.path))?;
        // New players start with the global settings of EMOTE without ID.
        let g = |k: &str, d: f64| self.emote_settings.get(k).copied().unwrap_or(d) as f32;
        let gains = [g("HAIR", 1.), g("BUST", 1.), g("PARTS", 1.)];
        puppet.set_physics_gains(gains[0], gains[1], gains[2])?;
        if let Some(v) = self.emote_settings.get("SMOOTH") {
            puppet.set_sdk_smoothing(*v != 0.);
        }
        if self.cg.as_deref().is_some_and(|t| matches!(t.nodes.get(&load.path).map(|n| &n.image), Some(CgImage::Emote { .. }))) {
            let mut paths = Vec::with_capacity(textures.len());
            let pixels = textures.iter().map(|(w, h, rgba)| crysirror_puppet::cpu_snapshot::SnapshotTexture { size: [*w, *h], rgba: rgba.clone() }).collect();
            for (w, h, rgba) in textures {
                self.emote_textures = self.emote_textures.wrapping_add(1) & 0x00ff_ffff;
                match host.upload_rgba_lease(self.id, 0x7b00_0000 + self.emote_textures, w, h, rgba) {
                    Ok(p) => paths.push(p.relative().to_owned()),
                    Err(e) => {
                        for p in paths {
                            host.release_image_resource(self.id, &p)?;
                        }
                        return Err(e.into());
                    }
                }
            }
            self.emotes.insert(load.path, EmoteLayer { puppet, textures: paths, pixels, last_ms: None, gains, main: None, diff: None });
        }
        Ok(false)
    }

    /// Advance and present every E-mote layer (once per frame).
    pub(super) fn emote_present(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.emotes.is_empty() {
            return Ok(());
        }
        let Some(tree) = self.cg.as_deref() else {
            return Ok(());
        };
        let gone: Vec<String> = self.emotes.keys().filter(|p| !matches!(tree.nodes.get(*p).map(|n| &n.image), Some(CgImage::Emote { .. }))).cloned().collect();
        for p in gone {
            for t in self.emotes.remove(&p).map(|l| l.textures).unwrap_or_default() {
                host.release_image_resource(self.id, &t)?;
            }
        }
        let Some(tree) = self.cg.as_deref() else { return Ok(()) };
        let now = self.now;
        for (path, layer) in &mut self.emotes {
            let Some(node) = tree.nodes.get(path) else { continue };
            let size = node.extent().map(|v| v.max(1.) as f32);
            let elapsed = layer.last_ms.map_or(0, |t| now.saturating_sub(t));
            layer.last_ms = Some(now);
            let mut left = elapsed;
            while left > 100 {
                layer.puppet.advance_windows_sdk_ms(100)?;
                left -= 100;
            }
            layer.puppet.set_placement([0., 0.], 1.)?;
            layer.puppet.advance_windows_sdk_ms(left)?;
            let mut frame = layer.puppet.frame_on_canvas(size)?;
            frame.textures = layer.textures.clone();
            host.present_puppet_frame(self.id, node.host, &serde_json::to_vec(&frame)?)?;
        }
        Ok(())
    }

    /// The layer's current E-mote picture as pixels: the original pastes
    /// the model into the layer bitmap (`YS_PASTESPRITE`, `0x40ae99`), so
    /// CGACT on the layer reads it. Drawn by the shared CPU mesh capture.
    pub(super) fn emote_pixels(&mut self, path: &str, size: [u32; 2]) -> Result<Option<crysirror_core::image_processing::ImageInput>> {
        let Some(layer) = self.emotes.get_mut(path) else { return Ok(None) };
        layer.puppet.set_placement([0., 0.], 1.)?;
        let mut frame = layer.puppet.frame_on_canvas([size[0] as f32, size[1] as f32])?;
        frame.textures = layer.textures.clone();
        let snapshot = crysirror_puppet::cpu_snapshot::MeshSnapshot::new(frame, layer.pixels.clone()).context("E-mote layer capture")?;
        let image = snapshot.render(size, &|| Ok(()))?;
        let rgba = crysirror_core::image_processing::RgbaImage::new(self.id, size, Arc::from(image.rgba))?;
        Ok(Some(crysirror_core::image_processing::ImageInput::Resource(Arc::new(rgba))))
    }

    fn emote_target(&self, a: &syn::Args) -> Result<Option<String>> {
        let Some(id) = a.get("ID") else { return Ok(None) };
        let mut id = self.cg_text(id)?;
        if let Some(n) = a.get("IDNO") {
            id = format!("{id}.{}", self.value(n)?.int());
        }
        let tree = self.cg.as_deref().context("EMOTE without layers")?;
        Ok(Some(tree.resolve(&id)?))
    }

    /// `EMOTE[]`: 0.495 `0x4405a4`, 0.555 `0x43d7cc`. Without an E-mote
    /// player on the layer the command does nothing, like the original
    /// without its driver or with a non-E-mote layer.
    pub(super) fn emote_command(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        let n = |rt: &Self, k: &str| -> Result<Option<f64>> { a.get(k).map(|v| rt.value(v).map(|v| v.f64())).transpose() };
        let text = |rt: &Self, k: &str| -> Result<Option<String>> { a.get(k).map(|v| rt.cg_text(v)).transpose() };
        let modern = self.release() > 495;
        for k in a.keys() {
            let known = if modern {
                matches!(k.as_str(), "ID" | "IDNO" | "HAIR" | "BUST" | "PARTS" | "WIND" | "WIND_START" | "WIND_GOAL" | "WIND_SPEED" | "WIND_POWMIN" | "WIND_POWMAX" | "SKIP" | "LIST" | "PLAY" | "TIME" | "VAR" | "VAR2" | "VARNUM")
            } else {
                matches!(k.as_str(), "ID" | "IDNO" | "SMOOTH" | "MESH" | "QUE" | "HAIR" | "BUST" | "PARTS" | "WIND" | "WIND_START" | "WIND_GOAL" | "WIND_SPEED" | "WIND_POWMIN" | "WIND_POWMAX" | "SKIP" | "LABEL" | "PLAY" | "STOP" | "TIME" | "RATIO" | "VAR" | "VAR2" | "VARNUM" | "DATA")
            };
            ensure!(known, "unsupported EMOTE attribute {k}");
        }
        // MESH is declared through 0.495 but `0x4405a4` never reads it.
        let target = self.emote_target(&a)?;
        let time = n(self, "TIME")?.unwrap_or(0.);
        let Some(path) = target else {
            // No ID: 0.495 applies SMOOTH/HAIR/BUST/PARTS to every E-mote
            // layer (`0x440ec8`…); they are also kept for later layers.
            for k in ["SMOOTH", "HAIR", "BUST", "PARTS"] {
                if let Some(v) = n(self, k)? {
                    let v = if k == "SMOOTH" { v } else { (v / if modern { 10_000. } else { 256. }).clamp(0., 1.) };
                    self.emote_settings.insert(k.into(), v);
                    for layer in self.emotes.values_mut() {
                        match k {
                            "SMOOTH" => layer.puppet.set_sdk_smoothing(v != 0.),
                            "HAIR" => layer.gains[0] = v as f32,
                            "BUST" => layer.gains[1] = v as f32,
                            _ => layer.gains[2] = v as f32,
                        }
                        let g = layer.gains;
                        layer.puppet.set_physics_gains(g[0], g[1], g[2])?;
                    }
                }
            }
            ensure!(
                a.keys().all(|k| matches!(k.as_str(), "SMOOTH" | "HAIR" | "BUST" | "PARTS" | "MESH")),
                "EMOTE without ID only takes SMOOTH, HAIR, BUST and PARTS: {raw}"
            );
            return Ok(());
        };
        // Variable arrays read before borrowing the layer.
        let vars = if a.contains_key("VAR") && a.contains_key("VAR2") {
            let count = n(self, "VARNUM")?.unwrap_or(0.).max(0.) as usize;
            let names = self.emote_names(&a["VAR"], count)?;
            let values = self.emote_values(&a["VAR2"], count)?;
            let count = count.min(names.len()).min(values.len());
            Some((names[..count].to_vec(), values[..count].to_vec()))
        } else {
            None
        };
        let label = text(self, if modern { "LIST" } else { "LABEL" })?;
        let data = text(self, "DATA")?;
        let flag = |k: &str| -> Result<Option<i64>> { n(self, k).map(|v| v.map(|v| v as i64)) };
        let (play, stop, skip, smooth, que, wind) = (flag("PLAY")?, flag("STOP")?, flag("SKIP")?, flag("SMOOTH")?, flag("QUE")?, flag("WIND")?);
        let ratio = n(self, "RATIO")?.unwrap_or(100.);
        let gains = [n(self, "HAIR")?, n(self, "BUST")?, n(self, "PARTS")?];
        let wind_args = [n(self, "WIND_START")?, n(self, "WIND_GOAL")?, n(self, "WIND_SPEED")?, n(self, "WIND_POWMIN")?, n(self, "WIND_POWMAX")?];
        let Some(layer) = self.emotes.get_mut(&path) else {
            return Ok(());
        };
        if let (Some(play), Some(label)) = (play, &label) {
            match (modern, play) {
                // 0.555 `0x46d220` plays LIST; PLAY=0 stops it (`0x43dc7c`).
                (true, 0) => layer.puppet.stop_sdk_timeline(label)?,
                (true, _) | (false, 1) => {
                    // 0.495 `0x40ad84`: stop the previous main timeline,
                    // then PlayTimeline(label, 1).
                    if !modern && let Some(prev) = layer.main.take() {
                        layer.puppet.stop_sdk_timeline(&prev)?;
                    }
                    layer.puppet.play_sdk_timeline(label, 1)?;
                    layer.main = Some(label.clone());
                }
                (false, 2) => {
                    // `0x440d6c`: replace the difference timeline, fading in
                    // over TIME ms to RATIO percent.
                    if let Some(prev) = layer.diff.take() {
                        layer.puppet.stop_weighted_difference(&prev, 0.)?;
                    }
                    layer.puppet.play_weighted_difference(label, time as f32, (ratio / 100.) as f32)?;
                    layer.diff = Some(label.clone());
                }
                _ => {}
            }
        }
        if let (Some(stop), Some(label)) = (stop, &label) {
            match stop {
                1 => layer.puppet.stop_sdk_timeline(label)?,
                2 => layer.puppet.stop_weighted_difference(label, time as f32)?,
                _ => {}
            }
        }
        if skip == Some(1) {
            layer.puppet.skip_sdk()?;
        }
        if let Some(v) = smooth {
            layer.puppet.set_sdk_smoothing(v != 0);
        }
        if let Some(v) = que {
            layer.puppet.set_sdk_queuing(v != 0);
        }
        let scale = if modern { 10_000. } else { 256. };
        for (i, g) in gains.iter().enumerate() {
            if let Some(v) = g {
                layer.gains[i] = (v / scale).clamp(0., 1.) as f32;
            }
        }
        if gains.iter().any(Option::is_some) {
            let g = layer.gains;
            layer.puppet.set_physics_gains(g[0], g[1], g[2])?;
        }
        if let Some(w) = wind {
            if w != 0 {
                let v = |i: usize| wind_args[i].unwrap_or(1.) as f32;
                layer.puppet.set_sdk_wind(Some([v(0), v(1), v(2), v(3), v(4)]))?;
            } else {
                layer.puppet.set_sdk_wind(None)?;
            }
        }
        if let Some((names, values)) = vars {
            // SetVariable(name, value, TIME × 0.06 frames, 0).
            for (name, value) in names.iter().zip(values) {
                if name.is_empty() {
                    break;
                }
                layer.puppet.set_sdk_variable_over(name, value as f32, (0.06 * time) as f32, 0.)?;
            }
        }
        if let Some(data) = data {
            // `0x40abec`: "name￡value×1000￡…" written at once.
            let mut parts = data.split('￡');
            while let (Some(name), Some(value)) = (parts.next(), parts.next()) {
                if name.is_empty() {
                    break;
                }
                let v = value.trim().parse::<i64>().unwrap_or(0) as f32 / 1000.;
                layer.puppet.set_sdk_variable_over(name, v, 0., 0.)?;
            }
        }
        Ok(())
    }

    /// `EMOTEINFO[]` (0.495 `0x441014`): ANIMATION, PLAY (with LABEL, or
    /// any timeline), LOOP with LABEL, DATA (variables as
    /// "name￡value×1000￡", `0x413cf0`).
    pub(super) fn emote_info(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        for k in a.keys() {
            ensure!(matches!(k.as_str(), "ID" | "IDNO" | "LABEL" | "LET" | "ANIMATION" | "PLAY" | "LOOP" | "DATA"), "unsupported EMOTEINFO attribute {k}");
        }
        let out = a.get("LET").context("EMOTEINFO needs LET")?.clone();
        let on = |rt: &Self, k: &str| -> Result<bool> { Ok(a.get(k).map(|v| rt.value(v).map(|v| v.int())).transpose()?.unwrap_or(0) != 0) };
        let label = a.get("LABEL").map(|v| self.cg_text(v)).transpose()?;
        let Some(path) = self.emote_target(&a)? else { bail!("EMOTEINFO needs ID") };
        let (animation, play, looping, data) = (on(self, "ANIMATION")?, on(self, "PLAY")?, on(self, "LOOP")?, on(self, "DATA")?);
        // Without a player on the layer the original stores nothing.
        let Some(layer) = self.emotes.get(&path) else { return Ok(()) };
        let value = if animation {
            i64::from(layer.puppet.is_sdk_animating())
        } else if play {
            i64::from(match &label {
                Some(l) => layer.puppet.is_sdk_timeline_playing(l),
                None => layer.puppet.sdk_timelines().iter().any(|t| layer.puppet.is_sdk_timeline_playing(&t.name)),
            })
        } else if looping {
            let Some(l) = &label else { return Ok(()) };
            i64::from(layer.puppet.is_sdk_loop_timeline(l))
        } else if data {
            let mut s = String::new();
            for (name, v) in layer.puppet.evaluated_variables() {
                s.push_str(&format!("{name}￡{}￡", (v * 1000.) as i64));
            }
            return self.store_string(&out, s, false, false);
        } else {
            return Ok(());
        };
        self.store_number(&out, syn::Value::Int(value))
    }

    fn emote_names(&self, raw: &str, count: usize) -> Result<Vec<String>> {
        let t = raw.trim();
        if let Some(name) = t.strip_prefix('$').and_then(|s| s.strip_suffix("()")) {
            let name = name.to_ascii_uppercase();
            let (array, _) = self.string_array(&name).with_context(|| format!("EMOTE VAR names an unbound array ${name}"))?;
            return Ok((0..count.min(array.len)).map(|i| array.get(i).cloned().unwrap_or_default()).collect());
        }
        // A scalar is a one-element array.
        Ok(vec![self.string_expr(t)?])
    }

    fn emote_values(&self, raw: &str, count: usize) -> Result<Vec<f64>> {
        let t = raw.trim();
        if let Some(name) = t.strip_prefix('@').and_then(|s| s.strip_suffix("()")) {
            let name = name.to_ascii_uppercase();
            let array = self.current.arrays.get(&name).or_else(|| self.global_arrays.get(&name)).with_context(|| format!("EMOTE VAR2 names an unbound array @{name}"))?;
            return Ok((0..count.min(array.len)).map(|i| array.get(i).map_or(0., |v| v.f64())).collect());
        }
        Ok(vec![self.value(t)?.f64()])
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Data is external: `CRYSIRROR_EMOTE_PSB=/path/model.psb` and
    /// `CRYSIRROR_EMOTE_OUT=/path/out.png`.
    #[test]
    #[ignore = "set CRYSIRROR_EMOTE_PSB to an E-mote model"]
    fn cpu_capture_of_an_emote_model() {
        let bytes = std::fs::read(std::env::var("CRYSIRROR_EMOTE_PSB").unwrap()).unwrap();
        let (mut puppet, textures) = load(bytes).unwrap();
        puppet.set_placement([0., 0.], 1.).unwrap();
        puppet.advance_windows_sdk_ms(17).unwrap();
        let mut frame = puppet.frame_on_canvas([800., 600.]).unwrap();
        frame.textures = (0..textures.len()).map(|i| format!("t{i}")).collect();
        let blends: std::collections::BTreeSet<String> = frame.parts.iter().map(|p| format!("{:?}", p.blend)).collect();
        eprintln!("parts {} masks {} stored_rgb {} blends {blends:?}", frame.parts.len(), frame.parts.iter().filter(|p| !p.masks.is_empty()).count(), frame.stored_rgb);
        let pixels = textures.iter().map(|(w, h, rgba)| crysirror_puppet::cpu_snapshot::SnapshotTexture { size: [*w, *h], rgba: rgba.clone() }).collect();
        let image = crysirror_puppet::cpu_snapshot::MeshSnapshot::new(frame, pixels).unwrap().render([800, 600], &|| Ok(())).unwrap();
        std::fs::write(std::env::var("CRYSIRROR_EMOTE_OUT").unwrap(), crysirror_image::encode_png(&image).unwrap()).unwrap();
    }
}
