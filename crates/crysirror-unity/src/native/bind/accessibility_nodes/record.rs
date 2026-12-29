// SPDX-License-Identifier: MPL-2.0
//! Linux x86-64 Unity 6000.7, SetAccessibilityNodeDataPtr (0x1cbace0).
//! This is assignment to a non-blittable native object. In particular its
//! strings are UTF-8 and its vector does not retain a managed array pin.
use super::*;
use crysirror_dotnet::clr::runtime::NativeBufferBorrow;

const SIZE: usize = 0xb8;
const STRINGS: [usize; 3] = [0x20, 0x48, 0x70];

struct Payload {
    dest: NativeBufferBorrow,
    blocks: Vec<(usize, usize, NativeBufferBorrow)>,
    undo: Vec<(usize, Vec<u8>)>,
}

impl Payload {
    fn store(
        &mut self,
        vm: &mut Runtime,
        at: usize,
        bytes: &[u8],
        old: Option<&Payload>,
    ) -> R<(usize, usize)> {
        if let Some(&(_, addr, owner)) = old.and_then(|o| o.blocks.iter().find(|b| b.0 == at)) {
            if bytes.len() <= owner.len() {
                if vm.borrow_native_buffer(addr, owner.len())? != owner {
                    return Err(host("stale accessibility backing allocation"));
                }
                if !bytes.is_empty() {
                    self.undo.push((addr, vm.read_native(addr, bytes.len())?));
                    vm.write_native(addr, bytes)?;
                }
                self.blocks.push((at, addr, owner));
                return Ok((addr, owner.len()));
            }
        }
        if bytes.is_empty() {
            return Ok((0, 0));
        }
        let addr = vm.allocate_domain_storage(bytes.len(), 16)?;
        let result = vm
            .write_native(addr, bytes)
            .and_then(|()| vm.borrow_native_buffer(addr, bytes.len()));
        match result {
            Ok(owner) => self.blocks.push((at, addr, owner)),
            Err(err) => {
                vm.release_domain_storage(addr)?;
                return Err(err);
            }
        }
        Ok((addr, bytes.len()))
    }

    fn release(self, vm: &mut Runtime, keep: Option<&Payload>) {
        for (addr, bytes) in self.undo {
            let _ = vm.write_native(addr, &bytes);
        }
        // Only allocations obtained here are ours. Never interpret a pointer
        // read from the caller's record as permission to release its storage.
        for (at, addr, owner) in self.blocks {
            if keep.is_some_and(|o| o.blocks.contains(&(at, addr, owner))) {
                continue;
            }
            if vm.borrow_native_buffer(addr, owner.len()).ok() == Some(owner) {
                let _ = vm.release_domain_storage(addr);
            }
        }
    }
}

fn put(buf: &mut [u8], at: usize, n: usize) {
    buf[at..at + 8].copy_from_slice(&(n as u64).to_le_bytes());
}

