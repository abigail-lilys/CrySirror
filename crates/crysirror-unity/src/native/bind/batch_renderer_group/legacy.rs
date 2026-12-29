// SPDX-License-Identifier: MPL-2.0
//! Legacy BRG in 2020.3.49f1 and 2021.3.45f2 Linux players.
//! Shader::SRPBatcherInfoSetup (1681aab / 15ed3ef) maps the three
//! UnityDOTSInstancing_*PropertyMetadata constant buffers in this order:
//! Builtin, Material, User. Each slot contains raw packed 32-bit words.
use super::{BRG, R, Runtime, Shared, handle, host, on};
use std::sync::Arc;

type Slots = [Option<Arc<[u8]>>; 3];

#[derive(Clone, Default)]
pub(super) struct State {
    flags: u64,
    // InstancedMeshRenderer +0x158: even a zero-length upload enables
    // the metadata path. Unmentioned slots are released on each upload.
    buffers: Option<Slots>,
}

impl State {
    /// Prepare a node. Keep unrelated node bits, and retain the bytes
    /// submitted for this draw even if a later upload changes the batch.
    /// Linux 2020 c677ce, c67a35; 2021 a05e8e, a060f5 and a06386, a065dd.
    pub(super) fn apply(&self, node_flags: &mut u8) -> Option<Slots> {
        if self.flags & 1 != 0 {
            *node_flags |= 0x0c;
        }
        self.buffers.clone()
    }

