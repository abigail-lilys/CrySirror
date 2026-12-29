// SPDX-License-Identifier: MPL-2.0
//! Standalone PhysicsHandles have no associated body or world. Unity 6000.7
//! Linux Player 0x162a600 / 0x162a7f0 shares the free list across both creates.
//! The first generation is zero, unlike body handles.
use super::*;

const POOL: u64 = 0xffff << 32;
#[derive(Default)]
pub(in super::super) struct Pool {
    slots: Vec<u64>,
    free: Vec<usize>,
}

impl Pool {
    fn allocate(&mut self, count: usize) -> R<Vec<u64>> {
        let fresh = count.saturating_sub(self.free.len());
        if self.slots.len() + fresh > crate::MAX_OBJECTS {
            return Err(host("physics handle storage limit"));
        }
        let mut handles = Vec::with_capacity(count);
        for _ in 0..count {
            let index = self.free.pop().unwrap_or_else(|| {
                self.slots.push(POOL);
                self.slots.len() - 1
            });
            let slot = &mut self.slots[index];
            *slot |= index as u64 + 1;
            handles.push(*slot);
        }
        Ok(handles)
    }

    fn valid(&self, id: u64) -> bool {
        let slot = id as u32;
        slot != 0 && self.slots.get(slot as usize - 1) == Some(&id)
    }

    // 0x162acf0 walks the input from the end. Stale, foreign and duplicate
    // entries must never return a live slot to the free list twice.
    fn release(&mut self, handles: impl DoubleEndedIterator<Item = u64>) -> bool {
        let mut all_valid = true;
        for id in handles.rev() {
            if !self.valid(id) {
                all_valid = false;
                continue;
            }
            let index = id as u32 as usize - 1;
            self.slots[index] = POOL | (id & (0xffff << 48)).wrapping_add(1 << 48);
            self.free.push(index);
        }
        all_valid
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    api.bind(vm, e, "PhysicsHandle_IsValid_Injected", 1, |e, vm, a| {
        let id = body_id(vm, &a[0])?;
        if id & POOL != POOL {
            e.warn("PhysicsHandle.isValid requires a pool handle");
        }
        Ok(boolean(store(e)?.dynamics.pool.valid(id)))
    });
    api.bind(
        vm,
        e,
        "PhysicsHandle_DestroyBatch_Injected",
        1,
        |e, vm, a| {
            let bytes = batch::records(vm, &a[0], 8)?;
            let ids = bytes
                .chunks_exact(8)
                .map(|row| u64::from_le_bytes(row.try_into().unwrap()));
            if !store(e)?.dynamics.pool.release(ids) {
                e.warn("PhysicsHandle.DestroyBatch ignored invalid handles");
            }
            Ok(None)
        },
    );
    for (method, arity) in [
        ("PhysicsHandle_Create_Injected", 1),
        ("PhysicsHandle_CreateBatch_Injected", 3),
    ] {
        api.bind(vm,e,method,arity,move |e,vm,a|{
            let count = if arity == 1 { 1 } else {
                let n = a[0].as_i32()?;
                // The native error result is an empty PhysicsBuffer with
                // Allocator.None, not an exception or a placeholder handle.
                if !(1..=100_000).contains(&n) || !(2..=4).contains(&a[1].as_i32()?) {
                    e.warn("PhysicsHandle.CreateBatch expects 1..=100000 and Temp, TempJob or Persistent");
                    return api.buffer(e,vm,&Value::I32(1),&a[2],&[],8);
                }
                n as usize
            };
            let ids = store(e)?.dynamics.pool.allocate(count)?;
            let result = if arity == 1 {
                api.out(e,vm,"PhysicsHandle",&ids[0].to_le_bytes(),&a[0])
            } else {
                api.handles(e,vm,&a[1],&a[2],ids.iter().copied().map(u64::to_le_bytes))
            };
            if result.is_err() {
                store(e)?.dynamics.pool.release(ids.into_iter());
            }
            result
        });
    }
}

#[test]
fn pool_rejects_foreign_handles_and_recycles_in_batch_order() -> R<()> {
    let mut pool = Pool::default();
    let handles = pool.allocate(100_000)?;
    assert_eq!(handles[0], POOL | 1);
    assert_eq!(handles[99_999], POOL | 100_000);
    assert!(!pool.release([0, 1, POOL, POOL | 100_001].into_iter()));
    assert!(pool.valid(handles[0]));
    assert!(pool.release(handles.into_iter()));
    assert_eq!(
        pool.allocate(2)?,
        [POOL | 1 | (1 << 48), POOL | 2 | (1 << 48)]
    );
    assert!(!pool.valid(POOL | 1));
    Ok(())
}
