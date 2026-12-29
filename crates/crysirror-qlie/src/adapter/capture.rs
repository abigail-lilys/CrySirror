//! Native capture policy uses engine snapshots and immutable media leases.
use super::*;
use crysirror_core::service::EngineQuery;
/// Only `thread` participates in a single-thread scene capture.
pub(super) fn single_thread_capture(thread: ThreadKind) -> [bool; 2] {
    match thread {
        ThreadKind::Game => [true, false],
        ThreadKind::System => [false, true],
    }
}
impl QlieVm {
    /// `threads` selects the visible roots feeding the capture: `[Game,
    /// System]`. Object selection, media freezing and priority culling all
    /// follow the same set, whatever thread drives the capture call.
    pub(super) fn capture_scene(
        &mut self,
        h: &mut dyn HostServices,
        mut commands: Vec<serde_json::Value>,
        priority: i32,
        threads: [bool; 2],
    ) -> Result<bool> {
        let visible_thread = |thread: ThreadKind| match thread {
            ThreadKind::Game => threads[0],
            ThreadKind::System => threads[1],
        };
        let mut sources = BTreeMap::new();
        for o in self
            .objects
            .values()
            .filter(|o| visible_thread(o.thread) && self.is_object_visible(o) && o.position[2] <= priority)
        {
            for media in o.embedded_media.values() {
                let Some(frame) = h.media_frame(self.client, media.id)? else {
                    return Ok(false);
                };
                sources.insert(media.path.clone(), frame);
            }
            if let Some(id) = o.media {
                if let Some(path) = o
                    .properties
                    .get("media_image")
                    .and_then(|v| v.first())
                    .map(Value::text)
                {
                    let Some(frame) = h.media_frame(self.client, id)? else {
                        return Ok(false);
                    };
                    sources.insert(path, frame);
                }
            }
        }
        ensure!(sources.len() <= 64, "QLIE captured media budget");
        let mut paints = Vec::new();
        for o in self.objects.values().filter(|o| {
            o.created && visible_thread(o.thread) && self.is_object_visible(o) && o.position[2] <= priority
        }) {
            for id in &o.children {
                let layer: serde_json::Value =
                    serde_json::from_slice(&h.query_engine(self.client, EngineQuery::Layer(*id))?)?;
                if let Some(path) = layer["paint"]["asset"]
                    .as_str()
                    .filter(|p| sources.contains_key(*p))
                {
                    paints.push((*id, path.to_owned(), layer["paint"].clone()));
                }
            }
        }
        // Shared MediaFrame retains decoded storage. The adapter changes only
        // resource bindings; it never copies movie pixels or composes a screen.
        let mut frozen = BTreeMap::new();
        for (_, path, _) in &paints {
            if !frozen.contains_key(path) {
                self.next_image = self
                    .next_image
                    .checked_add(1)
                    .context("QLIE capture image id")?;
                frozen.insert(
                    path.clone(),
                    h.publish_image_resource(
                        self.client,
                        self.next_image,
                        sources[path].as_image(self.client),
                    )?,
                );
            }
        }
        let mut bind = Vec::new();
        let mut restore = Vec::new();
        let mut rebound = BTreeMap::new();
        for (id, path, original) in paints {
            let mut paint = original.clone();
            paint["asset"] = json!(frozen[&path].path.relative());
            rebound.insert(id, (paint, original));
        }
        // QLIE multiplies object/state alpha into each draw, before blend
        // (5A7BA4), rather than isolating the whole object's composed screen.
        // Express that native capture policy with ordinary engine operations:
        // temporarily move inherited alpha from structural nodes to each
        // paint. Canvas still freezes/renders every actual paint.
        let mut tree = BTreeMap::<u32, serde_json::Value>::new();
        let mut ids = [ThreadKind::Game, ThreadKind::System]
            .into_iter()
            .filter(|thread| visible_thread(*thread))
            .map(|thread| self.root_layer_for(thread))
            .collect::<Vec<_>>();
        for o in self.objects.values().filter(|o| visible_thread(o.thread)) {
            if o.created {
                ids.push(o.layer);
                ids.extend(o.children.iter().copied());
            }
            if let Some(message) = o.message.as_ref().filter(|m| m.created) {
                ids.push(message.layer);
            }
        }
        for command in &commands {
            if command["op"] == "copy_subtree" {
                if let Some(source) = command["source"]
                    .as_u64()
                    .and_then(|id| u32::try_from(id).ok())
                {
                    ids.push(source);
                }
            }
        }
        while let Some(id) = ids.pop() {
            if tree.contains_key(&id) {
                continue;
            }
            let layer: serde_json::Value =
                serde_json::from_slice(&h.query_engine(self.client, EngineQuery::Layer(id))?)?;
            // A reader may name a root or child the engine has not published
            // yet (for example the System root before its first switch). An
            // absent layer draws nothing, so it contributes no alpha node
            // rather than aborting the capture.
            if layer.is_null() {
                continue;
            }
            if let Some(parent) = layer["parent"].as_u64() {
                ids.push(u32::try_from(parent)?);
            }
            tree.insert(id, layer);
            ensure!(tree.len() <= 4096, "QLIE capture node budget");
        }
        let parents: BTreeSet<u32> = tree
            .values()
            .filter_map(|l| l["parent"].as_u64().map(|v| v as u32))
            .collect();
        // Both thread roots may be requested before the first System frame.
        // The engine returns null for an unpublished layer (which is skipped
        // above and not inserted into `tree`). Do not submit a copy from an
        // absent root, while preserving every other canvas operation.
        commands.retain(|command| {
            if command["op"] != "copy_subtree" {
                return true;
            }
            let Some(source) = command["source"]
                .as_u64()
                .and_then(|id| u32::try_from(id).ok())
            else {
                return true;
            };
            tree.contains_key(&source)
        });
        for (&id, layer) in &tree {
            let Some(original) = layer["opacity"].as_u64() else {
                continue;
            };
            let mut chain = Vec::new();
            let mut parent = layer["parent"].as_u64();
            while let Some(id) = parent {
                ensure!(chain.len() < 30, "QLIE capture alpha ancestor budget");
                let Some(p) = tree.get(&(id as u32)) else {
                    break;
                };
                let Some(alpha) = p["opacity"].as_u64() else {
                    break;
                };
                chain.push(alpha);
                parent = p["parent"].as_u64();
            }
            // Match the engine's root-to-leaf byte multiplication order.
            let mut inherited = 255;
            for p in chain.into_iter().rev() {
                inherited = inherited * p / 255;
            }
            let effective = inherited * original / 255;
            if parents.contains(&id) {
                // A structural node passes alpha to its leaves. When it also
                // draws its own paint, that draw receives the same product
                // through the paint's own colour/tint alpha byte.
                if effective != 255 {
                    let (current, saved) = rebound
                        .remove(&id)
                        .unwrap_or_else(|| (layer["paint"].clone(), layer["paint"].clone()));
                    let scaled = scale_paint_alpha(current, effective)?;
                    rebound.insert(id, (scaled, saved));
                }
                if original != 255 {
                    bind.push(json!({"op":"set_opacity","id":id,"opacity":255}));
                    restore.push(json!({"op":"set_opacity","id":id,"opacity":original}));
                }
            } else if effective != original {
                bind.push(json!({"op":"set_opacity","id":id,"opacity":effective}));
                restore.push(json!({"op":"set_opacity","id":id,"opacity":original}));
            }
        }
        // Scene snapshots reject in-progress glyph reveal clocks. Freeze active
        // runs to their currently visible glyph prefix for copy_subtree; the
        // restore batch reinstates the live glyphs and reveal clock afterward.
        for (&id, layer) in &tree {
            let current = rebound
                .get(&id)
                .map(|(paint, _)| paint)
                .unwrap_or(&layer["paint"]);
            let Some(frozen) = freeze_glyph_reveal(current)? else {
                continue;
            };
            match rebound.entry(id) {
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    entry.get_mut().0 = frozen;
                }
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert((frozen, layer["paint"].clone()));
                }
            }
        }
        for (id, (paint, original)) in rebound {
            bind.push(json!({"op":"set_paint","id":id,"paint":paint}));
            restore.push(json!({"op":"set_paint","id":id,"paint":original}));
        }
        // Capture is below the native priority plane. Object selection is VM
        // policy; shared Layers/Canvas still own all sampling and composition.
        for o in self.objects.values().filter(|o| {
            visible_thread(o.thread)
                && o.created
                && self.is_object_visible(o)
                && o.position[2] > priority
                && matches!(
                    o.kind.as_str(),
                    "img" | "btn" | "sbtn" | "simg" | "msg" | "theora"
                )
        }) {
            bind.push(json!({"op":"set_visible","id":o.layer,"visible":false}));
            restore.push(json!({"op":"set_visible","id":o.layer,"visible":true}));
        }
        if !bind.is_empty() {
            self.submit(h, json!({"layers":bind}))?;
        }
        // A caller may ask for a subtree whose root was never published (for
        // example the System root before the first System switch). The canvas
        // still needs its clear, so drop only the copy that names an absent
        // layer instead of failing the whole capture.
        let commands = commands
            .into_iter()
            .filter(|command| {
                if command["op"] != "copy_subtree" {
                    return true;
                }
                command["source"]
                    .as_u64()
                    .is_some_and(|source| tree.contains_key(&(source as u32)))
            })
            .collect::<Vec<_>>();
        let captured = self.submit(h, json!({"canvases":commands}));
        let restored = if restore.is_empty() {
            Ok(())
        } else {
            self.submit(h, json!({"layers":restore}))
        };
        let mut retired = Ok(());
        for image in frozen.values() {
            if let Err(e) = h.release_image_resource(self.client, image.path.relative()) {
                retired = Err(e)
            }
        }
        captured?;
        restored?;
        retired?;
        Ok(true)
    }
}

