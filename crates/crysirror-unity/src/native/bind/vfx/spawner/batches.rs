// SPDX-License-Identifier: MPL-2.0
//! Batch membership for VFX instances. The active array is indexed by
//! GetBatchInfo. Released batches form a separate, capacity-matched pool.
//! Reference offsets are in the Linux 6000.7.0f1 UnityPlayer.so.
use super::*;
use crate::native::math::put;

const MAN: &str = "UnityEngine.VFX.VFXManager";
const FX: &str = "UnityEngine.VFX.VisualEffect";
const SUMMARY: &str = "UnityEngine.VFX.VFXBatchedEffectInfo";
const INFO: &str = "UnityEngine.VFX.VFXBatchInfo";

struct Batch {
    capacity: u32,
    members: Vec<i32>,
    released: u64,
}

#[derive(Default)]
struct Pool {
    active: Vec<Batch>,
    inactive: Vec<Batch>,
}

impl Pool {
    fn join(&mut self, id: i32, capacity: u32) {
        // 18cc000 looks for a non-full active batch of the same size.
        // 18c94bd then checks the inactive array before allocating.
        if let Some(b) = self
            .active
            .iter_mut()
            .find(|b| b.capacity == capacity && b.members.len() < capacity as usize)
        {
            b.members.push(id);
            return;
        }
        let mut b = if let Some(i) = self.inactive.iter().position(|b| b.capacity == capacity) {
            self.inactive.swap_remove(i)
        } else {
            // Reserve only the slots actually touched by the CPU player.
            Batch {
                capacity,
                members: Vec::new(),
                released: 0,
            }
        };
        b.members.push(id);
        self.active.push(b);
    }
    fn reconcile(
        &mut self,
        asset: i32,
        wanted: &mut HashMap<i32, (i32, u32)>,
        recreate: Option<i32>,
        now: u64,
    ) {
        let mut i = 0;
        while i < self.active.len() {
            let batch = &mut self.active[i];
            let cap = batch.capacity;
            batch.members.retain(|id| {
                if Some(*id) != recreate && wanted.get(id) == Some(&(asset, cap)) {
                    wanted.remove(id);
                    true
                } else {
                    false
                }
            });
            if batch.members.is_empty() {
                // Native 18c92e4 records the frame of the final release.
                batch.released = now;
                self.inactive.push(self.active.swap_remove(i));
            } else {
                i += 1;
            }
        }
    }
    fn cleanup(&mut self, frame: u64, lifetime: u32, force: bool) {
        // 18ffc74 retains equality and removes by swap, not by shifting.
        let mut i = 0;
        while i < self.inactive.len() {
            if force || frame > self.inactive[i].released.saturating_add(lifetime.into()) {
                self.inactive.swap_remove(i);
            } else {
                i += 1;
            }
        }
    }
    fn summary(&self, asset: Value) -> [(&'static str, Value); 9] {
        // 1896a00 includes the spare pool in total capacity, but not in
        // the maximum or the unbatched count. Report actual CPU allocations
        // and no GPU bytes for these CPU-only batch records.
        let mut total = 0u32;
        let mut bytes = (self.active.capacity() + self.inactive.capacity()) * size_of::<Batch>();
        for b in self.active.iter().chain(&self.inactive) {
            total = total.wrapping_add(b.capacity);
            bytes += b.members.capacity() * size_of::<i32>();
        }
        [
            ("vfxAsset", asset),
            ("activeBatchCount", Value::I32(self.active.len() as i32)),
            ("inactiveBatchCount", Value::I32(self.inactive.len() as i32)),
            (
                "activeInstanceCount",
                Value::I32(self.active.iter().map(|b| b.members.len()).sum::<usize>() as i32),
            ),
            (
                "unbatchedInstanceCount",
                Value::I32(
                    self.active
                        .iter()
                        .filter(|b| b.capacity == 1 && b.members.len() == 1)
                        .count() as i32,
                ),
            ),
            ("totalInstanceCapacity", Value::I32(total as i32)),
            (
                "maxInstancePerBatchCapacity",
                Value::I32(self.active.iter().map(|b| b.capacity).max().unwrap_or(0) as i32),
            ),
            ("totalGPUSizeInBytes", Value::I64(0)),
            ("totalCPUSizeInBytes", Value::I64(bytes as i64)),
        ]
    }
}

pub(super) struct Batches {
    pools: BTreeMap<i32, Pool>,
    pub(super) lifetime: u32,
    pub(super) max_capacity: u32,
}

impl Default for Batches {
    fn default() -> Self {
        // 18a71cf and 18a7093 (data at 1be708).
        Self {
            pools: BTreeMap::new(),
            lifetime: 300,
            max_capacity: 100_000_000,
        }
    }
}

fn capacity(f: &Fields) -> u32 {
    let Some(info) = f.fields("m_Infos") else {
        return 1;
    };
    if info.int("m_InstancingDisabledReason").unwrap_or(0) != 0 {
        return 1;
    }
    let mode = info.int("m_InstancingMode").unwrap_or(-1);
    if !matches!(mode, 0 | 1) {
        return 1;
    }
    // 18cb391 / 18cb3dc, 18cbddf. The player limit is per graphics buffer.
    let rows = |name| {
        f.array(name)
            .or_else(|| info.array(name))
            .unwrap_or_default()
    };
    let mut limit = if rows("m_Systems")
        .iter()
        .any(|s| matches!(s,Field::Struct(sys) if sys.int("flags").unwrap_or(0)&4!=0))
    {
        1024
    } else {
        u32::MAX
    };
    for row in rows("m_Buffers") {
        let Field::Struct(b) = row else { continue };
        let bytes = (b.int("capacity").unwrap_or(0) as u32)
            .wrapping_mul(b.int("stride").unwrap_or(0) as u32);
        if bytes != 0 {
            limit = limit.min(i32::MAX as u32 / bytes);
        }
    }
    // 18cbf04 uses double pow with a promoted float exponent. Explicit
    // capacity is limited by the same constraints before packing.
    if mode == 0 {
        (f64::from(limit).powf(f64::from(0.35_f32)) as u32).max(1)
    } else {
        limit
            .min(info.int("m_InstancingCapacity").unwrap_or(1) as u32)
            .max(1)
    }
}

pub(super) fn sync(
    e: &Engine,
    vm: &mut Runtime,
    ids: &[i32],
    recreate: Option<i32>,
    sweep: bool,
) -> R<()> {
    if !e.since(2022, 1) {
        return Ok(());
    }
    let mut wanted = HashMap::with_capacity(ids.len());
    let mut sizes = HashMap::new();
    for &id in ids {
        let instanced = {
            let w = e.world()?;
            let go = w.owner(id)?;
            if w.go(go)?.scene == crate::native::loader::ASSET_SCENE {
                continue;
            }
            let crate::native::world::Kind::Component(c) = &w.obj(id)?.kind else {
                continue;
            };
            if c.fields.bool("m_ReleaseInstanceOnDisable").unwrap_or(false)
                && !(c.enabled && w.active_in_hierarchy(go))
            {
                continue;
            }
            c.fields.bool("m_AllowInstancing").unwrap_or(true)
        };
        let Some(asset) = props::object_id(e, vm, id, "m_Asset")? else {
            continue;
        };
        let cap = if !instanced {
            1
        } else if let Some(&size) = sizes.get(&asset) {
            size
        } else {
            let size = props::with_fields(e, asset, |f, _| capacity(f))?;
            sizes.insert(asset, size);
            size
        };
        wanted.insert(id, (asset, cap));
    }
    let now = e.clock()?.frame as u32 as u64;
    let assets: Vec<_> = manager(e)?.batches.pools.keys().copied().collect();
    let stale: Vec<_> = {
        let w = e.world()?;
        assets
            .into_iter()
            .filter(|id| !w.objects.contains_key(id))
            .collect()
    };
    let mut m = manager(e)?;
    let b = &mut m.batches;
    for id in stale {
        b.pools.remove(&id);
    }
    for (asset, pool) in &mut b.pools {
        pool.reconcile(*asset, &mut wanted, recreate, now);
        if sweep {
            pool.cleanup(now, b.lifetime, false);
        }
    }
    // Use world registration order. Runtime objects receive decreasing
    // negative IDs, so sorting by instance ID reverses their assignment.
    for &id in ids {
        if let Some((asset, cap)) = wanted.remove(&id) {
            b.pools.entry(asset).or_default().join(id, cap);
        }
    }
    Ok(())
}

pub(super) fn refresh(e: &Engine, vm: &mut Runtime, recreate: Option<i32>) -> R<()> {
    let ids = e.world()?.component_ids(CLASS).to_vec();
    sync(e, vm, &ids, recreate, false)
}

fn record<const N: usize>(
    e: &Engine,
    vm: &mut Runtime,
    name: &str,
    values: [(&str, Value); N],
) -> R<Value> {
    let ty = e.managed_type(vm, name)?;
    let mut obj = vm.default_value(&ty)?;
    let Value::Struct(s) = &mut obj else {
        return Err(host(format!("{name} must be a value type")));
    };
    for field in vm.instance_fields(&ty)? {
        let key = &vm.assembly(field.assembly)?.field(field.token)?.name;
        if let Some((_, v)) = values.iter().find(|(k, _)| *k == key) {
            s.fields.insert(field, v.clone());
        }
    }
    Ok(obj)
}

fn summary(e: &Engine, vm: &mut Runtime, id: Option<i32>) -> R<Value> {
    let wrapper = e.world()?.wrapper_opt(id);
    let row = {
        let m = manager(e)?;
        id.and_then(|id| m.batches.pools.get(&id))
            .map(|p| p.summary(wrapper))
    };
    match row {
        Some(fields) => record(e, vm, SUMMARY, fields),
        None => vm.default_value(&e.managed_type(vm, SUMMARY)?),
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2022, 1) {
        return;
    }
    // Detach at the setter, even when no observer queries the batch this frame.
    on(
        vm,
        e,
        FX,
        &["set_visualEffectAsset"],
        1,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let old = props::object_id(e, vm, id, "m_Asset")?;
            let next = e.world()?.try_id(&a[1]);
            if old != next {
                props::set_object(e, id, "m_Asset", &a[1])?;
                let now = e.clock()?.frame as u32 as u64;
                let mut m = manager(e)?;
                m.instances.remove(&id);
                if let Some(pool) = old.and_then(|asset| m.batches.pools.get_mut(&asset))
                    && let Some(i) = pool
                        .active
                        .iter()
                        .position(|batch| batch.members.contains(&id))
                {
                    let batch = &mut pool.active[i];
                    batch.members.retain(|&member| member != id);
                    if batch.members.is_empty() {
                        batch.released = now;
                        pool.inactive.push(pool.active.swap_remove(i));
                    }
                }
            }
            Ok(None)
        },
    );
    for (field, lifetime) in [("batchEmptyLifetime", true), ("maxCapacity", false)] {
        if !lifetime && !e.since(2023, 2) {
            continue;
        }
        on(
            vm,
            e,
            MAN,
            &[&format!("get_{field}")],
            0,
            true,
            move |e, _, _| {
                let b = &manager(e)?.batches;
                let n = if lifetime { b.lifetime } else { b.max_capacity };
                Ok(Some(Value::I32(n as i32)))
            },
        );
        on(
            vm,
            e,
            MAN,
            &[&format!("set_{field}")],
            1,
            true,
            move |e, _, a| {
                let n = a[0].as_i32()? as u32;
                let mut m = manager(e)?;
                if lifetime {
                    m.batches.lifetime = n;
                } else {
                    m.batches.max_capacity = n;
                }
                Ok(None)
            },
        );
    }
    on(vm, e, MAN, &["CleanupEmptyBatches"], 1, true, |e, vm, a| {
        refresh(e, vm, None)?;
        let force = bool_arg(&a[0])?;
        let now = e.clock()?.frame as u32 as u64;
        let b = &mut manager(e)?.batches;
        for p in b.pools.values_mut() {
            p.cleanup(now, b.lifetime, force);
        }
        Ok(None)
    });
    on(
        vm,
        e,
        MAN,
        &["GetBatchInfo_Injected"],
        3,
        true,
        |e, vm, a| {
            refresh(e, vm, None)?;
            let id = e.world()?.try_id(&a[0]);
            let index = a[1].as_i32()? as u32 as usize;
            // 19009d3 reads active slots only and writes two zero words for a miss.
            let (cap, count) = {
                let b = &manager(e)?.batches;
                id.and_then(|id| b.pools.get(&id))
                    .and_then(|p| p.active.get(index))
                    .map(|b| (b.capacity, b.members.len()))
                    .unwrap_or_default()
            };
            let info = record(
                e,
                vm,
                INFO,
                [
                    ("capacity", Value::I32(cap as i32)),
                    ("activeInstanceCount", Value::I32(count as i32)),
                ],
            )?;
            put(vm, &a[2], info)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        MAN,
        &["GetBatchedEffectInfo_Injected"],
        2,
        true,
        |e, vm, a| {
            refresh(e, vm, None)?;
            let id = e.world()?.try_id(&a[0]);
            let info = summary(e, vm, id)?;
            put(vm, &a[1], info)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        MAN,
        &["GetBatchedEffectInfos"],
        1,
        true,
        |e, vm, a| {
            let list = a[0].as_object()?;
            refresh(e, vm, None)?;
            let ids: Vec<_> = manager(e)?.batches.pools.keys().copied().collect();
            let rows = ids
                .into_iter()
                .map(|id| summary(e, vm, Some(id)))
                .collect::<R<Vec<_>>>()?;
            vm.list_assign(list, rows)?;
            Ok(None)
        },
    );
    if !e.since(6000, 5) {
        return;
    }
    for (name, field, default) in [
        ("allowInstancing", "m_AllowInstancing", true),
        (
            "releaseInstanceWhenDisabled",
            "m_ReleaseInstanceOnDisable",
            false,
        ),
    ] {
        on(
            vm,
            e,
            FX,
            &[&format!("get_{name}")],
            0,
            false,
            move |e, _, a| {
                let id = e.world()?.id(&a[0])?;
                Ok(boolean(props::with_fields(e, id, |f, _| {
                    f.bool(field).unwrap_or(default)
                })?))
            },
        );
        on(
            vm,
            e,
            FX,
            &[&format!("set_{name}")],
            1,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let value = bool_arg(&a[1])?;
                props::update_fields(e, id, |f| props::set_field(f, field, Field::Bool(value)))?;
                // 1905394 reassigns the slot even when allowInstancing is
                // unchanged. The release flag only affects disabled instances.
                refresh(e, vm, default.then_some(id))?;
                Ok(None)
            },
        );
    }
    on(
        vm,
        e,
        FX,
        &["RecreateBatchInstance"],
        0,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            refresh(e, vm, Some(id))?;
            Ok(None)
        },
    );
}

#[cfg(test)]
mod tests;
