// SPDX-License-Identifier: MPL-2.0
//! Decode a local save on the VM worker. The current wait, menu, render
//! resources and audio remain live until the complete continuation resolves.
use super::*;
use runtime::globals::GlobalState;
use std::mem;

#[derive(Clone, Copy)]
pub(super) enum LocalSource<'s> {
    File(&'s OriginalLocalSaveEnvelope),
    Selection(&'s OriginalLocalSaveEnvelope),
    History(&'s runtime::LocalSaveSnapshot),
    Inner(&'s [u8]),
}

impl<'a> SceneVm<'a> {
    pub(super) fn apply_runtime_load(&mut self, source: LocalSource<'_>) -> Result<()> {
        let loaded_meta = match source {
            LocalSource::File(meta) | LocalSource::Selection(meta) => Some(meta),
            _ => None,
        };
        let flags = self.local_flag_count();
        // The native readers populate local fields in globals and the property
        // tables. Move the live owners aside instead of cloning stage objects,
        // read flags, system saves, messages or inner snapshot payloads.
        let mut staged = Box::<GlobalState>::default();
        let live = &self.ctx.globals;
        staged.script = live.script.clone();
        staged.change_display_mode_proc_cnt = live.change_display_mode_proc_cnt;
        let (dir, name) = loaded_meta.map_or((&live.append_dir, &live.append_name), |meta| {
            (&meta.append_dir, &meta.append_name)
        });
        staged.append_dir.clone_from(dir);
        staged.append_name.clone_from(name);
        // Package-relative indices are valid only in the saved append. Only
        // switch the image/audio roots after the saved call stack is valid.
        let old_package = (!live.append_dir.eq_ignore_ascii_case(dir)).then(|| {
            (
                self.ctx.scene_metadata.take(),
                self.scene_pck_cache.take(),
                self.scene_pck_append_dir.take(),
                mem::take(&mut self.scene_stream_cache),
                mem::take(&mut self.scene_name_resolve_cache),
                mem::take(&mut self.user_cmd_resolve_cache),
            )
        });
        let old_props = mem::take(&mut self.user_props);
        let old_scene_props = mem::take(&mut self.scene_user_props);
        let old_stack = mem::take(&mut self.scene_stack);
        mem::swap(&mut *staged, &mut self.ctx.globals);
        let parsed = self.decode_continuation(source, flags);
        mem::swap(&mut *staged, &mut self.ctx.globals);
        let (snapshot, stream, scene_no, resources) = match parsed {
            Ok(ready) => ready,
            Err(error) => {
                self.user_props = old_props;
                self.scene_user_props = old_scene_props;
                self.scene_stack = old_stack;
                if let Some(package) = old_package {
                    (
                        *self.ctx.scene_metadata.get_mut(),
                        self.scene_pck_cache,
                        self.scene_pck_append_dir,
                        self.scene_stream_cache,
                        self.scene_name_resolve_cache,
                        self.user_cmd_resolve_cache,
                    ) = package;
                }
                return Err(error.context(LoadRejected));
            }
        };
        drop((old_package, old_props, old_scene_props, old_stack));

        self.clear_selection_points();
        self.stacked_sel_point = None;
        self.ctx.local_save_snapshot = None;
        self.ctx.begin_runtime_load_apply();
        if let Some(meta) = loaded_meta {
            self.ctx
                .set_active_append(meta.append_dir.clone(), meta.append_name.clone());
        }
        install_local_fields(&mut self.ctx.globals, staged);
        self.call_cmd_names = self
            .scene_pck_cache
            .as_ref()
            .expect("validated scene package")
            .inc_cmd_name_map
            .clone();
        self.user_cmd_names = stream.scn_cmd_name_map.clone();
        self.stream = stream;
        self.int_stack = snapshot.int_stack;
        self.str_stack = snapshot.str_stack;
        self.element_points = snapshot.element_points;
        self.call_stack = snapshot.call_stack;
        self.current_scene_no = Some(scene_no);
        self.current_scene_name = Some(snapshot.scene_name);
        self.current_line_no = snapshot.line_no;
        self.ctx.current_scene_no = Some(scene_no as i64);
        self.ctx.current_scene_name = self.current_scene_name.clone();
        self.ctx.current_line_no = i64::from(snapshot.line_no);
        self.halted = false;
        self.delayed_ret_form = None;
        self.bind_local_resources(resources)?;
        self.restore_runtime_bindings_after_load();
        Ok(())
    }

    fn decode_continuation(
        &mut self,
        source: LocalSource<'_>,
        flags: usize,
    ) -> Result<(RuntimeDiskSnapshot, SceneStream<'a>, usize, LocalResources)> {
        let (local_stream, local_ex_stream): (&[u8], &[u8]) = match source {
            LocalSource::File(s) | LocalSource::Selection(s) => {
                (&s.local_stream, &s.local_ex_stream)
            }
            LocalSource::History(s) => (&s.local_stream, &s.local_ex_stream),
            LocalSource::Inner(bytes) => (bytes, &[]),
        };
        self.ensure_scene_pck_cache()?;
        let (mut snapshot, resources) = self.decode_local_stream(local_stream, flags)?;
        self.parse_original_local_ex_stream(local_ex_stream)?;
        let name = &snapshot.scene_name;
        let scene_no = self.ctx.lookup_scene_no(name)? as usize;
        let mut stream = self.cached_scene_stream(scene_no)?;
        // A save resumes directly at the lexer byte offset. No entry label or
        // command table from the previous menu participates in this jump.
        stream
            .set_prg_cntr(snapshot.pc as usize)
            .with_context(|| format!("saved position outside Siglus scene {name}"))?;
        snapshot.call_stack = self.restore_saved_scene_stack(snapshot.call_stack, name)?;
        if matches!(source, LocalSource::File(_))
            && let Some((target, z)) = self.syscom_scene_target("LOAD_AFTER_CALL")
        {
            self.farcall_target(&target, z)
                .with_context(|| format!("Siglus LOAD_AFTER_CALL {target},{z}"))?;
        }
        Ok((snapshot, stream, scene_no, resources))
    }

    fn bind_local_resources(&mut self, resources: LocalResources) -> Result<()> {
        let fog = &mut self.ctx.globals.fog_global;
        if fog.enabled {
            match self.ctx.images.load_g00(&fog.name, 0) {
                Ok(id) => fog.texture_image_id = Some(id),
                Err(err) => log::error!("load_local fog texture '{}' failed: {err}", fog.name),
            }
        }
        let g = &mut self.ctx.globals;
        g.g00buf = g
            .g00buf_names
            .iter()
            .map(|name| {
                name.as_deref()
                    .and_then(|file| self.ctx.images.load_g00(file, 0).ok())
            })
            .collect();
        if !resources.back_buttons.choices.is_empty() {
            runtime::forms::global::prepare_saved_stage_btnselitems(
                &mut self.ctx,
                0,
                resources.back_buttons,
            );
        }
        if !self.ctx.globals.selbtn.choices.is_empty() {
            runtime::forms::global::prepare_stage_btnselitems(&mut self.ctx);
        }
        self.restore_saved_sound(resources.sound)
    }

    // Wire-format tests have a local stream without the game's scene package.
    #[cfg(test)]
    pub(super) fn parse_original_local_stream(
        &mut self,
        bytes: &[u8],
    ) -> Result<RuntimeDiskSnapshot> {
        let (snapshot, resources) = self.decode_local_stream(bytes, self.local_flag_count())?;
        self.bind_local_resources(resources)?;
        Ok(snapshot)
    }
}

/// Only fields encoded by the local stream may replace live values. In
/// particular the player's global flag banks, settings and read flags survive.
fn install_local_fields(live: &mut GlobalState, saved: Box<GlobalState>) {
    live.int_lists.extend(saved.int_lists);
    live.str_lists.extend(saved.str_lists);
    macro_rules! transfer {
        ($dst:expr, $src:expr, $($field:ident),+ $(,)?) => {
            $($dst.$field = $src.$field;)+
        };
    }
    transfer!(
        live,
        saved,
        script,
        cg_table_off,
        current_mwnd_element,
        current_sel_mwnd_element,
        last_mwnd_element,
        current_mwnd_no,
        current_mwnd_stage_idx,
        current_sel_mwnd_no,
        current_sel_mwnd_stage_idx,
        last_mwnd_no,
        last_mwnd_stage_idx,
        local_real_time,
        local_game_time,
        local_wipe_time,
        local_flag_h,
        local_flag_i,
        local_flag_j,
        fog_global,
        counter_lists,
        frame_actions,
        frame_action_lists,
        g00buf_names,
        mask_lists,
        stage_forms,
        selbtn,
        screen_forms,
        pcm_event_lists,
        editbox_lists,
        focused_editbox,
        msgbk_forms,
    );
    let dst = &mut live.syscom;
    let src = saved.syscom;
    transfer!(
        dst,
        src,
        current_save_scene_title,
        current_save_message,
        current_save_full_message,
        syscom_menu_disable,
        mwnd_btn_disable_all,
        mwnd_btn_touch_disable,
        mwnd_btn_disable,
        replay_koe,
        local_extra_switch,
        local_extra_mode,
        local_extra_switches,
        local_extra_modes,
        sel_save_stock_stream,
        inner_save_exists,
        inner_save_streams,
        sel_save_ids,
    );
    // Only the caller knows the matching child table. Never associate the
    // previous scene's children with new slots at the same numeric indices.
    dst.bind_inner_selections(&[]);
    // The local menu record stores availability, not the current on/off state.
    macro_rules! availability {
        ($($field:ident),+ $(,)?) => {
            $(dst.$field.exist = src.$field.exist;
              dst.$field.enable = src.$field.enable;)+
        };
    }
    availability!(
        read_skip,
        unread_skip,
        auto_skip,
        auto_mode,
        hide_mwnd,
        msg_back,
        save_feature,
        load_feature,
        return_to_sel,
        config_feature,
        manual_feature,
        version_feature,
        return_to_menu,
        end_game,
        cancel_feature
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_vm::vm::command_dispatch_tests::test_vm;

    fn fixture() -> Result<SceneVm<'static>> {
        program(&[0x16; 4], &[], &[])
    }

    fn program(code: &[u8], labels: &[u32], z_labels: &[u32]) -> Result<SceneVm<'static>> {
        let mut vm = test_vm();
        // Uncompressed one-scene pack. A saved continuation needs only
        // its byte offset, even if there are no startup labels.
        let mut header = [0u32; 33];
        header[0] = 132;
        for i in (1..33).step_by(2) {
            header[i] = 132;
        }
        header[2] = code.len() as u32;
        header[7] = 132 + header[2];
        header[8] = labels.len() as u32;
        header[9] = header[7] + 4 * header[8];
        header[10] = z_labels.len() as u32;
        let len = header[9] + 4 * header[10];
        let mut pack = [92u32]
            .into_iter()
            .chain([0; 12])
            .chain([92, 1, 100, 1, 110, 1, 118, 1, 0, 0, 0, 5])
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        pack.extend("entry".encode_utf16().flat_map(u16::to_le_bytes));
        pack.extend(
            [0u32, len]
                .into_iter()
                .chain(header)
                .flat_map(u32::to_le_bytes),
        );
        pack.extend_from_slice(code);
        pack.extend(
            labels
                .iter()
                .chain(z_labels)
                .flat_map(|word| word.to_le_bytes()),
        );
        let pack = ScenePck::load_lazy_from_bytes(pack, &ScenePckDecodeOptions::default())?;
        vm.ctx.install_scene_metadata("", &pack)?;
        vm.install_initial_scene_pck(pack, String::new());
        vm.current_scene_name = Some("entry".into());
        vm.current_scene_no = Some(0);
        vm.current_line_no = 71;
        Ok(vm)
    }

    #[test]
    fn indexed_call_banks_select_the_caller_before_and_after_load() -> Result<()> {
        use crate::native_vm::runtime::forms::codes::{
            ELM_ARRAY, ELM_CALL_K, ELM_CALL_L, ELM_GLOBAL_CALL, ELM_GLOBAL_CUR_CALL,
            ELM_INTLIST_SETS, FM_CALLLIST,
        };
        let mut code = vec![CD_GOSUB];
        code.extend([0u8; 8]);
        code.extend([0x16, CD_RETURN, 0, 0, 0, 0]);
        let mut live = program(&code, &[10], &[])?;
        live.stream = live.cached_scene_stream(0)?;
        live.call_stack[0].int_args[0] = 11;
        live.call_stack[0].str_args[0] = "outer".into();
        assert!(live.step_inner(true)?);
        live.call_stack[1].int_args[0] = 22;
        live.call_stack[1].str_args[0] = "inner".into();
        let saved = live.build_original_local_stream_at(10);
        let mut restored = program(&code, &[10], &[])?;
        restored.apply_runtime_load(LocalSource::Inner(&saved))?;
        let bank = |root, depth, member| vec![root, ELM_ARRAY, depth, member, ELM_ARRAY, 0];
        for vm in [&mut live, &mut restored] {
            for root in [FM_CALLLIST, ELM_GLOBAL_CALL] {
                vm.exec_property(bank(root, 1, ELM_CALL_L))?;
                assert_eq!(vm.pop_int()?, 11);
                vm.exec_property(bank(root, 0, ELM_CALL_K))?;
                assert_eq!(vm.pop_str()?, "inner");
                assert!(
                    vm.exec_assign(bank(root, 2, ELM_CALL_L), 1, Value::Int(-1))
                        .is_err()
                );
            }
            vm.exec_assign(bank(ELM_GLOBAL_CALL, 1, ELM_CALL_L), 1, Value::Int(33))?;
            vm.exec_command(
                bank(FM_CALLLIST, 1, ELM_CALL_K),
                1,
                vm.cfg.fm_void,
                &mut vec![Value::Str("changed".into())],
            )?;
            vm.exec_command(
                vec![ELM_GLOBAL_CALL, ELM_ARRAY, 1, ELM_CALL_L, ELM_INTLIST_SETS],
                0,
                vm.cfg.fm_void,
                &mut vec![Value::Int(1), Value::Int(44)],
            )?;
            vm.exec_property(vec![ELM_GLOBAL_CUR_CALL, ELM_CALL_L, ELM_ARRAY, 0])?;
            assert_eq!(vm.pop_int()?, 22);
            assert_eq!(vm.call_stack[1].str_args[0], "inner");
            assert_eq!(vm.call_stack[1].int_args[1], 0);
            assert!(vm.step_inner(true)?);
            assert_eq!(vm.pop_int()?, 0);
            assert_eq!(vm.call_stack.len(), 1);
            assert_eq!(&vm.call_stack[0].int_args[..2], &[33, 44]);
            assert_eq!(vm.call_stack[0].str_args[0], "changed");
        }
        Ok(())
    }

    #[test]
    fn label_return_keeps_the_value_for_a_local_user_command() -> Result<()> {
        let mut vm = program(&[CD_RETURN, 0, 0, 0, 0], &[], &[])?;
        vm.stream = vm.cached_scene_stream(0)?;
        vm.enter_current_scene_user_cmd_proc_at_offset(0, vm.cfg.fm_label, &[], false, false)?;
        vm.exec_return(vec![Value::Int(42)])?;
        assert_eq!(vm.pop_int()?, 42);
        Ok(())
    }

    #[test]
    fn bad_proc_offset_preserves_caller_and_arguments() -> Result<()> {
        let mut vm = program(&[CD_RETURN, 0, 0, 0, 0], &[], &[])?;
        vm.stream = vm.cached_scene_stream(0)?;
        let old_form = vm.call_stack[0].ret_form;
        assert!(
            vm.enter_current_scene_user_cmd_proc_at_offset(
                6,
                vm.cfg.fm_str,
                &[Value::Int(17)],
                false,
                true
            )
            .is_err()
        );
        assert_eq!(vm.call_stack.len(), 1);
        assert_eq!(vm.call_stack[0].ret_form, old_form);
        assert!(vm.int_stack.is_empty());
        Ok(())
    }

    #[test]
    fn same_scene_farcall_inside_gosub_retains_its_own_boundary_on_load() -> Result<()> {
        for opcode in [CD_GOSUB, CD_GOSUBSTR] {
            let mut code = vec![opcode];
            code.extend([0u8; 8]); // label 0, no arguments
            code.push(0x16);
            code.extend([CD_RETURN, 0, 0, 0, 0]);
            let mut live = program(&code, &[10], &[15])?;
            live.stream = live.cached_scene_stream(0)?;
            assert!(live.step_inner(true)?);
            assert_eq!(live.stream.get_prg_cntr(), 10);
            live.current_line_no = 123;
            live.farcall_scene_name_ex("entry", 0, live.cfg.fm_int, false, &[])?;
            assert!(live.at_cross_scene_return_boundary());
            let saved = live.build_original_local_stream_at(15);
            let mut restored = program(&code, &[10], &[15])?;
            restored.apply_runtime_load(LocalSource::Inner(&saved))?;

            for vm in [&mut live, &mut restored] {
                // Like the live call, reaching scene EOF returns to the
                // subroutine. Its explicit RETURN then goes to the main line.
                assert!(vm.step_inner(true)?);
                assert_eq!((vm.stream.get_prg_cntr(), vm.current_line_no), (10, 123));
                assert_eq!(vm.pop_int()?, 0);
                assert!(vm.step_inner(true)?);
                assert_eq!((vm.stream.get_prg_cntr(), vm.current_line_no), (9, 71));
                if opcode == CD_GOSUB {
                    assert_eq!(vm.pop_int()?, 0);
                } else {
                    assert_eq!(vm.pop_str()?, "");
                }
                assert_eq!(vm.call_stack.len(), 1);
                assert!(vm.scene_stack.is_empty());
                assert!(vm.int_stack.is_empty() && vm.str_stack.is_empty());
            }
        }
        Ok(())
    }

    #[test]
    fn inline_command_restores_the_entire_native_caller_record() -> Result<()> {
        let mut vm = program(&[CD_RETURN, 0, 0, 0, 0], &[], &[])?;
        vm.stream = vm.cached_scene_stream(0)?;
        vm.stream.set_prg_cntr(5)?;
        let caller = &mut vm.call_stack[0];
        caller.return_scene_no = Some(17);
        caller.return_scene_name = Some("outer".into());
        caller.return_line_no = 420;
        caller.return_pc = 3;
        caller.ret_form = vm.cfg.fm_str;
        let record = |vm: &SceneVm<'_>| {
            let mut writer = crate::native_vm::original_save::OriginalStreamWriter::new();
            vm.write_cpp_call_frame(&mut writer, &vm.call_stack[0]);
            writer.into_inner()
        };
        let before = record(&vm);
        vm.run_user_cmd_inline_at_offset("inner", 0, 5, None, None, vm.cfg.fm_void, &[], false)?;
        assert_eq!(vm.call_stack.len(), 1);
        assert_eq!(vm.call_stack[0].return_scene_no, Some(17));
        assert_eq!(record(&vm), before);
        Ok(())
    }

    #[test]
    fn bad_gosub_target_does_not_install_a_phantom_callee() -> Result<()> {
        for opcode in [CD_GOSUB, CD_GOSUBSTR] {
            let mut code = vec![opcode];
            code.extend([0u8; 8]);
            let mut vm = program(&code, &[10], &[])?;
            vm.stream = vm.cached_scene_stream(0)?;
            let old_pc = vm.call_stack[0].return_pc;
            let old_form = vm.call_stack[0].ret_form;
            assert!(vm.step_inner(true).is_err());
            assert_eq!(vm.call_stack.len(), 1);
            assert_eq!(vm.call_stack[0].return_pc, old_pc);
            assert_eq!(vm.call_stack[0].ret_form, old_form);
        }
        Ok(())
    }

    #[test]
    fn unbound_object_members_fail_without_dispatching_to_the_same_slot() -> Result<()> {
        use crate::native_vm::runtime::forms::codes::{ELM_OBJECT_SET_POS, FM_OBJECT};
        let mut code = vec![CD_DEC_PROP];
        code.extend(FM_OBJECT.to_le_bytes());
        code.extend([0u8; 4]);
        code.push(CD_ARG);
        let mut vm = program(&code, &[], &[])?;
        vm.stream = vm.cached_scene_stream(0)?;
        assert!(vm.step_inner(true)?);
        let mut chain = SceneVm::call_prop_element(0);
        chain.push(ELM_OBJECT_SET_POS);
        assert!(vm.exec_property(chain.clone()).is_err());
        assert!(vm.exec_assign(chain.clone(), 1, Value::Int(0)).is_err());
        assert!(
            vm.exec_command(chain, 0, vm.cfg.fm_void, &mut vec![])
                .is_err()
        );
        assert!(vm.int_stack.is_empty() && vm.element_points.is_empty());
        Ok(())
    }

    #[test]
    fn object_and_frame_action_arguments_keep_their_targets_across_save_load() -> Result<()> {
        use crate::native_vm::runtime::forms::codes::{
            ELM_ARRAY, ELM_FRAMEACTION_COUNTER, ELM_GLOBAL_FRONT, ELM_OBJECT_FRAME_ACTION_CH,
            ELM_OBJECT_SET_POS, ELM_STAGE_OBJECT, FM_FRAMEACTION, FM_OBJECT,
        };
        let mut code = vec![];
        for (index, form) in [FM_FRAMEACTION, FM_OBJECT, constants::fm::INT]
            .into_iter()
            .enumerate()
        {
            code.push(CD_DEC_PROP);
            code.extend(form.to_le_bytes());
            code.extend((index as i32).to_le_bytes());
        }
        code.push(CD_ARG);
        code.extend([CD_RETURN, 0, 0, 0, 0]);
        let mut live = program(&code, &[], &[])?;
        live.stream = live.cached_scene_stream(0)?;
        let obj = vec![ELM_GLOBAL_FRONT, ELM_STAGE_OBJECT, ELM_ARRAY, 1];
        let mut action = obj.clone();
        action.extend([ELM_OBJECT_FRAME_ACTION_CH, ELM_ARRAY, 2]);
        let args =
            SceneVm::make_frame_action_call_args(Some(&action), Some(&obj), &[Value::Int(500)]);
        live.enter_current_scene_user_cmd_proc_at_offset(0, live.cfg.fm_void, &args, false, true)?;
        for _ in 0..4 {
            assert!(live.step_inner(false)?);
        }
        let bytes = live.build_original_local_stream_at(live.stream.get_prg_cntr());
        let mut restored = program(&code, &[], &[])?;
        restored.apply_runtime_load(LocalSource::Inner(&bytes))?;
        for vm in [&mut live, &mut restored] {
            let props = &vm.call_stack.last().unwrap().user_props;
            for (index, chain, member) in [
                (0, &action, ELM_FRAMEACTION_COUNTER),
                (1, &obj, ELM_OBJECT_SET_POS),
            ] {
                assert_eq!(&props[index].element, chain);
                let mut expected = chain.clone();
                expected.push(member);
                assert_eq!(
                    vm.compose_call_prop_tail(&props[index], &[member])?,
                    Some(expected)
                );
            }
            assert!(matches!(props[2].value, CallPropValue::Int(500)));
            assert!(vm.int_stack.is_empty() && vm.element_points.is_empty());
        }
        Ok(())
    }

    #[test]
    fn inner_copy_keeps_the_candidate_from_the_savepoint_until_drop() -> Result<()> {
        let mut vm = fixture()?;
        vm.build_local_save_snapshot_at(1);
        vm.record_selection_point(true);
        let first = vm.stacked_sel_point.clone().unwrap();
        vm.build_local_save_snapshot_at(2);
        let stream = vm.build_original_local_stream_at(2);
        // Changes after the savepoint must not leak into the copied slot.
        vm.record_selection_point(true);
        assert_eq!(vm.build_original_local_stream_at(2), stream);
        let live = vm.stacked_sel_point.clone().unwrap();
        assert!(!Arc::ptr_eq(&live, &first));
        assert!(vm.perform_runtime_save_request(RuntimeSaveRequest {
            kind: RuntimeSaveKind::Inner,
            index: 0,
        })?);
        let sys = &mut vm.ctx.globals.syscom;
        assert!(sys.copy_inner_stream(0, 3));
        assert!(sys.clear_inner_stream(0));
        assert!(sys.selection_envelopes(&[], &[]).is_empty());
        let req = RuntimeLoadRequest {
            kind: RuntimeSaveKind::Inner,
            index: 3,
        };
        sys.inner_save_streams[3] = vec![1];
        assert!(vm.perform_runtime_load_request(req).is_err());
        assert!(Arc::ptr_eq(vm.stacked_sel_point.as_ref().unwrap(), &live));
        vm.ctx.globals.syscom.inner_save_streams[3] = stream;
        vm.perform_runtime_load_request(req)?;
        assert_eq!(vm.stream.get_prg_cntr(), 2);
        assert!(!vm.has_sel_point());
        assert!(Arc::ptr_eq(vm.stacked_sel_point.as_ref().unwrap(), &first));
        vm.exec_builtin_global_control(constants::elm_value::GLOBAL_DROP_SELPOINT, 0, &[])?;
        assert!(vm.stacked_sel_point.is_none());
        assert!(vm.restore_last_sel_point()?);
        assert_eq!(vm.stream.get_prg_cntr(), 1);
        Ok(())
    }

    fn inner_save(vm: &mut SceneVm<'_>, index: usize) -> Result<()> {
        assert!(vm.perform_runtime_save_request(RuntimeSaveRequest {
            kind: RuntimeSaveKind::Inner,
            index,
        })?);
        Ok(())
    }

    fn inner_load(vm: &mut SceneVm<'_>, index: usize) -> Result<()> {
        vm.perform_runtime_load_request(RuntimeLoadRequest {
            kind: RuntimeSaveKind::Inner,
            index,
        })
    }

    #[test]
    fn nested_slots_keep_distinct_choices_with_the_same_time_id() -> Result<()> {
        for target in [1, 2] {
            let mut vm = fixture()?;
            for pc in 1..=2 {
                vm.clear_selection_points();
                vm.build_local_save_snapshot_at(pc);
                vm.ctx.local_save_snapshot.as_mut().unwrap().save_id = [7; 7];
                vm.record_selection_point(false);
                vm.build_local_save_snapshot_at(0);
                inner_save(&mut vm, pc)?;
            }
            vm.clear_selection_points();
            vm.build_local_save_snapshot_at(3);
            // Mutations made between SAVEPOINT and INNER_SAVE must not
            // change the bindings frozen alongside the serialized streams.
            assert!(vm.ctx.globals.syscom.copy_inner_stream(1, 2));
            assert!(vm.ctx.globals.syscom.clear_inner_stream(1));
            inner_save(&mut vm, 6)?;
            assert!(vm.ctx.globals.syscom.copy_inner_stream(6, 7));
            assert!(vm.ctx.globals.syscom.clear_inner_stream(6));
            inner_load(&mut vm, 7)?;
            assert_eq!(vm.stream.get_prg_cntr(), 3);
            assert!(!vm.has_sel_point());
            inner_load(&mut vm, target)?;
            assert_eq!(vm.stream.get_prg_cntr(), 0);
            assert!(vm.restore_last_sel_point()?);
            assert_eq!(vm.stream.get_prg_cntr(), target);
            assert!(!vm.has_sel_point());
        }
        Ok(())
    }

    #[test]
    fn selection_return_uses_the_inner_slot_bindings_at_the_saved_instruction() -> Result<()> {
        let mut vm = fixture()?;
        vm.build_local_save_snapshot_at(1);
        vm.record_selection_point(true);
        vm.build_local_save_snapshot_at(2);
        inner_save(&mut vm, 0)?;
        vm.stacked_sel_point = None;
        vm.build_local_save_snapshot_at(3);
        vm.record_selection_point(false);
        let decision = vm.sel_point_stack[0].clone();
        let native_bytes = decision.to_bytes();
        // Only native fields cross the file boundary.
        assert_eq!(
            OriginalLocalSaveEnvelope::from_bytes(&native_bytes)?.to_bytes(),
            native_bytes
        );
        assert!(vm.ctx.globals.syscom.clear_inner_stream(0));
        vm.build_local_save_snapshot_at(0);
        inner_save(&mut vm, 0)?;
        assert!(vm.restore_last_sel_point()?);
        assert_eq!(vm.stream.get_prg_cntr(), 3);
        assert!(!vm.has_sel_point());
        inner_load(&mut vm, 0)?;
        assert_eq!(vm.stream.get_prg_cntr(), 2);
        vm.exec_builtin_global_control(constants::elm_value::GLOBAL_DROP_SELPOINT, 0, &[])?;
        assert!(vm.restore_last_sel_point()?);
        assert_eq!(vm.stream.get_prg_cntr(), 1);
        Ok(())
    }

    fn append_history_message(vm: &mut SceneVm<'_>, line: i64) -> Result<bool> {
        let key = vm.ctx.ids.form_global_msgbk;
        let history = vm.ctx.globals.msgbk_forms.entry(key).or_default();
        history.set_history_cnt_max(4);
        history.next();
        history.add_msg("test", "", 0, line);
        let row = history.history_last_pos;
        vm.ctx.request_auto_savepoint();
        vm.drain_runtime_save_load_requests()?;
        Ok(vm.ctx.globals.msgbk_forms[&key].history[row].save_id_check_flag)
    }

    #[test]
    fn backlog_interval_survives_a_jump_across_a_wrapped_ring() -> Result<()> {
        let mut vm = fixture()?;
        vm.ctx.tables.gameexe = Some(crate::native_assets::gameexe::GameexeConfig::from_text(
            "#MESSAGE_BACK_SAVE.CNT=4\n#MESSAGE_BACK_SAVE.INTERVAL=2\n#MSGBK.HISTORY_CNT=4\n",
        ));
        for line in 1..=7 {
            assert_eq!(append_history_message(&mut vm, line)?, line % 2 == 1);
        }
        // The third snapshot already contains message five. Its first
        // instruction resumes after that message's text command.
        vm.restore_backlog_point(3)?;
        assert!(vm.ctx.backlog.contains(2));
        assert!(!vm.ctx.backlog.contains(4));
        assert!(!append_history_message(&mut vm, 6)?);
        assert!(append_history_message(&mut vm, 7)?);
        assert_eq!(vm.ctx.globals.script.msg_back_save_cntr, 7);
        Ok(())
    }

    #[test]
    fn backlog_interval_is_in_the_saved_stream_even_between_points() -> Result<()> {
        for line in 1..=4 {
            let mut vm = fixture()?;
            vm.ctx.tables.gameexe = Some(crate::native_assets::gameexe::GameexeConfig::from_text(
                "#MESSAGE_BACK_SAVE.CNT=4\n#MESSAGE_BACK_SAVE.INTERVAL=3\n#MSGBK.HISTORY_CNT=4\n",
            ));
            for i in 1..=line {
                append_history_message(&mut vm, i)?;
            }
            inner_save(&mut vm, 0)?;
            append_history_message(&mut vm, line + 1)?;
            inner_load(&mut vm, 0)?;
            assert_eq!(vm.ctx.globals.script.msg_back_save_cntr, line);
            assert_eq!(append_history_message(&mut vm, line + 1)?, line % 3 == 0);
        }
        Ok(())
    }

    #[test]
    fn history_rewind_restores_nested_pending_choice_without_publishing_it() -> Result<()> {
        let mut vm = fixture()?;
        vm.ctx.tables.gameexe = Some(crate::native_assets::gameexe::GameexeConfig::from_text(
            "#MESSAGE_BACK_SAVE.CNT=2\n",
        ));
        vm.build_local_save_snapshot_at(1);
        vm.record_selection_point(true);
        vm.build_local_save_snapshot_at(2);
        inner_save(&mut vm, 0)?;
        vm.stacked_sel_point = None;
        vm.build_local_save_snapshot_at(3);
        inner_save(&mut vm, 4)?;
        assert!(vm.ctx.globals.syscom.clear_inner_stream(0));
        let history = vm
            .ctx
            .globals
            .msgbk_forms
            .entry(vm.ctx.ids.form_global_msgbk)
            .or_default();
        history.history_cnt = 1;
        history.history_last_pos = 0;
        history.new_msg_flag = false;
        let point = vm.ctx.advance_backlog_interval().unwrap();
        vm.build_local_save_snapshot_at(0);
        vm.ctx.capture_backlog_point(point);
        assert!(vm.ctx.globals.syscom.clear_inner_stream(4));
        vm.restore_backlog_point(1)?;
        assert!(!vm.has_sel_point());
        inner_load(&mut vm, 4)?;
        assert_eq!(vm.stream.get_prg_cntr(), 3);
        assert!(vm.stacked_sel_point.is_none());
        inner_load(&mut vm, 0)?;
        assert_eq!(vm.stream.get_prg_cntr(), 2);
        assert!(!vm.has_sel_point());
        assert!(vm.stacked_sel_point.is_some());
        vm.exec_builtin_global_control(constants::elm_value::GLOBAL_DROP_SELPOINT, 0, &[])?;
        assert!(vm.restore_last_sel_point()?);
        assert_eq!(vm.stream.get_prg_cntr(), 1);
        Ok(())
    }

    #[test]
    fn repeated_returns_follow_stream_references_live_and_from_a_flat_file() -> Result<()> {
        let mut live = fixture()?;
        for pc in 1..=3 {
            live.build_local_save_snapshot_at(pc);
            // Different decisions can share a wall-clock millisecond.
            live.ctx.local_save_snapshot.as_mut().unwrap().save_id = [1; 7];
            live.record_selection_point(pc == 2);
            if pc == 2 {
                let stacked = live.stacked_sel_point.take().unwrap();
                live.set_selection_point(stacked);
            }
        }
        live.build_local_save_snapshot_at(0);
        let snapshot = live.ctx.local_save_snapshot.as_ref().unwrap();
        let mut env = OriginalLocalSaveEnvelope::from_slot_with_streams(
            &Default::default(),
            snapshot.local_stream.clone(),
            snapshot.local_ex_stream.clone(),
        );
        env.sel_saves = snapshot.sel_saves.clone();
        assert_eq!(env.sel_saves.len(), 3);
        assert!(env.sel_saves.iter().all(|child| child.sel_saves.is_empty()));
        let mut cold = fixture()?;
        let env = OriginalLocalSaveEnvelope::from_bytes(&env.to_bytes())?;
        cold.apply_runtime_load(LocalSource::File(&env))?;
        cold.load_selection_points(&env.sel_saves, None);
        for mut vm in [live, cold] {
            for pc in (1..=3).rev() {
                assert_eq!(vm.ctx.globals.syscom.sel_save_ids.len(), 1);
                assert!(vm.restore_last_sel_point()?);
                assert_eq!(vm.stream.get_prg_cntr(), pc);
                let snapshot = vm.ctx.local_save_snapshot.as_ref().unwrap();
                assert_eq!(snapshot.sel_saves.len(), pc - 1);
            }
            assert!(!vm.has_sel_point());
            assert!(!vm.restore_last_sel_point()?);
        }
        Ok(())
    }

    #[test]
    fn invalid_continuation_leaves_live_menu_and_checkpoints_intact() -> Result<()> {
        let mut vm = fixture()?;
        vm.int_stack.push(42);
        vm.ctx.globals.script.font_name = "live".into();
        vm.ctx.globals.local_flag_h = vec![444];
        vm.ctx.globals.syscom.menu_open = true;
        vm.ctx.globals.syscom.current_save_scene_title = "menu".into();
        vm.ctx.globals.syscom.inner_save_streams = vec![vec![8, 9]];
        vm.ctx.globals.syscom.inner_save_exists = true;
        vm.ctx.globals.g00buf_names = vec![Some("live".into())];
        vm.ctx.wait.system_modal = true;
        vm.build_local_save_snapshot();
        vm.record_selection_point(false);
        vm.record_selection_point(true);
        let point = vm.sel_point_stack[0].clone();
        let stacked = vm.stacked_sel_point.clone().unwrap();
        let slot = vm
            .ctx
            .local_save_snapshot
            .as_ref()
            .unwrap()
            .local_stream
            .clone();
        let mut saved = fixture()?;
        saved.current_line_no = 99;
        saved.ctx.globals.script.font_name = "saved".into();
        saved.int_stack.push(55);
        let good = saved.build_original_local_stream_at(2);
        let mut broken = vec![
            (good[..good.len() - 1].to_vec(), ""),
            (
                saved.build_original_local_stream_at(5),
                "saved position outside",
            ),
        ];
        saved.call_stack.push(saved.scene_base_call());
        for (kind, caller, pc, reason) in [
            (2, "absent", 0, "saved caller scene not found"),
            (1, "entry", 5, "saved return outside"),
            (3, "entry", 7, "saved return outside"),
        ] {
            saved.call_stack[0].return_scene_name = Some(caller.into());
            saved.call_stack[0].return_pc = pc;
            saved.call_stack[1].call_type = kind;
            broken.push((saved.build_original_local_stream_at(2), reason));
        }
        for (bytes, reason) in broken {
            let err = vm
                .apply_runtime_load(LocalSource::Inner(&bytes))
                .unwrap_err();
            assert!(format!("{err:#}").contains(reason), "{err:#}");
            assert_eq!(vm.current_line_no, 71);
            assert_eq!(vm.stream.get_prg_cntr(), 0);
            assert_eq!(vm.int_stack, [42]);
            assert_eq!(vm.call_stack.len(), 1);
            assert!(vm.ctx.wait.system_modal && vm.ctx.globals.syscom.menu_open);
            assert_eq!(vm.ctx.globals.script.font_name, "live");
            assert_eq!(vm.ctx.globals.local_flag_h, [444]);
            assert_eq!(vm.ctx.globals.syscom.current_save_scene_title, "menu");
            assert_eq!(vm.ctx.globals.syscom.inner_stream(0), Some(&[8, 9][..]));
            assert_eq!(vm.ctx.globals.g00buf_names[0].as_deref(), Some("live"));
            assert_eq!(
                vm.ctx.local_save_snapshot.as_ref().unwrap().local_stream,
                slot
            );
            assert!(Arc::ptr_eq(&vm.sel_point_stack[0], &point));
            assert!(Arc::ptr_eq(
                vm.stacked_sel_point.as_ref().unwrap(),
                &stacked
            ));
        }

        vm.apply_runtime_load(LocalSource::Inner(&good))?;
        assert_eq!(vm.current_line_no, 99);
        assert_eq!(vm.stream.get_prg_cntr(), 2);
        assert_eq!(vm.int_stack, [55]);
        assert!(!vm.ctx.wait.system_modal && !vm.ctx.globals.syscom.menu_open);
        assert!(vm.sel_point_stack.is_empty() && vm.stacked_sel_point.is_none());
        assert_eq!(vm.ctx.globals.script.font_name, "saved");
        Ok(())
    }

    #[test]
    fn rejected_append_restores_package_and_only_file_loads_require_post_load_scene() -> Result<()>
    {
        use crate::native_assets::gameexe::GameexeConfig;
        let dir = tempfile::tempdir()?;
        let mut vm = fixture()?;
        vm.ctx.project_dir = dir.path().to_path_buf();
        let previous = vm.ctx.scene_metadata()?;
        let pack = vm.scene_pck_cache.as_ref().unwrap().buf.clone();
        vm.ensure_scene_stream_cached(0)?;
        std::fs::create_dir(dir.path().join("extra"))?;
        std::fs::write(dir.path().join("extra/Scene.pck"), &**pack)?;
        let mut meta = OriginalLocalSaveEnvelope::from_slot_with_streams(
            &Default::default(),
            vm.build_original_local_stream_at(1),
            Vec::new(),
        );
        meta.append_dir = "extra".into();
        meta.append_name = "test".into();
        vm.ctx.tables.gameexe = Some(GameexeConfig::from_text("#LOAD_AFTER_CALL=\"entry\",12\n"));
        let err = vm.apply_runtime_load(LocalSource::File(&meta)).unwrap_err();
        assert!(
            err.is::<LoadRejected>() && format!("{err:#}").contains("LOAD_AFTER_CALL entry,12"),
            "{err:#}"
        );
        assert!(Arc::ptr_eq(&previous, &vm.ctx.scene_metadata()?));
        assert!(Arc::ptr_eq(
            &pack,
            &vm.scene_pck_cache.as_ref().unwrap().buf
        ));
        assert!(vm.scene_stream_cache.contains_key(&0));
        assert!(vm.ctx.globals.append_dir.is_empty());
        vm.apply_runtime_load(LocalSource::Selection(&meta))?;
        assert_eq!(vm.ctx.globals.append_dir, "extra");
        assert_eq!(vm.ctx.globals.append_name, "test");
        assert_eq!(vm.stream.get_prg_cntr(), 1);
        assert!(!Arc::ptr_eq(&previous, &vm.ctx.scene_metadata()?));
        Ok(())
    }

    #[test]
    fn restored_local_fields_preserve_global_banks_and_player_settings() -> Result<()> {
        let mut vm = fixture()?;
        let mut saved = fixture()?;
        vm.ctx
            .globals
            .int_lists
            .insert(codes::ELM_GLOBAL_G as u32, vec![123]);
        vm.ctx.globals.read_flags.insert(0, vec![1, 0, 1]);
        vm.ctx.globals.syscom.read_skip.onoff = true;
        vm.ctx.globals.syscom.total_play_time = 77;
        saved.ctx.globals.syscom.read_skip.enable = false;
        saved.ctx.globals.syscom.local_extra_modes[1].value = 6;
        vm.ctx.globals.syscom.inner_save_exists = true;
        vm.ctx.globals.syscom.inner_save_streams = vec![vec![9]];
        vm.ctx.globals.syscom.bind_inner_selections(&[Arc::new(
            OriginalLocalSaveEnvelope::empty_from_slot(&Default::default()),
        )]);
        saved.ctx.globals.syscom.inner_save_streams = vec![vec![12]];
        saved.ctx.globals.local_flag_i = vec![7, 4];
        saved.ctx.globals.local_game_time = 5250;
        saved.call_stack.push(saved.scene_base_call());
        saved.call_stack[0].return_scene_name = Some("entry".into());
        saved.call_stack[0].return_pc = 3;
        saved.call_stack[1].call_type = 1;
        let bytes = saved.build_original_local_stream_at(1);
        vm.apply_runtime_load(LocalSource::Inner(&bytes))?;
        assert_eq!(
            vm.ctx.globals.int_lists[&(codes::ELM_GLOBAL_G as u32)],
            [123]
        );
        assert_eq!(vm.ctx.globals.read_flags[&0], [1, 0, 1]);
        assert!(vm.ctx.globals.syscom.read_skip.onoff);
        assert!(!vm.ctx.globals.syscom.read_skip.enable);
        assert_eq!(vm.ctx.globals.syscom.total_play_time, 77);
        assert_eq!(vm.ctx.globals.syscom.local_extra_modes[1].value, 6);
        assert_eq!(vm.ctx.globals.syscom.inner_stream(0), Some(&[12][..]));
        assert!(vm.ctx.globals.syscom.inner_choices(0).pool.is_empty());
        assert_eq!(vm.ctx.globals.local_flag_i, [7, 4]);
        assert_eq!(vm.ctx.globals.local_game_time, 5250);
        assert_eq!(vm.call_stack.len(), 2);
        assert!(!vm.exec_return(Vec::new())?); // ordinary return, not a frame action
        assert_eq!(vm.stream.get_prg_cntr(), 3);
        Ok(())
    }
}