/// Multiply one retained paint's own alpha byte. Structural groups draw no
/// raster; an unknown paint kind cannot silently lose its inherited alpha.
fn scale_paint_alpha(mut paint: serde_json::Value, alpha: u64) -> Result<serde_json::Value> {
    let field = match paint["kind"].as_str().unwrap_or("") {
        "group" => return Ok(paint),
        "solid" | "text" | "glyph_run" => "color",
        "image" | "projected_mesh" => "tint",
        kind => bail!("QLIE capture alpha for paint kind {kind}"),
    };
    if paint[field].is_null() {
        paint[field] = json!([255, 255, 255, 255]);
    }
    let byte = paint[field][3].as_u64().context("QLIE capture paint alpha")?;
    paint[field][3] = json!(byte * alpha / 255);
    Ok(paint)
}

/// Replace an incomplete `glyph_run` reveal with a static slice containing only
/// the glyphs already visible at capture time.
fn freeze_glyph_reveal(paint: &serde_json::Value) -> Result<Option<serde_json::Value>> {
    if paint["kind"].as_str() != Some("glyph_run") {
        return Ok(None);
    }
    let mut parsed: crysirror_scene::layer::Paint = serde_json::from_value(paint.clone())?;
    let Some(status) = parsed.glyph_reveal_status() else {
        return Ok(None);
    };
    if status.complete {
        return Ok(None);
    }
    if let crysirror_scene::layer::Paint::GlyphRun { glyphs, reveal, .. } = &mut parsed {
        glyphs.truncate(status.visible);
        *reveal = None;
    }
    Ok(Some(serde_json::to_value(&parsed)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::{
        Error, Result as CoreResult,
        path::VfsPath,
        service::FileSystem,
        state::{ClientId, Command},
    };
    use crysirror_scene::layer::Paint;

    #[test]
    fn capture_scene_freezes_and_restores_incomplete_glyph_reveal() {
        let root = 1u32;
        let msg_parent = 10u32;
        let msg_layer = 11u32;
        let done_layer = 12u32;
        let active_paint = json!({
            "kind": "glyph_run",
            "font": "default",
            "size": 24.0,
            "glyphs": [
                {"character": "a", "baseline": [0.0, 20.0]},
                {"character": "b", "baseline": [20.0, 20.0]},
                {"character": "c", "baseline": [40.0, 20.0]}
            ],
            "reveal": {
                "interval_ms": 50,
                "initial_visible": 1,
                "elapsed_ms": 60
            }
        });
        let complete_paint = json!({
            "kind": "glyph_run",
            "font": "default",
            "size": 24.0,
            "glyphs": [{"character": "z", "baseline": [0.0, 20.0]}],
            "reveal": {
                "interval_ms": 50,
                "initial_visible": 0,
                "elapsed_ms": 100
            }
        });
        let layers = BTreeMap::from([
            (root, json!({"id": root, "opacity": 255, "paint": {"kind": "group"}})),
            (msg_parent, json!({"id": msg_parent, "parent": root, "opacity": 255, "paint": {"kind": "group"}})),
            (msg_layer, json!({"id": msg_layer, "parent": msg_parent, "opacity": 255, "paint": active_paint.clone()})),
            (done_layer, json!({"id": done_layer, "parent": msg_parent, "opacity": 255, "paint": complete_paint})),
        ]);

        struct CaptureHost {
            layers: BTreeMap<u32, serde_json::Value>,
            batches: Vec<serde_json::Value>,
        }
        impl FileSystem for CaptureHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                Err(Error::NotFound)
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }
        impl HostServices for CaptureHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, payload: &[u8]) -> CoreResult<()> {
                self.batches.push(serde_json::from_slice(payload).unwrap());
                Ok(())
            }
            fn query_engine(&mut self, _: ClientId, query: EngineQuery) -> CoreResult<Vec<u8>> {
                let EngineQuery::Layer(id) = query else {
                    return Ok(b"null".to_vec());
                };
                Ok(serde_json::to_vec(self.layers.get(&id).unwrap_or(&serde_json::Value::Null)).unwrap())
            }
        }

        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "script/main.s".into(),
                canvas: [1280, 720],
                assets: BTreeMap::new(),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        let mut active_msg = message::Message::new(msg_layer, [1280, 720]);
        active_msg.created = true;
        let mut done_msg = message::Message::new(done_layer, [1280, 720]);
        done_msg.created = true;
        vm.objects.insert(
            "msg_active".into(),
            Object {
                kind: "msg".into(),
                thread: ThreadKind::Game,
                created: true,
                visible: true,
                layer: msg_parent,
                message: Some(active_msg),
                ..Default::default()
            },
        );
        vm.objects.insert(
            "msg_done".into(),
            Object {
                kind: "msg".into(),
                thread: ThreadKind::Game,
                created: true,
                visible: true,
                layer: 13,
                message: Some(done_msg),
                ..Default::default()
            },
        );

        let mut host = CaptureHost {
            layers,
            batches: Vec::new(),
        };
        let commands = vec![json!({
            "op": "copy_subtree",
            "source": root,
            "destination": 0x12000001u32,
            "rect": [0, 0, 1280, 720],
            "position": [0, 0]
        })];
        assert!(
            vm.capture_scene(&mut host, commands, 0x20000, single_thread_capture(ThreadKind::Game))
                .unwrap()
        );
        assert_eq!(host.batches.len(), 3);
        let bind_ops = host.batches[0]["layers"].as_array().unwrap();
        assert_eq!(bind_ops.len(), 1);
        assert_eq!(bind_ops[0]["op"], "set_paint");
        assert_eq!(bind_ops[0]["id"], msg_layer);
        let frozen: Paint = serde_json::from_value(bind_ops[0]["paint"].clone()).unwrap();
        let status = frozen.glyph_reveal_status().unwrap();
        assert!(status.complete);
        assert_eq!(status.visible, 2);
        assert_eq!(status.total, 2);

        assert_eq!(host.batches[1]["canvases"][0]["op"], "copy_subtree");

        let restore_ops = host.batches[2]["layers"].as_array().unwrap();
        assert_eq!(restore_ops.len(), 1);
        assert_eq!(restore_ops[0]["op"], "set_paint");
        assert_eq!(restore_ops[0]["id"], msg_layer);
        assert_eq!(restore_ops[0]["paint"], active_paint);
    }
}
