//! sys `r,label,file` (6D9434 -> request 8 -> 707F80 -> 707A30): reset the
//! engine and continue at `label` in `file` (defaults `@@reset` and
//! `startup.s`).
//!
//! 707A30 clears both readers (6D5D38), the object registry (5D395C), the
//! mixer (5C4490), the two effect lists (5D59E0) and the XML store, then
//! executes the jump on the game reader. SystemData (svar), registry
//! entries, read-line flags and process-wide strings belong to the engine
//! process and survive; host resources of every object are released.
use super::*;

impl QlieVm {
    pub(super) fn reset_engine(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        label: &str,
        file: &str,
    ) -> Result<()> {
        // Unwind any cross-thread game call before tearing down the paused
        // system host so each reader's capture canvases match its own ID space.
        self.unwind_cross_host(h.now_ms());
        // Screen-effect overlay flags are not stored per reader in HostContext;
        // remove any live overlay layer from either thread ID space safely.
        if std::mem::take(&mut self.colour_flash) {
            for base in [0x1000_0000u32, 0x1100_0000u32] {
                self.remove_layer_if_present(h, base + 4)?;
            }
        }
        if self.mosaic.take().is_some() {
            for base in [0x1000_0000u32, 0x1100_0000u32] {
                self.remove_layer_if_present(h, base + 3)?;
                self.remove_layer_if_present(h, base + 2)?;
            }
        }
        // A system pause holds the game graphic; bring it back so that its
        // objects and canvases are released with everything else.
        if let Some(saved) = self.suspended_host.take() {
            self.discard_system_objects(h)?;
            self.host_thread = ThreadKind::Game;
            self.restore_host_context(saved, h.now_ms());
        }
        self.host_thread = ThreadKind::Game;
        self.rule_fade = None;
        self.animated_fade = None;
        self.capture_waiting = false;
        self.effect_priority = 65535;
        self.destroy_thread_captures(h)?;
        // SystemData read/file logs live on the flog/llog singleton objects and
        // belong to the engine process; preserve their data across reset so the
        // following SystemData persistence pass cannot wipe them.
        let preserved_logs: Vec<(&str, bool, Vec<String>, BTreeMap<String, String>)> =
            ["flog", "llog"]
                .into_iter()
                .filter_map(|name| {
                    self.objects
                        .get(name)
                        .map(|o| (name, o.locked, o.lines.clone(), o.table.clone()))
                })
                .collect();
        let ids: Vec<String> = self.objects.keys().cloned().collect();
        for id in ids {
            if let Some(o) = self.objects.remove(&id) {
                self.free_object(h, o)?;
            }
        }
        if let Some((_, canvas, _)) = self.thread_image.take() {
            self.submit(h, json!({"canvases":[{"op":"destroy","id":canvas}]}))?;
        }
        if let Some(ticket) = self.audio_ticket.take() {
            h.release_audio(self.client, ticket)?;
        }
        if let Some((_, ticket)) = self.audio_seek.take() {
            h.release_audio_seek(self.client, ticket)?;
        }
        if let Some((ticket, _)) = self.audio_resource.take() {
            h.release_audio_resource_preparation(self.client, ticket)?;
        }
        self.rule_preparation.release(h, self.client)?;
        self.clear_gesture_guide(h)?;
        self.cancel_pending_nested_replace(h)?;
        self.reset_display_space_state();
        for (_, layer) in std::mem::take(&mut self.anchor_proxies) {
            self.remove_layer_if_present(h, layer)?;
        }
        let mut layers = Vec::new();
        if self.initialized {
            layers.push(json!({"op":"set_clock_paused","id":1,"paused":false}));
            layers.push(json!({"op":"set_visible","id":1,"visible":true}));
            layers.push(json!({"op":"set_solid_color","id":1,"color":[0,0,0,0]}));
        }
        if self.system_root {
            let system_root = self.root_layer_for(ThreadKind::System);
            layers.push(json!({"op":"set_visible","id":system_root,"visible":false}));
        }
        if !layers.is_empty() {
            self.submit(h, json!({"layers":layers}))?;
        }
        self.invalidate_save_cache(h, None)?;
        let label = if label.is_empty() { "@@reset" } else { label };
        let file = if !file.is_empty() {
            file
        } else if m.programs.contains_key("startup.s") {
            "startup.s"
        } else {
            self.config.script.as_str()
        };
        m.reset_to(file, label)?;
        let mut fresh = QlieVm::new(self.client, self.config.clone())?;
        std::mem::swap(&mut fresh.pool, &mut self.pool);
        fresh.text = std::mem::take(&mut self.text);
        fresh.pack_slots = std::mem::take(&mut self.pack_slots);
        fresh.bundle_cache = std::mem::take(&mut self.bundle_cache);
        fresh.bundle_cache_bytes = self.bundle_cache_bytes;
        fresh.blob_cache = std::mem::take(&mut self.blob_cache);
        fresh.blob_cache_bytes = self.blob_cache_bytes;
        fresh.image_cache = std::mem::take(&mut self.image_cache);
        fresh.image_cache_bytes = self.image_cache_bytes;
        fresh.image_cache_order = std::mem::take(&mut self.image_cache_order);
        fresh.published_image_refs = std::mem::take(&mut self.published_image_refs);
        fresh.hit_mask_plane_cache = std::mem::take(&mut self.hit_mask_plane_cache);
        fresh.hit_mask_plane_bytes = self.hit_mask_plane_bytes;
        fresh.hit_mask_plane_order = std::mem::take(&mut self.hit_mask_plane_order);
        fresh.random = self.random.take();
        fresh.math_random = self.math_random.take();
        fresh.system_data = std::mem::take(&mut self.system_data);
        fresh.registry = std::mem::take(&mut self.registry);
        fresh.read_lines = std::mem::take(&mut self.read_lines);
        fresh.global_strings = std::mem::take(&mut self.global_strings);
        fresh.boot_settings = self.boot_settings.take();
        fresh.unavailable = std::mem::take(&mut self.unavailable);
        fresh.api_calls = self.api_calls;
        fresh.frame_counter = self.frame_counter;
        fresh.id_counter = self.id_counter;
        // Layer, image and media identities stay unique for the host.
        fresh.next_layer = self.next_layer;
        fresh.next_image = self.next_image;
        fresh.media_ids = std::mem::take(&mut self.media_ids);
        fresh.initialized = self.initialized;
        fresh.system_root = self.system_root;
        fresh.script_clock = [h.now_ms(); 2];
        fresh.input = self.input.clone();
        fresh.input.buttons_pressed = 0;
        fresh.last_tick_ms = self.last_tick_ms;
        for (name, locked, lines, table) in preserved_logs {
            let layer = fresh.next_layer;
            fresh.next_layer = fresh
                .next_layer
                .checked_add(1)
                .context("QLIE layer id exhausted")?;
            fresh.objects.insert(
                name.into(),
                Object {
                    kind: name.into(),
                    layer,
                    gain: 1.,
                    locked,
                    lines,
                    table,
                    ..Default::default()
                },
            );
        }
        *self = fresh;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::{
        path::VfsPath,
        service::{EngineQuery, FileSystem, HostServices},
        state::{ClientId, Command},
        vm::{VmAdapter, VmYield},
        Result as CoreResult,
    };

    struct RecordingHost {
        now: u64,
        live_layers: BTreeSet<u32>,
        batches: Vec<serde_json::Value>,
    }
    impl RecordingHost {
        fn new(now: u64) -> Self {
            Self {
                now,
                live_layers: BTreeSet::from([1]),
                batches: Vec::new(),
            }
        }
        fn canvas_ops(&self) -> Vec<(String, u32)> {
            let mut out = Vec::new();
            for batch in &self.batches {
                if let Some(items) = batch.get("canvases").and_then(|v| v.as_array()) {
                    for item in items {
                        let op = item["op"].as_str().unwrap_or_default().to_owned();
                        let id = item
                            .get("id")
                            .or_else(|| item.get("layer"))
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as u32;
                        out.push((op, id));
                    }
                }
            }
            out
        }
        fn layer_ops(&self) -> Vec<(String, u32)> {
            let mut out = Vec::new();
            for batch in &self.batches {
                if let Some(items) = batch.get("layers").and_then(|v| v.as_array()) {
                    for item in items {
                        let op = item["op"].as_str().unwrap_or_default().to_owned();
                        let id = item
                            .get("id")
                            .or_else(|| item.get("layer").and_then(|l| l.get("id")))
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as u32;
                        out.push((op, id));
                    }
                }
            }
            out
        }
    }
    impl FileSystem for RecordingHost {
        fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
            unreachable!()
        }
        fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
            Ok(())
        }
    }
    impl HostServices for RecordingHost {
        fn now_ms(&self) -> u64 {
            self.now
        }
        fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
            Ok(())
        }
        fn submit_engine(&mut self, _: ClientId, _: u32, payload: &[u8]) -> CoreResult<()> {
            let batch: serde_json::Value = serde_json::from_slice(payload).unwrap();
            if let Some(items) = batch.get("layers").and_then(|v| v.as_array()) {
                for item in items {
                    match item["op"].as_str() {
                        Some("put") => {
                            if let Some(id) = item["layer"]["id"].as_u64() {
                                self.live_layers.insert(id as u32);
                            }
                        }
                        Some("remove") => {
                            if let Some(id) = item["id"].as_u64() {
                                self.live_layers.remove(&(id as u32));
                            }
                        }
                        _ => {}
                    }
                }
            }
            self.batches.push(batch);
            Ok(())
        }
        fn query_engine(&mut self, _: ClientId, query: EngineQuery) -> CoreResult<Vec<u8>> {
            match query {
                EngineQuery::Layer(id) => {
                    if self.live_layers.contains(&id) {
                        Ok(format!("{{\"id\":{id}}}").into_bytes())
                    } else {
                        Ok(b"null".to_vec())
                    }
                }
                _ => Ok(b"null".to_vec()),
            }
        }
    }

    fn make_vm(scripts: &[(&str, &[u8])], entry: &str) -> QlieVm {
        let mut programs = BTreeMap::new();
        let mut assets = BTreeMap::new();
        for &(name, src) in scripts {
            let key = crate::program::canonical(name).unwrap();
            programs.insert(
                key.clone(),
                Arc::new(crate::program::Program::parse(&key, src).unwrap()),
            );
            assets.insert(key.clone(), key);
        }
        let machine = Machine::new(programs, entry).unwrap();
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: entry.into(),
                canvas: [800, 600],
                assets,
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        vm.machine = Some(machine);
        vm.random = Some(animation_clock::RandomTable::new(7));
        vm.math_random = Some(core::array::from_fn(|_| {
            crysirror_core::random::Mt19937::new(7)
        }));
        vm.system_data.loaded = true;
        // Skip background SystemData disk writes in synthetic tests without storage.
        vm.system_data.foreign = true;
        vm.initialized = true;
        vm
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn native_system_data_is_applied_atomically_and_protected() {
        let mut vm = make_vm(&[("startup.s", b"@@top\n\t\\wait,1\n")], "startup.s");
        let mut machine = vm.machine.take().unwrap();
        vm.system_data = Default::default();
        let mut host = RecordingHost::new(0);
        let bytes = super::super::native_system_data::build_test_unicode_envelope(
            &[("Progress", crate::expression::Value::Int(42))], &[("Event", 3)],
            &[("Chapter", 7)], vm.save_key(),
        );
        let before = machine.shared_bank_state().unwrap();
        let mut corrupt = bytes.clone();
        corrupt[4] ^= 1;
        assert!(vm.apply_system_data(&mut host, &mut machine, &corrupt).is_err());
        assert_eq!(machine.shared_bank_state().unwrap(), before);
        assert!(!vm.system_data.foreign);
        vm.objects.remove("flog");
        let next = vm.next_layer;
        vm.next_layer = u32::MAX;
        assert!(vm.apply_system_data(&mut host, &mut machine, &bytes).is_err());
        assert_eq!(machine.shared_bank_state().unwrap(), before);
        assert!(!vm.objects.contains_key("flog"));
        vm.next_layer = next;
        assert!(vm.apply_system_data(&mut host, &mut machine, &bytes).unwrap());
        assert_eq!(machine.shared_bank_state().unwrap()["values"]["progress"],
            serde_json::to_value(crate::expression::Value::Int(42)).unwrap());
        assert_eq!(vm.objects["flog"].table["event"], "3");
        assert_eq!(vm.objects["llog"].table["chapter"], "7");
        assert!(vm.system_data.foreign);
    }

    #[test]
    fn system_data_boot_consumes_each_completion_once_in_either_order() {
        use std::sync::mpsc;
        use std::time::Duration;
        for data_first in [false, true] {
            let mut vm = make_vm(&[("startup.s", b"@@top\n\t\\wait,1\n")], "startup.s");
            let mut machine = vm.machine.take().unwrap();
            let mut host = RecordingHost::new(0);
            let line = ("startup.s".to_owned(), 17);
            vm.read_lines.insert(line.clone());
            let data = vm.system_data_bytes(&machine).unwrap();
            vm.read_lines.clear();
            let config: Vec<u8> = "\u{feff}MessageSpeed=7".encode_utf16()
                .flat_map(u16::to_le_bytes).collect();

            // A single FIFO worker guarantees that the first result is
            // available before the second job signals it has started.
            let pool = crysirror_tasks::TaskPool::new("qlie-boot-order", 1, 4).unwrap();
            let (first, second) = if data_first { (data, config) } else { (config, data) };
            let (started, ready) = mpsc::channel();
            let (resume, paused) = mpsc::channel();
            let timeout = Duration::from_secs(5);
            let early = pool.spawn(move |_| Ok(Some(first))).unwrap();
            let late = pool.spawn(move |_| {
                started.send(())?;
                paused.recv_timeout(timeout)?;
                Ok(Some(second))
            }).unwrap();
            ready.recv_timeout(timeout).unwrap();
            vm.system_data = if data_first {
                super::super::system_data::State::with_boot_tasks(early, late)
            } else {
                super::super::system_data::State::with_boot_tasks(late, early)
            };
            for _ in 0..3 {
                assert!(!vm.poll_system_data_boot(&mut host, &mut machine).unwrap());
                assert!(!vm.system_data.loaded);
                assert!(vm.read_lines.is_empty());
            }
            resume.send(()).unwrap();
            pool.spawn(|_| Ok(())).unwrap().wait().unwrap();
            assert!(vm.poll_system_data_boot(&mut host, &mut machine).unwrap());
            assert_eq!(vm.system_data.config.as_deref(), Some("MessageSpeed=7"));
            assert!(vm.read_lines.remove(&line));
            assert!(vm.poll_system_data_boot(&mut host, &mut machine).unwrap());
            assert!(vm.read_lines.is_empty(), "boot data applied twice");
        }
    }

    #[test]
    fn sys_reset_at_system_eof_resets_to_startup_without_halting() {
        let mut vm = make_vm(
            &[
                (
                    "startup.s",
                    b"@@Top\n\t\\svar,int,#boot_count\n\t\\svar,int,#did_reset\n\t\\cal,#boot_count=#boot_count+1\n\t\\thrd,1,\"@@!Reset\"\n@@Reset\n\t\\cal,#boot_count=#boot_count+1\n\t\\cal,#did_reset=1\n\t\\wait,100\n",
                ),
                (
                    "sysstartup.s",
                    b"@@!Top\n@@!Reset\n\t\\go,@@!Top,\"script/onreset.s\"\n",
                ),
                (
                    "script/onreset.s",
                    b"@@!Top\n\t\\scp,sys\n\t\\r\n",
                ),
            ],
            "startup.s",
        );
        // Simulate active Game capture canvases + clock and populated flog/llog logs.
        vm.capture = true;
        vm.second_capture = true;
        vm.effect_clock = true;
        vm.objects.insert(
            "flog".into(),
            Object {
                kind: "flog".into(),
                layer: 2,
                gain: 1.0,
                table: BTreeMap::from([("cg/item01.png".into(), "1".into())]),
                ..Default::default()
            },
        );
        vm.objects.insert(
            "llog".into(),
            Object {
                kind: "llog".into(),
                layer: 3,
                gain: 1.0,
                locked: true,
                table: BTreeMap::from([("scenario/ch01.s@@start".into(), "1".into())]),
                ..Default::default()
            },
        );
        vm.next_layer = 10;

        let mut host = RecordingHost::new(1000);
        host.live_layers.extend([0x1000_0001, 0x1100_0001]);

        let yielded = vm.step(&mut host, Default::default(), 64).unwrap();
        assert!(
            matches!(yielded, VmYield::WaitUntil(1001)),
            "expected reset yield, got {yielded:?}"
        );
        assert_eq!(vm.machine.as_ref().unwrap().thread_kind(), ThreadKind::Game);
        assert_eq!(vm.machine.as_ref().unwrap().frame.path, "startup.s");
        assert!(vm.suspended_host.is_none());
        assert!(!vm.system_input_active);
        assert!(!vm.capture);
        assert!(!vm.second_capture);
        assert!(!vm.effect_clock);
        assert_eq!(vm.script_clock, [1000, 1000]);
        assert!(vm.system_request.is_none());

        // Game capture surfaces and effect clock layer were cleaned up.
        let canvas_ops = host.canvas_ops();
        assert!(canvas_ops.contains(&("hide".into(), 0x1000_0000)));
        assert!(canvas_ops.contains(&("destroy".into(), 0x1000_0000)));
        assert!(canvas_ops.contains(&("hide".into(), 0x1000_0002)));
        assert!(canvas_ops.contains(&("destroy".into(), 0x1000_0002)));
        let layer_ops = host.layer_ops();
        assert!(layer_ops.contains(&("remove".into(), 0x1000_0001)));
        assert!(layer_ops.contains(&("set_visible".into(), 0x7000_0000)));

        // Persistent flog/llog data survived reset.
        assert_eq!(
            vm.objects["flog"].table.get("cg/item01.png").map(String::as_str),
            Some("1")
        );
        assert!(vm.objects["llog"].locked);
        assert_eq!(
            vm.objects["llog"]
                .table
                .get("scenario/ch01.s@@start")
                .map(String::as_str),
            Some("1")
        );

        // Next tick runs @@Reset on the fresh Game reader with svar intact.
        host.now = 1001;
        let yielded = vm.step(&mut host, Default::default(), 64).unwrap();
        assert!(!matches!(yielded, VmYield::Halted));
        let m = vm.machine.as_ref().unwrap();
        assert_eq!(m.value("#boot_count").unwrap(), Value::Int(2));
        assert_eq!(m.value("#did_reset").unwrap(), Value::Int(1));
    }

    #[test]
    fn sys_reset_does_not_fall_through_or_touch_missing_system_root() {
        let mut vm = make_vm(
            &[(
                "startup.s",
                b"@@Top\n\t\\svar,int,#fell\n\t\\svar,int,#did_reset\n\t\\scp,sys\n\t\\r\n@@Following\n\t\\cal,#fell=1\n\t\\wait,100\n@@Reset\n\t\\cal,#did_reset=1\n\t\\wait,100\n",
            )],
            "startup.s",
        );
        vm.last_frame_event = Some(500);
        vm.frame_event = Some(FrameEvent {
            depth: 0,
            wait: None,
            poll: None,
            scope: String::new(),
            selection: Vec::new(),
            scope_next: 0,
        });
        let mut host = RecordingHost::new(500);

        let yielded = vm.step(&mut host, Default::default(), 64).unwrap();
        assert!(matches!(yielded, VmYield::WaitUntil(501)));
        assert!(
            !host
                .layer_ops()
                .iter()
                .any(|(_, id)| *id == 0x7000_0000),
            "must not emit commands for uncreated system root layer"
        );
        assert!(vm.frame_event.is_none());

        host.now = 501;
        let yielded = vm.step(&mut host, Default::default(), 64).unwrap();
        assert!(!matches!(yielded, VmYield::Halted));
        let m = vm.machine.as_ref().unwrap();
        assert_eq!(m.value("#fell").unwrap(), Value::Int(0));
        assert_eq!(m.value("#did_reset").unwrap(), Value::Int(1));
    }

    #[test]
    fn sys_reset_explicit_target_non_reset_eof_request_and_sys_exit() {
        // Explicit target label & file on sys\r.
        let mut vm = make_vm(
            &[
                (
                    "startup.s",
                    b"@@Top\n\t\\svar,int,#mark\n\t\\scp,sys\n\t\\r,@@custom,\"other.s\"\n",
                ),
                ("other.s", b"@@custom\n\t\\cal,#mark=42\n\t\\wait,100\n"),
            ],
            "startup.s",
        );
        let mut host = RecordingHost::new(200);
        assert!(matches!(
            vm.step(&mut host, Default::default(), 64).unwrap(),
            VmYield::WaitUntil(201)
        ));
        host.now = 201;
        assert!(!matches!(
            vm.step(&mut host, Default::default(), 64).unwrap(),
            VmYield::Halted
        ));
        assert_eq!(
            vm.machine.as_ref().unwrap().value("#mark").unwrap(),
            Value::Int(42)
        );

        // Non-reset request (sys\rr) at EOF enters sysstartup.s instead of halting.
        let mut vm = make_vm(
            &[
                ("startup.s", b"@@Top\n\t\\svar,int,#sys_hit\n\t\\scp,sys\n\t\\rr\n"),
                ("sysstartup.s", b"@@!Reset\n\t\\cal,#sys_hit=9\n\t\\wait,100\n"),
            ],
            "startup.s",
        );
        let mut host = RecordingHost::new(300);
        let yielded = vm.step(&mut host, Default::default(), 64).unwrap();
        assert!(!matches!(yielded, VmYield::Halted));
        assert_eq!(vm.machine.as_ref().unwrap().thread_kind(), ThreadKind::System);
        assert_eq!(
            vm.machine.as_ref().unwrap().value("#sys_hit").unwrap(),
            Value::Int(9)
        );

        // sys\e halts immediately without executing trailing instructions.
        let mut vm = make_vm(
            &[(
                "startup.s",
                b"@@Top\n\t\\svar,int,#after_exit\n\t\\scp,sys\n\t\\e\n\t\\cal,#after_exit=1\n",
            )],
            "startup.s",
        );
        let mut host = RecordingHost::new(400);
        assert!(matches!(
            vm.step(&mut host, Default::default(), 64).unwrap(),
            VmYield::Halted
        ));
        assert_eq!(
            vm.machine.as_ref().unwrap().value("#after_exit").unwrap(),
            Value::Int(0)
        );
    }
}
