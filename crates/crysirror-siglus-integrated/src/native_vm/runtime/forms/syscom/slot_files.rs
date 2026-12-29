// SPDX-License-Identifier: MPL-2.0
//! Native COPY/CHANGE/DELETE_SAVE run on the session worker. Stage the
//! affected files before publishing any changes, including missing images.
use super::*;
use anyhow::{Context, ensure};

#[derive(Clone, Copy)]
struct Slot {
    kind: SaveKind,
    index: usize,
    number: usize,
}

impl Slot {
    fn resolve(ctx: &CommandContext, quick: bool, value: Option<&Value>) -> Option<Self> {
        let (kind, index) = resolve_script_save_slot(ctx, quick, value?.as_i64()?)?;
        let number = original_save::original_save_no(
            configured_save_count(ctx, false),
            configured_save_count(ctx, true),
            kind,
            index,
        );
        Some(Self {
            kind,
            index,
            number,
        })
    }

    fn files(self, ctx: &CommandContext, remaining: &mut usize) -> Result<Vec<FileState>> {
        let save = original_save::save_file_path_for_no(&ctx.project_dir, self.number);
        let mut files = vec![FileState::read(save, remaining)?];
        if save_thumb_config(ctx).enabled {
            // The importer and native reader accept both formats. Leaving
            // an older alternate format can resurrect a deleted preview.
            for path in original_save::thumb_candidate_paths_for_no(&ctx.project_dir, self.number) {
                files.push(FileState::read(path, remaining)?);
            }
        }
        Ok(files)
    }

    fn invalidate(self, ctx: &mut CommandContext) {
        invalidate_save_slot(ctx, self.kind, self.index);
    }
}

struct FileState {
    path: PathBuf,
    bytes: Option<Vec<u8>>,
}

impl FileState {
    fn read(path: PathBuf, remaining: &mut usize) -> Result<Self> {
        let bytes = original_save::read_slot_bytes(&path, *remaining)?;
        if let Some(bytes) = &bytes {
            *remaining -= bytes.len();
        }
        Ok(Self { path, bytes })
    }

    fn publish(&self, bytes: Option<&[u8]>) -> Result<()> {
        match bytes {
            Some(bytes) => original_save::publish_save(&self.path, bytes),
            None => original_save::remove_slot_file(&self.path),
        }
    }
}