    // c66f20 / a05440. lengths are counts of 32-bit words, and the next
    // slot starts directly after the previous one. All unused trailing
    // words in the source array are ignored. Check guest ranges before
    // mutating a slot; never follow an out-of-range native pointer.
    fn upload(
        &mut self,
        vm: &mut Runtime,
        lengths: usize,
        count: i32,
        data: usize,
        available: i32,
    ) -> R<()> {
        let count = usize::try_from(count)
            .ok()
            .filter(|&v| v <= 3)
            .ok_or_else(|| host("BRG expects at most three constant buffers"))?;
        let available =
            usize::try_from(available).map_err(|_| host("negative BRG metadata length"))?;
        let mut sizes = [0; 3];
        let mut words = 0usize;
        if count > 0 {
            let lengths = vm.read_native(lengths, count * 4)?;
            for (size, chunk) in sizes.iter_mut().zip(lengths.chunks_exact(4)) {
                let n = usize::try_from(i32::from_le_bytes(chunk.try_into().unwrap()))
                    .map_err(|_| host("negative BRG constant buffer length"))?;
                words = words
                    .checked_add(n)
                    .filter(|&v| v <= available)
                    .ok_or_else(|| host("BRG metadata shorter than declared buffer lengths"))?;
                *size = n
                    .checked_mul(4)
                    .filter(|&v| v <= i32::MAX as usize)
                    .ok_or_else(|| host("BRG constant buffer byte count overflow"))?;
            }
        }
        let raw = if words == 0 {
            Vec::new()
        } else {
            let bytes = words
                .checked_mul(4)
                .ok_or_else(|| host("BRG metadata size overflow"))?;
            vm.check_guest_range(data, bytes)?;
            vm.read_native(data, bytes)?
        };
        let slots = self.buffers.get_or_insert_with(Default::default);
        let mut at = 0;
        for (slot, size) in slots.iter_mut().zip(sizes) {
            let bytes = &raw[at..at + size];
            if size == 0 {
                *slot = None;
            } else if let Some(backing) = slot
                .as_mut()
                .and_then(Arc::get_mut)
                .filter(|b| b.len() == size)
            {
                backing.copy_from_slice(bytes);
            } else {
                *slot = Some(Arc::from(bytes));
            }
            at += size;
        }
        Ok(())
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2020, 1) || e.since(2022, 1) {
        return;
    }
    // Both C++ dispatchers return before dereferencing either guest
    // pointer for invalid batch indices (c68820/c68850, a06ed0/a06f00).
    for (name, arity) in [
        ("SetBatchFlags", 2),
        ("InternalSetBatchPropertyMetadata", 5),
    ] {
        on(vm, e, BRG, &[name], arity, false, move |e, vm, a| {
            let h = handle(vm, &a[0])?;
            let index = a[1].as_i32()?;
            let mut gfx = e.gfx()?;
            let group = gfx
                .brg
                .live
                .get_mut(&h)
                .ok_or_else(|| host("destroyed BatchRendererGroup"))?;
            let Some(batch) = usize::try_from(index)
                .ok()
                .and_then(|i| group.batches.get_mut(i))
            else {
                return Ok(None);
            };
            if arity == 2 {
                batch.legacy.flags = a[2].as_i64()? as u64;
            } else {
                batch.legacy.upload(
                    vm,
                    a[2].as_native_int()? as usize,
                    a[3].as_i32()?,
                    a[4].as_native_int()? as usize,
                    a[5].as_i32()?,
                )?;
            }
            Ok(None)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Value;
    use crate::native::{bind, session};
    use glam::Vec3;

    fn words(v: &[i32]) -> Vec<u8> {
        v.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn legacy_upload_releases_slots_and_preserves_submitted_nodes() -> anyhow::Result<()> {
        let mut vm = Runtime::with_game_config(Default::default());
        let lengths = vm.allocate_domain_storage(12, 4)?;
        let data = vm.allocate_domain_storage(16, 4)?;
        let mut state = State::default();
        let mut bits = 0x51;
        assert!(state.apply(&mut bits).is_none());
        assert_eq!(bits, 0x51);
        vm.write_native(lengths, &words(&[1, 0, 2]))?;
        vm.write_native(data, &words(&[-1, 42, i32::MIN, 123]))?;
        state.upload(&mut vm, lengths, 3, data, 4)?;
        let first = state.apply(&mut bits).unwrap();
        let draw = crate::native::gfx::BatchNode {
            flags: bits,
            metadata: Some(first.clone()),
        };
        let mut uniform = [9; 4];
        assert!(draw.uniform("UnityDOTSInstancing_BuiltinPropertyMetadata", &mut uniform));
        assert_eq!(uniform, [u32::MAX, 0, 0, 0]);
        assert!(draw.uniform("UnityDOTSInstancing_MaterialPropertyMetadata", &mut uniform));
        assert_eq!(uniform, [0; 4]);
        assert!(draw.uniform("UnityDOTSInstancing_UserPropertyMetadata", &mut uniform));
        assert_eq!(uniform, [42, 0x8000_0000, 0, 0]);
        assert!(!draw.uniform("UnityPerMaterial", &mut uniform));
        assert_eq!(uniform[0], 42);
        assert_eq!(first[0].as_deref(), Some(words(&[-1]).as_slice()));
        assert!(first[1].is_none());
        assert_eq!(first[2].as_deref(), Some(words(&[42, i32::MIN]).as_slice()));
        vm.write_native(data, &words(&[77]))?;
        state.upload(&mut vm, lengths, 1, data, 1)?;
        assert_eq!(first[0].as_deref(), Some(words(&[-1]).as_slice()));
        let next = state.apply(&mut bits).unwrap();
        assert_eq!(next[0].as_deref(), Some(words(&[77]).as_slice()));
        assert!(next[2].is_none());
        drop(next);
        let ptr = Arc::as_ptr(state.buffers.as_ref().unwrap()[0].as_ref().unwrap());
        vm.write_native(data, &words(&[78]))?;
        state.upload(&mut vm, lengths, 1, data, 1)?;
        assert!(std::ptr::eq(
            ptr,
            Arc::as_ptr(state.buffers.as_ref().unwrap()[0].as_ref().unwrap())
        ));
        let stable = state.apply(&mut bits);
        assert!(state.upload(&mut vm, lengths, 3, data, 2).is_err());
        assert!(state.upload(&mut vm, lengths, 4, data, 4).is_err());
        assert!(state.upload(&mut vm, lengths, -1, data, 4).is_err());
        vm.write_native(lengths, &words(&[-1]))?;
        assert!(state.upload(&mut vm, lengths, 1, data, 4).is_err());
        vm.write_native(lengths, &words(&[1]))?;
        vm.release_domain_storage(data)?;
        assert!(state.upload(&mut vm, lengths, 1, data, 1).is_err());
        assert_eq!(state.apply(&mut bits), stable);
        vm.release_domain_storage(lengths)?;
        state.upload(&mut vm, 0, 0, 0, 0)?;
        assert_eq!(state.apply(&mut bits), Some([None, None, None]));
        Ok(())
    }

    #[test]
    #[ignore = "requires Unity 2020.3 or 2021.3 Linux Mono assemblies"]
    fn original_legacy_brg_flags_and_metadata() -> anyhow::Result<()> {
        let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
        let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
        let mut vm = Runtime::with_game_config(Default::default());
        for module in [
            "mscorlib",
            "netstandard",
            "UnityEngine.SharedInternalsModule",
        ] {
            let path = dir.join(format!("{module}.dll"));
            if path.is_file() {
                vm.load_assembly(&std::fs::read(path)?)?;
            }
        }
        let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        let e = session::empty_engine_for_target(&version, [64, 64], Some(24));
        bind::install(&mut vm, &e);
        let group = vm.new_object(&vm.find_type(core, BRG)?)?;
        let obj = Value::Object(group);
        let ptr = vm
            .invoke_static(core, BRG, "Create", std::slice::from_ref(&obj))?
            .unwrap();
        vm.set_field(group, "m_GroupHandle", ptr.clone())?;
        let h = ptr.as_native_int()?;
        let mesh = vm.new_object(&vm.find_type(core, "UnityEngine.Mesh")?)?;
        bind::material::new_asset(&e, &mut vm, mesh, 43, "test", Default::default())?;
        let center = e.layouts.new_vec3(&mut vm, Vec3::ZERO)?;
        let half = e.layouts.new_vec3(&mut vm, Vec3::ONE)?;
        let bounds = super::super::named(
            &e,
            &mut vm,
            "UnityEngine.Bounds",
            &[("m_Center", center), ("m_Extents", half)],
        )?;
        let add = vm.find_method(core, BRG, "AddBatch", 13)?;
        let z = Value::I32(0);
        let args = [
            obj.clone(),
            Value::Object(mesh),
            z.clone(),
            Value::Null,
            z.clone(),
            z.clone(),
            z.clone(),
            z.clone(),
            bounds,
            Value::I32(2),
            Value::Null,
            Value::Null,
            Value::I64(-1),
            Value::I32(1),
        ];
        for i in 0..2 {
            assert_eq!(vm.invoke(add.clone(), &args)?, Some(Value::I32(i)));
        }
        let flags = vm.find_method(core, BRG, "SetBatchFlags", 2)?;
        let snapshot = |index: usize| {
            let g = e.gfx().unwrap();
            let state = &g.brg.live[&h].batches[index].legacy;
            let mut node = 0x51;
            let slots = state.apply(&mut node);
            (node, slots)
        };
        for (f, bits) in [(i64::MIN | 1, 0x5d), (2, 0x51), (1, 0x5d)] {
            vm.invoke(flags.clone(), &[obj.clone(), Value::I32(1), Value::I64(f)])?;
            assert_eq!(snapshot(1), (bits, None));
        }

        // Invoke the original public IL wrapper. Its NativeArray<int>
        // arguments are backed by checked guest allocations.
        let mut na = vm.find_type(core, "Unity.Collections.NativeArray`1")?;
        na.generic_args = vec![vm.builtin("System.Int32")].into();
        let array = |vm: &mut Runtime, words_ptr: usize, n: i32| -> anyhow::Result<_> {
            let Value::Struct(mut v) = vm.default_value(&na)? else {
                anyhow::bail!("NativeArray layout")
            };
            for field in vm.instance_fields(&na)? {
                let value = match vm
                    .assembly(field.assembly)?
                    .field(field.token)?
                    .name
                    .as_str()
                {
                    "m_Buffer" => Value::NativeInt(words_ptr as isize),
                    "m_Length" => Value::I32(n),
                    _ => continue,
                };
                v.fields.insert(field, value);
            }
            Ok(Value::Struct(v))
        };
        let lengths = vm.allocate_domain_storage(12, 4)?;
        let data = vm.allocate_domain_storage(12, 4)?;
        vm.write_native(lengths, &words(&[0, 2, 1]))?;
        vm.write_native(data, &words(&[0x12345678, -8, 7]))?;
        let set = vm.find_method(core, BRG, "SetBatchPropertyMetadata", 3)?;
        assert!(vm.assembly(core)?.method(set.token)?.body.is_some());
        let lens = array(&mut vm, lengths, 3)?;
        let raw = array(&mut vm, data, 3)?;
        vm.invoke(set, &[obj.clone(), Value::I32(1), lens, raw])?;
        vm.release_domain_storage(data)?;
        vm.release_domain_storage(lengths)?;
        let expected: (u8, Option<Slots>) = (
            0x5d,
            Some([
                None,
                Some(Arc::from(words(&[0x12345678, -8]))),
                Some(Arc::from(words(&[7]))),
            ]),
        );
        assert_eq!(snapshot(0), (0x51, None));
        assert_eq!(snapshot(1), expected);
        let inner = vm.find_method(core, BRG, "InternalSetBatchPropertyMetadata", 5)?;
        for index in [-1, 2] {
            vm.invoke(
                flags.clone(),
                &[obj.clone(), Value::I32(index), Value::I64(0)],
            )?;
            vm.invoke(
                inner.clone(),
                &[
                    obj.clone(),
                    Value::I32(index),
                    Value::NativeInt(0),
                    Value::I32(3),
                    Value::NativeInt(0),
                    Value::I32(3),
                ],
            )?;
        }
        assert_eq!(snapshot(1), expected);
        // SetInstancingData only replaces the instance arrays (2020 c68710).
        let resize = vm.find_method(core, BRG, "SetInstancingData", 3)?;
        vm.invoke(
            resize,
            &[obj.clone(), Value::I32(1), Value::I32(3), Value::Null],
        )?;
        assert_eq!(snapshot(1), expected);
        let remove = vm.find_method(core, BRG, "RemoveBatch", 1)?;
        vm.invoke(remove, &[obj.clone(), z])?;
        assert_eq!(snapshot(0), expected);
        vm.invoke_static(core, BRG, "Destroy", &[ptr])?;
        assert!(!e.gfx()?.brg.any());
        Ok(())
    }
}