fn copy_data(
    vm: &mut Runtime,
    e: &Shared,
    node: &Value,
    record: &mut [u8],
    storage: &mut Payload,
    old: Option<&Payload>,
) -> R<()> {
    // 0x1cbadbf..0x1cbade8 and 0xde22ed: capacity is encoded in
    // elements << 1. The allocator labels (+8 and string+32) belong to dest.
    let children = get_field(vm, node, "<childIds>k__BackingField")?;
    let bytes = if children.is_null() {
        Vec::new()
    } else {
        let int = vm.builtin("System.Int32");
        let (dims, bytes) = vm.native_array_image(&children, &int)?;
        if dims.len() != 1 {
            return Err(host("expected one-dimensional accessibility child IDs"));
        }
        bytes.into_owned()
    };
    let (ptr, capacity) = storage.store(vm, 0, &bytes, old)?;
    put(record, 0, ptr);
    put(record, 16, bytes.len() / 4);
    put(
        record,
        24,
        if capacity == 0 {
            1
        } else {
            (capacity / 4) << 1
        },
    );
    // 0xe6d8b0/0xe6f910: up to 31 bytes inline, then pointer, capacity,
    // length and storage tag (top two bits of byte 31).
    for (at, name) in STRINGS.into_iter().zip(["label", "value", "hint"]) {
        let text = get_field(vm, node, &format!("<{name}>k__BackingField"))?;
        let mut bytes = if text.is_null() {
            Vec::new()
        } else {
            String::from_utf16_lossy(&vm.string_value(&text)?).into_bytes()
        };
        let len = bytes.len();
        if len <= 31 && !old.is_some_and(|o| o.blocks.iter().any(|b| b.0 == at)) {
            record[at..at + len].copy_from_slice(&bytes);
            record[at + 31] = 31 - len as u8;
        } else {
            bytes.push(0);
            let (ptr, capacity) = storage.store(vm, at, &bytes, old)?;
            put(record, at, ptr);
            put(record, at + 8, capacity - 1);
            put(record, at + 16, len);
            record[at + 31] = 0x40;
        }
    }
    // 0x1cbb32d..0x1cbb398: Rect, two signed IDs, two byte enums,
    // then five explicitly normalized booleans.
    let frame = get_field(vm, node, "<frame>k__BackingField")?;
    let frame = e.layouts.rect(vm, &frame)?;
    for (dst, f) in record[0x98..0xa8].chunks_exact_mut(4).zip(frame) {
        dst.copy_from_slice(&f.to_le_bytes());
    }
    for (at, name) in [(0xa8, "nodeId"), (0xac, "parentId")] {
        let value = get_field(vm, node, &format!("<{name}>k__BackingField"))?.as_i32()?;
        record[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    for (i, name) in [
        "role",
        "state",
        "isActive",
        "allowsDirectInteraction",
        "implementsInvoked",
        "implementsScrolled",
        "implementsDismissed",
    ]
    .iter()
    .enumerate()
    {
        let value = get_field(vm, node, &format!("<{name}>k__BackingField"))?.as_i32()?;
        record[0xb0 + i] = if i < 2 {
            value as u8
        } else {
            u8::from(value != 0)
        };
    }
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, engine: &Shared, data: TypeHandle) {
    let records = Mutex::new(HashMap::<usize, Payload>::new());
    let e = engine.clone();
    vm.bind_named(
        SERVICE,
        "SetAccessibilityNodeDataPtr_Injected",
        2,
        true,
        move |vm, a| {
            let ptr = a[0].as_native_int()? as usize;
            let dest = vm.borrow_native_buffer(ptr, SIZE)?;
            let node = managed_utf16::typed_referenced_value(vm, &a[1], &data)?;
            let mut record = vm.read_native_buffer_borrow(dest)?;
            let mut owners = lock(&records, "accessibility records")?;
            // Do not allow one output object to overwrite another live
            // object, or a buffer whose owner may be reclaimed just below.
            for (&addr, prior) in owners.iter() {
                let overlaps = |start: usize, len: usize| {
                    ptr < start.saturating_add(len) && start < ptr.saturating_add(SIZE)
                };
                if addr != ptr
                    && overlaps(addr, SIZE)
                    && vm.borrow_native_buffer(addr, SIZE).ok() == Some(prior.dest)
                {
                    return Err(host("overlapping accessibility records"));
                }
                for &(_, base, owner) in &prior.blocks {
                    if overlaps(base, owner.len())
                        && vm.borrow_native_buffer(base, owner.len()).ok() == Some(owner)
                    {
                        return Err(host("accessibility destination aliases backing storage"));
                    }
                }
            }
            owners.retain(|&addr, previous| {
                if vm.borrow_native_buffer(addr, SIZE).ok() == Some(previous.dest) {
                    return true;
                }
                let stale = Payload {
                    dest: previous.dest,
                    blocks: std::mem::take(&mut previous.blocks),
                    undo: Vec::new(),
                };
                stale.release(vm, None);
                false
            });
            if !owners.contains_key(&ptr)
                && (record[..8] != [0; 8] || STRINGS.iter().any(|&i| record[i + 31] >= 0x40))
            {
                return Err(host("cannot replace foreign accessibility backing storage"));
            }
            // Retain caller labels/padding. Prepare independently so a failed
            // conversion leaves the previous object and its references valid.

            for at in STRINGS {
                record[at..at + 32].fill(0);
            }
            let mut storage = Payload {
                dest,
                blocks: Vec::with_capacity(4),
                undo: Vec::new(),
            };
            let result = copy_data(vm, &e, &node, &mut record, &mut storage, owners.get(&ptr))
                .and_then(|()| vm.write_native(ptr, &record));
            if let Err(err) = result {
                storage.release(vm, owners.get(&ptr));
                return Err(err);
            }
            storage.undo.clear();
            if let Some(old) = owners.insert(ptr, storage) {
                old.release(vm, owners.get(&ptr));
            }
            Ok(None)
        },
    );
}

#[cfg(test)]
pub(super) fn check_original(
    vm: &mut Runtime,
    e: &Shared,
    asm: usize,
    r: &crysirror_dotnet::clr::value::ManagedByRef,
) -> anyhow::Result<()> {
    let set = |vm: &mut Runtime, prop: &str, val: Value| -> R<()> {
        let method = vm.find_method(asm, DATA, &format!("set_{prop}"), 1)?;
        vm.invoke(method, &[Value::ByRef(r.clone()), val])?;
        Ok(())
    };
    let write = |vm: &mut Runtime, addr: usize| -> R<()> {
        let data = vm.read_byref(r)?;
        vm.invoke_static(
            asm,
            SERVICE,
            "SetAccessibilityNodeDataPtr",
            &[Value::NativeInt(addr as isize), data],
        )?;
        Ok(())
    };
    let word =
        |bytes: &[u8], at: usize| usize::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
    let frame = e.layouts.new_rect(vm, [-7.25, 3., 16., 64.])?;
    set(vm, "frame", frame)?;
    let value = Value::Object(vm.string(&"A".repeat(31))?);
    let long = "🧭".repeat(8);
    let hint = Value::Object(vm.string(&long)?);
    set(vm, "value", value)?;
    set(vm, "hint", hint)?;
    for (key, v) in [
        ("parentId", -1),
        ("role", 1),
        ("state", 2),
        ("isActive", 1),
        ("allowsDirectInteraction", 0),
        ("implementsInvoked", 1),
        ("implementsScrolled", 0),
        ("implementsDismissed", 1),
    ] {
        set(vm, key, Value::I32(v))?;
    }
    let addr = vm.allocate_domain_storage(SIZE, 16)?;
    vm.fill_guest_memory(addr, 0, SIZE)?;
    vm.write_native(addr + 8, &[9])?;
    vm.write_native(addr + 0xb7, &[0x6b])?;
    write(vm, addr)?;
    let bytes = vm.read_native(addr, SIZE)?;
    assert_eq!(bytes[8], 9);
    assert_eq!(word(&bytes, 16), 2);
    assert_eq!(word(&bytes, 24) >> 1, 2);
    let children = word(&bytes, 0);
    assert_eq!(vm.read_native(children, 8)?, [32, 0, 0, 0, 33, 0, 0, 0]);
    let label = "読み上げ 🧭".as_bytes();
    assert_eq!(&bytes[0x20..0x20 + label.len()], label);
    assert_eq!(bytes[0x3f], 31 - label.len() as u8);
    assert_eq!(&bytes[0x48..0x67], &[b'A'; 31]);
    assert_eq!(bytes[0x67], 0);
    assert_eq!(bytes[0x8f] >> 6, 1);
    assert_eq!(word(&bytes, 0x80), 32);
    let hint = word(&bytes, 0x70);
    assert_eq!(vm.read_native(hint, 33)?, format!("{long}\0").into_bytes());
    assert_eq!(bytes[0x98..0x9c], (-7.25f32).to_le_bytes());
    assert_eq!(bytes[0xa8..0xac], 31i32.to_le_bytes());
    assert_eq!(bytes[0xac..0xb0], (-1i32).to_le_bytes());
    assert_eq!(bytes[0xb0..], [1, 2, 1, 0, 1, 0, 1, 0x6b]);
    assert!(write(vm, 0).is_err());
    assert!(write(vm, addr + 1).is_err());
    assert_eq!(vm.read_native(addr, SIZE)?, bytes);
    set(vm, "childIds", Value::Null)?;
    set(vm, "hint", Value::Null)?;
    write(vm, addr)?;
    let reset = vm.read_native(addr, SIZE)?;
    assert_eq!(word(&reset, 16), 0);
    assert_eq!(word(&reset, 0), children);
    assert_eq!(word(&reset, 0x70), hint);
    assert_eq!(word(&reset, 0x80), 0);
    assert_eq!(vm.read_native(hint, 1)?, [0]);
    let other = vm.allocate_domain_storage(SIZE, 16)?;
    vm.fill_guest_memory(other, 0, SIZE)?;
    vm.release_domain_storage(addr)?;
    assert!(write(vm, addr).is_err());
    write(vm, other)?;
    assert!(vm.borrow_native_buffer(children, 1).is_err());
    assert!(vm.borrow_native_buffer(hint, 1).is_err());
    vm.release_domain_storage(other)?;
    Ok(())
}