// Keep old buffers alive through the last atomic file operation. A failure
// is reported to the script only after every previous change was undone.
fn commit(mut changes: Vec<(&FileState, Option<&[u8]>)>) -> Result<bool> {
    changes.retain(|(file, new)| file.bytes.as_deref() != *new);
    // A transfer into an empty slot creates the new copy before removal.
    changes.sort_by_key(|(_, new)| new.is_none());
    for (i, (file, new)) in changes.iter().enumerate() {
        if let Err(error) = file.publish(*new) {
            let mut failures = Vec::new();
            for (prior, _) in changes[..i].iter().rev() {
                if let Err(e) = prior.publish(prior.bytes.as_deref()) {
                    failures.push(format!("{}: {e:#}", prior.path.display()));
                }
            }
            ensure!(
                failures.is_empty(),
                "Siglus slot edit failed ({error:#}), rollback incomplete: {failures:?}"
            );
            log::error!(
                "Siglus slot edit failed at {}: {error:#}",
                file.path.display()
            );
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn publish_slot(
    path: &Path,
    bytes: &[u8],
    kind: SaveThumbType,
    image: Option<&[u8]>,
) -> Result<()> {
    let mut remaining = rollback_budget();
    let old = FileState::read(path.to_owned(), &mut remaining)?;
    let png = FileState::read(path.with_extension("png"), &mut remaining)?;
    let bmp = FileState::read(path.with_extension("bmp"), &mut remaining)?;
    let (active, alternate) = match kind {
        SaveThumbType::Png => (&png, &bmp),
        SaveThumbType::Bmp => (&bmp, &png),
    };
    ensure!(
        commit(vec![
            (&old, Some(bytes)),
            (active, image),
            (alternate, None)
        ])?,
        "could not publish Siglus save and thumbnail: {}",
        path.display()
    );
    Ok(())
}

fn rollback_budget() -> usize {
    original_save::MAX_UNPACKED_BYTES.min(crysirror_core::limits::LARGE_ASSET_BYTES as usize)
}

pub(super) fn edit(ctx: &mut CommandContext, op: i32, params: &[Value]) -> Result<bool> {
    let quick = matches!(op, COPY_QUICK_SAVE | CHANGE_QUICK_SAVE | DELETE_QUICK_SAVE);
    let swap = matches!(op, CHANGE_SAVE | CHANGE_QUICK_SAVE);
    let delete = matches!(op, DELETE_SAVE | DELETE_QUICK_SAVE);
    let Some(src) = Slot::resolve(ctx, quick, params.first()) else {
        return Ok(false);
    };
    let dst = if delete {
        None
    } else {
        let Some(dst) = Slot::resolve(ctx, quick, params.get(1)) else {
            return Ok(false);
        };
        Some(dst)
    };
    let stage = || -> Result<_> {
        let mut remaining = rollback_budget();
        let source = src.files(ctx, &mut remaining)?;
        if !swap {
            let bytes = source[0].bytes.as_deref().context("missing source save")?;
            let header = original_save::OriginalSaveHeader::from_file_prefix(bytes, bytes.len())?;
            ensure!(header.to_slot().exist, "unknown source save version");
        }
        let target = dst
            .filter(|d| d.number != src.number)
            .map(|slot| slot.files(ctx, &mut remaining))
            .transpose()?;
        Ok((source, target))
    };
    let (source, target) = match stage() {
        Ok(pair) => pair,
        Err(error) => {
            log::error!("Siglus slot {} could not be staged: {error:#}", src.number);
            return Ok(false);
        }
    };
    let mut changes = Vec::new();
    if let Some(target) = &target {
        for (a, b) in source.iter().zip(target) {
            changes.push((b, a.bytes.as_deref()));
            if swap {
                changes.push((a, b.bytes.as_deref()));
            }
        }
    } else if delete {
        changes.extend(source.iter().map(|file| (file, None)));
    } else {
        return Ok(true);
    }
    let outcome = commit(changes);
    // Invalidate after publication, also on an incomplete rollback. Sibling
    // commands may address quick slots through their absolute numbers.
    if swap || delete {
        src.invalidate(ctx);
    }
    if let Some(dst) = dst {
        dst.invalidate(ctx);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::{
        Error, Result as CoreResult,
        path::{Mount, VfsPath},
        service::{AssetReader, ClientStorage, MemoryAssetReader},
    };
    use std::{
        collections::BTreeMap,
        sync::{Arc, Mutex},
    };

    #[derive(Default)]
    struct Store {
        data: Mutex<BTreeMap<String, Vec<u8>>>,
        fail: Mutex<Option<String>>,
    }
    impl Store {
        fn fault(&self, path: &VfsPath) -> CoreResult<()> {
            assert_eq!(path.mount(), Mount::Save);
            let mut pending = self.fail.lock().unwrap();
            if pending.as_deref() == Some(path.relative()) {
                pending.take();
                return Err(Error::ReadOnly);
            }
            Ok(())
        }
    }
    impl ClientStorage for Store {
        fn read(&self, path: &VfsPath) -> CoreResult<Vec<u8>> {
            assert_eq!(path.mount(), Mount::Save);
            self.data
                .lock()
                .unwrap()
                .get(path.relative())
                .cloned()
                .ok_or(Error::NotFound)
        }
        fn open_read(&self, path: &VfsPath) -> CoreResult<Arc<dyn AssetReader>> {
            Ok(Arc::new(MemoryAssetReader(self.read(path)?.into())))
        }
        fn write_atomic(&self, path: &VfsPath, bytes: &[u8]) -> CoreResult<()> {
            self.fault(path)?;
            self.data
                .lock()
                .unwrap()
                .insert(path.relative().into(), bytes.to_vec());
            Ok(())
        }
        fn remove(&self, path: &VfsPath) -> CoreResult<()> {
            self.fault(path)?;
            self.data
                .lock()
                .unwrap()
                .remove(path.relative())
                .ok_or(Error::NotFound)?;
            Ok(())
        }
        fn list(&self, _: Mount, _: &str) -> CoreResult<Vec<String>> {
            unreachable!()
        }
    }

    fn with_store(test: impl FnOnce(&mut CommandContext, &Store)) {
        let tmp = tempfile::tempdir().unwrap();
        let storage = Arc::new(Store::default());
        let user_root = tmp.path().join("isolated");
        let mut ctx = CommandContext::new(tmp.path().to_owned());
        ctx.tables.gameexe = Some(crate::native_assets::gameexe::GameexeConfig::from_text(
            "#SAVE.CNT=1\n#QUICK_SAVE.CNT=2\n#END_SAVE.CNT=1\n#SAVE_THUMB.USE=1\n#SAVE_THUMB.TYPE=1\n",
        ));
        for (i, title) in ["normal", "quick", "other", "end"].iter().enumerate() {
            let slot = SaveSlotState {
                title: title.to_string(),
                ..Default::default()
            };
            let mut data = original_save::OriginalSaveHeader::from_slot(&slot, 6).to_bytes();
            data.extend([i as u8; 6]);
            let mut files = storage.data.lock().unwrap();
            files.insert(format!("{i:04}.sav"), data);
            files.insert(format!("{i:04}.png"), vec![i as u8]);
        }
        // A real file outside the provider would expose an ambient fallback.
        fs::create_dir(&user_root).unwrap();
        fs::write(user_root.join("0001.sav"), b"untouched").unwrap();
        let scope = crate::host_scope::Scope {
            resource_root: tmp.path().to_owned(),
            user_root: user_root.clone(),
            save_storage: Some(storage.clone()),
            localized: None,
            font: None,
            font_face_index: 0,
            material: Default::default(),
            system_font: None,
        };
        crate::host_scope::with_scope(Some(scope), || test(&mut ctx, &storage));
        assert_eq!(fs::read(user_root.join("0001.sav")).unwrap(), b"untouched");
        assert_eq!(fs::read_dir(user_root).unwrap().count(), 1);
    }

    fn call(ctx: &mut CommandContext, op: i32, params: &[i64]) -> i64 {
        ctx.vm_call = Some(crate::native_vm::runtime::VmCallMeta {
            element: vec![63, op],
            ret_form: 10,
            ..Default::default()
        });
        let params = params.iter().copied().map(Value::Int).collect::<Vec<_>>();
        assert!(dispatch(ctx, 63, &params).unwrap());
        ctx.pop().unwrap().as_i64().unwrap()
    }

    fn set_comment(ctx: &mut CommandContext, op: i32, args: &[Value]) {
        ctx.vm_call = Some(crate::native_vm::runtime::VmCallMeta {
            element: vec![63, op],
            ..Default::default()
        });
        assert!(dispatch(ctx, 63, args).unwrap());
    }

    #[test]
    fn metadata_changes_only_the_requested_field_even_with_an_older_cached_header() {
        with_store(|ctx, store| {
            assert_eq!(load_save_slot(ctx, SaveKind::Quick, 0).title, "quick");
            // A second save has replaced the cached file. Its title, flags and
            // nonzero padding after the title terminator must survive the edit.
            let mut expected = store.data.lock().unwrap()["0002.sav"].clone();
            expected[40 + 2 * 512 + 100] = 39;
            expected[3624 + 8] = 91;
            store
                .data
                .lock()
                .unwrap()
                .insert("0001.sav".into(), expected.clone());
            let text = "中文备注";
            set_comment(
                ctx,
                SET_QUICK_SAVE_COMMENT,
                &[Value::Int(0), Value::Str(text.into())],
            );
            for (i, unit) in text.encode_utf16().enumerate() {
                expected[2600 + i * 2..2602 + i * 2].copy_from_slice(&unit.to_le_bytes());
            }
            let check = |expected: &[u8]| {
                let files = store.data.lock().unwrap();
                let bytes = &files["0001.sav"];
                assert_eq!(bytes.len(), expected.len());
                assert_eq!(bytes.iter().zip(expected).position(|(a, b)| a != b), None);
            };
            check(&expected);
            assert_eq!(load_save_slot(ctx, SaveKind::Quick, 0).title, "other");
            assert!(write_save_flag_values(ctx, false, 1, &[-17, 6]));
            expected[3624..3628].copy_from_slice(&(-17i32).to_le_bytes());
            expected[3628..3632].copy_from_slice(&6i32.to_le_bytes());
            check(&expected);
            *store.fail.lock().unwrap() = Some("0001.sav".into());
            assert!(!write_save_flag_values(ctx, true, 0, &[1]));
            assert_eq!(
                read_save_flag_values(ctx, false, 1, 3).unwrap(),
                [-17, 6, 91]
            );
            check(&expected);
        });
    }

    #[test]
    fn quick_and_absolute_flag_commands_share_the_same_slot_and_check_list_bounds() {
        with_store(|ctx, store| {
            let flags = |ctx: &mut CommandContext, op, no, start| {
                ctx.vm_call = Some(crate::native_vm::runtime::VmCallMeta {
                    element: vec![63, op],
                    ..Default::default()
                });
                dispatch(
                    ctx,
                    63,
                    &[
                        Value::Int(no),
                        Value::Element(vec![24]),
                        Value::Int(start),
                        Value::Int(2),
                    ],
                )
            };
            ctx.globals.int_lists.insert(24, vec![3, 12, -1]);
            assert!(flags(ctx, SET_QUICK_SAVE_VALUE, 0, 1).unwrap());
            assert!(flags(ctx, GET_SAVE_VALUE, 1, 3).unwrap());
            assert_eq!(ctx.globals.int_lists[&24], [3, 12, -1, 12, -1]);
            assert!(flags(ctx, SET_SAVE_VALUE, 1, 0).unwrap());
            assert!(flags(ctx, GET_QUICK_SAVE_VALUE, 0, 2).unwrap());
            assert_eq!(ctx.globals.int_lists[&24], [3, 12, 3, 12, -1]);
            let before = store.data.lock().unwrap().clone();
            for bad in [-1, original_save::MAX_SNAPSHOT_COUNT as i64 - 1, i64::MAX] {
                assert!(flags(ctx, GET_SAVE_VALUE, 1, bad).is_err());
                assert!(flags(ctx, SET_QUICK_SAVE_VALUE, 0, bad).is_err());
            }
            assert_eq!(ctx.globals.int_lists[&24], [3, 12, 3, 12, -1]);
            assert!(*store.data.lock().unwrap() == before);
        });
    }

    #[test]
    fn absent_comment_operands_do_not_erase_slot_zero() {
        with_store(|ctx, store| {
            for (op, no) in [(SET_SAVE_COMMENT, 0), (SET_QUICK_SAVE_COMMENT, 1)] {
                set_comment(ctx, op, &[Value::Int(0), Value::Str("old".into())]);
                let before = store.data.lock().unwrap().clone();
                set_comment(ctx, op, &[Value::Int(0)]);
                set_comment(ctx, op, &[]);
                assert!(*store.data.lock().unwrap() == before);
                let slot = resolve_save_no(ctx, no).unwrap();
                assert_eq!(load_save_slot(ctx, slot.0, slot.1).comment, "old");
            }
        });
    }

    #[test]
    #[ignore = "requires the local Summer Pockets Steam Chinese save"]
    fn steam_header_edits_preserve_the_native_slot_outside_the_modified_fields() {
        let source = PathBuf::from(std::env::var_os("CRYSIRROR_TEST_SIGLUS_SAVES").unwrap());
        let src = fs::read(source.join("0000.sav")).unwrap();
        with_store(|ctx, store| {
            store
                .data
                .lock()
                .unwrap()
                .insert("0000.sav".into(), src.clone());
            set_comment(
                ctx,
                SET_SAVE_COMMENT,
                &[Value::Int(0), Value::Str("夏".into())],
            );
            assert!(write_save_flag_values(ctx, false, 0, &[-8]));
            assert_eq!(load_save_slot(ctx, SaveKind::Normal, 0).comment, "夏");
            let files = store.data.lock().unwrap();
            let edited = &files["0000.sav"];
            assert_eq!(edited.len(), src.len());
            assert_eq!(&edited[2600..2602], &('夏' as u16).to_le_bytes());
            assert_eq!(&edited[3624..3628], &(-8i32).to_le_bytes());
            for r in [0..2600, 3112..3624, 3628..src.len()] {
                assert!(edited[r.clone()] == src[r]);
            }
            original_save::parse_local_save(edited).unwrap();
        });
    }

    #[test]
    fn normal_quick_and_end_addresses_share_the_same_physical_files_and_cache() {
        with_store(|ctx, store| {
            let before = store.data.lock().unwrap().clone();
            assert_eq!(load_save_slot(ctx, SaveKind::Quick, 0).title, "quick");
            assert_eq!(call(ctx, COPY_SAVE, &[3, 1]), 1);
            assert_eq!(load_save_slot(ctx, SaveKind::Quick, 0).title, "end");
            assert_eq!(call(ctx, CHANGE_QUICK_SAVE, &[0, 1]), 1);
            assert_eq!(load_save_slot(ctx, SaveKind::Quick, 0).title, "other");
            assert_eq!(load_save_slot(ctx, SaveKind::Quick, 1).title, "end");
            assert_eq!(call(ctx, DELETE_QUICK_SAVE, &[0]), 1);
            assert_eq!(call(ctx, GET_SAVE_EXIST, &[1]), 0);
            assert_eq!(call(ctx, CHANGE_SAVE, &[0, 1]), 1);
            assert_eq!(call(ctx, GET_SAVE_EXIST, &[0]), 0);
            assert_eq!(call(ctx, GET_QUICK_SAVE_EXIST, &[0]), 1);
            let files = store.data.lock().unwrap();
            for ext in ["sav", "png"] {
                assert_eq!(
                    files[&format!("0001.{ext}")],
                    before[&format!("0000.{ext}")]
                );
                assert_eq!(
                    files[&format!("0002.{ext}")],
                    before[&format!("0003.{ext}")]
                );
                assert!(!files.contains_key(&format!("0000.{ext}")));
            }
        });
    }

    #[test]
    fn partial_copy_exchange_and_delete_restore_bytes_before_returning_zero() {
        with_store(|ctx, store| {
            let before = store.data.lock().unwrap().clone();
            for op in [COPY_QUICK_SAVE, CHANGE_QUICK_SAVE, DELETE_QUICK_SAVE] {
                assert_eq!(load_save_slot(ctx, SaveKind::Quick, 0).title, "quick");
                let fail = if op == DELETE_QUICK_SAVE {
                    "0001.png"
                } else {
                    "0002.png"
                };
                *store.fail.lock().unwrap() = Some(fail.into());
                assert_eq!(call(ctx, op, &[0, 1]), 0);
                assert!(store.fail.lock().unwrap().is_none());
                assert_eq!(*store.data.lock().unwrap(), before);
                assert_eq!(load_save_slot(ctx, SaveKind::Quick, 0).title, "quick");
                assert_eq!(load_save_slot(ctx, SaveKind::Quick, 1).title, "other");
            }
        });
    }

    #[test]
    fn rejected_indices_and_missing_operands_never_alias_zero_or_the_end_slot() {
        with_store(|ctx, store| {
            let before = store.data.lock().unwrap().clone();
            for op in [COPY_QUICK_SAVE, CHANGE_QUICK_SAVE, DELETE_QUICK_SAVE] {
                for invalid in [-1, 2, i64::MAX] {
                    assert_eq!(call(ctx, op, &[invalid, 1]), 0);
                    if op != DELETE_QUICK_SAVE {
                        assert_eq!(call(ctx, op, &[1, invalid]), 0);
                    }
                }
                assert_eq!(call(ctx, op, &[]), 0);
            }
            assert_eq!(call(ctx, COPY_QUICK_SAVE, &[1, 1]), 1);
            assert_eq!(call(ctx, CHANGE_SAVE, &[1, 1]), 1);
            assert_eq!(*store.data.lock().unwrap(), before);
        });
    }

    #[test]
    fn overwrite_recovers_the_original_pair_then_can_publish_and_reopen_both_formats() {
        with_store(|ctx, store| {
            let path = original_save::save_file_path_for_no(&ctx.project_dir, 1);
            let before = store.data.lock().unwrap().clone();
            let slot = SaveSlotState {
                title: "新版".into(),
                ..Default::default()
            };
            let env = original_save::OriginalLocalSaveEnvelope::from_slot_with_streams(
                &slot,
                vec![1, 2, 3],
                vec![4, 5, 6],
            );
            ctx.globals.save_thumb_capture_image = Some(RgbaImage {
                width: 1,
                height: 2,
                center_x: 0,
                center_y: 0,
                rgba: vec![20, 50, 90, 20, 34, 76, 54, 255],
            });
            *store.fail.lock().unwrap() = Some("0001.png".into());
            assert!(write_runtime_slot(ctx, &path, &slot, &env).is_err());
            assert_eq!(*store.data.lock().unwrap(), before);
            assert_eq!(
                original_save::read_header_from_path(&path).unwrap().title,
                "quick"
            );
            for kind in [1, 0] {
                ctx.tables.gameexe = Some(crate::native_assets::gameexe::GameexeConfig::from_text(
                    &format!("#SAVE_THUMB.USE=1\n#SAVE_THUMB.TYPE={kind}\n"),
                ));
                write_runtime_slot(ctx, &path, &slot, &env).unwrap();
                let (header, reopened) = original_save::read_local_save_file(&path).unwrap();
                assert_eq!(header.title, "新版");
                assert_eq!(reopened.local_stream, env.local_stream);
                assert_eq!(reopened.local_ex_stream, env.local_ex_stream);
                let image = read_thumbnail(ctx, 1).unwrap().unwrap();
                assert_eq!((image.width, image.height), (1, 2));
                assert_eq!(&image.rgba[..3], &[20, 50, 90]);
                assert_eq!(&image.rgba[4..7], &[34, 76, 54]);
                let files = store.data.lock().unwrap();
                assert_eq!(files.contains_key("0001.png"), kind == 1);
                assert_eq!(files.contains_key("0001.bmp"), kind == 0);
            }
            ctx.globals.save_thumb_capture_image = None;
            write_runtime_slot(ctx, &path, &slot, &env).unwrap();
            assert!(read_thumbnail(ctx, 1).unwrap().is_none());
        });
    }

    #[test]
    fn missing_unreadable_and_oversize_thumbnails_are_distinct() {
        with_store(|ctx, store| {
            assert!(read_thumbnail(ctx, -1).unwrap().is_none());
            assert!(read_thumbnail(ctx, 9).unwrap().is_none());
            assert!(read_thumbnail(ctx, 1).is_err());
            let mut bmp = encode_rgba_bmp_top_down(&RgbaImage {
                width: 1,
                height: 1,
                center_x: 0,
                center_y: 0,
                rgba: vec![40, 55, 7, 255],
            })
            .unwrap();
            bmp[18..22].copy_from_slice(&8192u32.to_le_bytes());
            bmp[22..26].copy_from_slice(&8192u32.to_le_bytes());
            store.data.lock().unwrap().insert("0009.bmp".into(), bmp);
            assert!(read_thumbnail(ctx, 9).is_err());
            let path = original_save::save_file_path_for_no(&ctx.project_dir, 1);
            assert!(original_save::read_slot_bytes(&path, 5).is_err());
        });
    }
}
