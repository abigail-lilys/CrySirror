// SPDX-License-Identifier: MPL-2.0
//! `AsyncReadManager`: reads by name, and since 2021.2 through opened
//! `FileHandle`s. Work finishes when issued, so every handle a script sees is
//! already complete; reads that name a job dependency complete that job first.
use super::super::extras::{get_field, put_fields};
use super::super::jobs;
use super::super::on;
use crate::native::math::{bool_arg, boolean, put};
use crate::native::{Engine, R, Shared, host, text};
use crysirror_core::service::AssetReader;
use crysirror_dotnet::clr::{Runtime, Value};
use std::{collections::BTreeMap, sync::Arc};

const MANAGER: &str = "Unity.IO.LowLevel.Unsafe.AsyncReadManager";
const METRICS: &str = "Unity.IO.LowLevel.Unsafe.AsyncReadManagerMetrics";
const READ: &str = "Unity.IO.LowLevel.Unsafe.ReadHandle";
const FILE: &str = "Unity.IO.LowLevel.Unsafe.FileHandle";

const COMPLETE: i32 = 0;
const FAILED: i32 = 2;
const TRUNCATED: i32 = 4;
/// ReadCommand: `void* Buffer; long Offset; long Size`.
const COMMAND: usize = 24;
const LARGEST_READ: i64 = 256 << 20;

struct Read {
    status: i32,
    /// Bytes delivered by each command.
    bytes: Vec<u64>,
    /// Guest copy of `bytes`, made when a script asks for its address.
    table: usize,
}

#[derive(Default)]
pub(super) struct Reads {
    next: isize,
    reads: BTreeMap<isize, Read>,
    /// Opened files; `None` failed to open.
    files: BTreeMap<isize, Option<Arc<dyn AssetReader>>>,
    collecting: bool,
}

pub(super) fn open(e: &Engine, name: &str) -> R<Arc<dyn AssetReader>> {
    if name.starts_with("ns:/") { return super::content::mounted(e, name); }
    let (mount, relative) = crate::player_paths::scope_read(&*e.storage, name)?;
    let path = crysirror_core::path::VfsPath::new(mount, &relative).map_err(|err| host(err.to_string()))?;
    e.storage.open_read(&path).map_err(|err| host(err.to_string()))
}

fn perform(e: &Engine, vm: &mut Runtime, file: Option<&dyn AssetReader>, base: usize, count: usize) -> R<Read> {
    let mut read = Read { status: COMPLETE, bytes: Vec::with_capacity(count.min(1024)), table: 0 };
    for i in 0..count {
        let command = vm.read_native(base + i * COMMAND, COMMAND)?;
        let part = |at: usize| i64::from_le_bytes(command[at..at + 8].try_into().unwrap());
        let (buffer, offset, size) = (part(0) as usize, part(8), part(16));
        let mut done = 0;
        if let Some(file) = file.filter(|_| offset >= 0 && (0..=LARGEST_READ).contains(&size)) {
            let mut data = vec![0u8; size as usize];
            while done < data.len() {
                match file.read_at(offset as u64 + done as u64, &mut data[done..]) {
                    Ok(0) => break,
                    Ok(n) => done += n,
                    Err(_) => {
                        read.status = FAILED;
                        break;
                    }
                }
            }
            if done != 0 {
                vm.write_native(buffer, &data[..done])?;
            }
            if done < data.len() && read.status == COMPLETE {
                read.status = if e.since(2021, 2) { TRUNCATED } else { FAILED };
            }
        } else {
            read.status = FAILED;
        }
        read.bytes.push(done as u64);
    }
    Ok(read)
}

fn publish(e: &Engine, vm: &mut Runtime, read: Read, out: &Value) -> R<Option<Value>> {
    let id = {
        let mut s = super::lock(e)?;
        s.files.next += 1;
        let id = s.files.next;
        s.files.reads.insert(id, read);
        id
    };
    put_fields(vm, out, &[("ptr", Value::NativeInt(id)), ("version", Value::I32(0))])?;
    Ok(None)
}

fn read_id(vm: &Runtime, handle: &Value) -> R<isize> {
    get_field(vm, handle, "ptr")?.as_native_int()
}

fn file_id(vm: &Runtime, handle: &Value) -> R<isize> {
    get_field(vm, handle, "fileCommandPtr")?.as_native_int()
}

/// Read through an opened file with a `ReadCommandArray` in guest memory.
fn read_file(e: &Engine, vm: &mut Runtime, handle: &Value, array: &Value, out: &Value) -> R<Option<Value>> {
    let id = file_id(vm, handle)?;
    let file = super::lock(e)?.files.files.get(&id).cloned().ok_or_else(|| host("read through a closed FileHandle"))?;
    let record = vm.read_native(array.as_native_int()? as usize, 12)?;
    let commands = u64::from_le_bytes(record[..8].try_into().unwrap()) as usize;
    let count = i32::from_le_bytes(record[8..].try_into().unwrap()).max(0) as usize;
    let read = perform(e, vm, file.as_deref(), commands, count)?;
    publish(e, vm, read, out)
}

fn finished_job(e: &Engine, vm: &mut Runtime, out: &Value) -> R<Option<Value>> {
    let done = jobs::handle(e, vm, 0)?;
    put(vm, out, done)?;
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // 2020.2 added the asset name, type and subsystem that metrics group by.
    for arity in [4usize, 7] {
        on(vm, e, MANAGER, &["ReadInternal_Injected"], arity, true, move |e, vm, a| {
            let file = open(e, &text(vm, &a[0])?).ok();
            let read = perform(e, vm, file.as_deref(), a[1].as_native_int()? as usize, a[2].as_i32()? as u32 as usize)?;
            publish(e, vm, read, &a[arity - 1])
        });
    }
    // FileInfoResult: `long FileSize; FileState (0 absent, 1 exists)`.
    on(vm, e, MANAGER, &["GetFileInfoInternal_Injected"], 3, true, |e, vm, a| {
        let size = open(e, &text(vm, &a[0])?).ok().and_then(|f| f.len().ok());
        let mut info = [0u8; 12];
        if let Some(size) = size {
            info[..8].copy_from_slice(&size.to_le_bytes());
            info[8] = 1;
        }
        vm.write_native(a[1].as_native_int()? as usize, &info)?;
        publish(e, vm, Read { status: COMPLETE, bytes: Vec::new(), table: 0 }, &a[2])
    });
    on(vm, e, MANAGER, &["OpenFileAsync_Internal_Injected"], 2, true, |e, vm, a| {
        let file = open(e, &text(vm, &a[0])?).ok();
        let id = {
            let mut s = super::lock(e)?;
            s.files.next += 1;
            let id = s.files.next;
            s.files.files.insert(id, file);
            id
        };
        put_fields(vm, &a[1], &[("fileCommandPtr", Value::NativeInt(id)), ("version", Value::I32(0))])?;
        Ok(None)
    });
    on(vm, e, MANAGER, &["CloseFileAsync_Injected"], 3, true, |e, vm, a| {
        jobs::wait(e, vm, &a[1])?;
        let id = file_id(vm, &a[0])?;
        super::lock(e)?.files.files.remove(&id);
        finished_job(e, vm, &a[2])
    });
    // Files are not kept open between reads by name.
    on(vm, e, MANAGER, &["CloseCachedFileAsync_Injected"], 3, true, |e, vm, a| {
        jobs::wait(e, vm, &a[1])?;
        finished_job(e, vm, &a[2])
    });
    on(vm, e, MANAGER, &["ReadWithHandlesInternal_NativeCopy_Injected"], 3, true, |e, vm, a| read_file(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, MANAGER, &["ReadWithHandlesInternal_NativePtr_Injected"], 4, true, |e, vm, a| {
        jobs::wait(e, vm, &a[2])?;
        read_file(e, vm, &a[0], &a[1], &a[3])
    });

    on(vm, e, FILE, &["IsFileHandleValid"], 1, true, |e, vm, a| {
        let id = file_id(vm, &a[0])?;
        Ok(boolean(super::lock(e)?.files.files.contains_key(&id)))
    });
    // FileStatus: 0 closed, 2 open, 3 failed to open.
    on(vm, e, FILE, &["GetFileStatus_Internal"], 1, true, |e, vm, a| {
        let id = file_id(vm, &a[0])?;
        Ok(Some(Value::I32(match super::lock(e)?.files.files.get(&id) {
            None => 0,
            Some(Some(_)) => 2,
            Some(None) => 3,
        })))
    });
    on(vm, e, FILE, &["GetJobHandle_Internal_Injected"], 2, true, |e, vm, a| finished_job(e, vm, &a[1]));

    on(vm, e, READ, &["GetReadStatus_Injected"], 1, true, |e, vm, a| {
        let id = read_id(vm, &a[0])?;
        Ok(Some(Value::I32(super::lock(e)?.files.reads.get(&id).map_or(FAILED, |r| r.status))))
    });
    on(vm, e, READ, &["IsReadHandleValid_Injected"], 1, true, |e, vm, a| {
        let id = read_id(vm, &a[0])?;
        Ok(boolean(super::lock(e)?.files.reads.contains_key(&id)))
    });
    on(vm, e, READ, &["ReleaseReadHandle_Injected"], 1, true, |e, vm, a| {
        let id = read_id(vm, &a[0])?;
        let table = super::lock(e)?.files.reads.remove(&id).map_or(0, |r| r.table);
        if table != 0 {
            vm.release_domain_storage(table)?;
        }
        Ok(None)
    });
    // A finished read cannot be cancelled any more.
    on(vm, e, READ, &["CancelInternal_Injected"], 1, true, |_, _, _| Ok(None));
    on(vm, e, READ, &["GetJobHandle_Injected"], 2, true, |e, vm, a| finished_job(e, vm, &a[1]));
    on(vm, e, READ, &["GetReadCount_Injected"], 1, true, |e, vm, a| {
        let id = read_id(vm, &a[0])?;
        Ok(Some(Value::I64(super::lock(e)?.files.reads.get(&id).map_or(0, |r| r.bytes.len() as i64))))
    });
    on(vm, e, READ, &["GetBytesRead_Injected"], 1, true, |e, vm, a| {
        let id = read_id(vm, &a[0])?;
        Ok(Some(Value::I64(super::lock(e)?.files.reads.get(&id).map_or(0, |r| r.bytes.iter().sum::<u64>() as i64))))
    });
    on(vm, e, READ, &["GetBytesReadForCommand_Injected"], 2, true, |e, vm, a| {
        let (id, index) = (read_id(vm, &a[0])?, a[1].as_i32()? as u32 as usize);
        let bytes = super::lock(e)?.files.reads.get(&id).and_then(|r| r.bytes.get(index).copied());
        bytes.map(|n| Some(Value::I64(n as i64))).ok_or_else(|| host("read command index out of range"))
    });
    on(vm, e, READ, &["GetBytesReadArray_Injected"], 1, true, |e, vm, a| {
        let id = read_id(vm, &a[0])?;
        let known = super::lock(e)?.files.reads.get(&id).map(|r| (r.table, r.bytes.clone()));
        let Some((mut table, bytes)) = known else { return Ok(Some(Value::NativeInt(0))) };
        if table == 0 && !bytes.is_empty() {
            table = vm.allocate_domain_storage(bytes.len() * 8, 8)?;
            vm.write_native(table, &bytes.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<_>>())?;
            if let Some(read) = super::lock(e)?.files.reads.get_mut(&id) {
                read.table = table;
            }
        }
        Ok(Some(Value::NativeInt(table as isize)))
    });
    metrics(vm, e);
}

/// Requests are not timed: collection can be switched on and reports none.
fn metrics(vm: &mut Runtime, e: &Shared) {
    on(vm, e, METRICS, &["IsEnabled"], 0, true, |e, _, _| Ok(boolean(super::lock(e)?.files.collecting)));
    for (name, value) in [("StartCollectingMetrics", true), ("StopCollectingMetrics", false)] {
        on(vm, e, METRICS, &[name], 0, true, move |e, _, _| {
            super::lock(e)?.files.collecting = value;
            Ok(None)
        });
    }
    on(vm, e, METRICS, &["ClearMetrics_Internal"], 0, true, |_, _, _| Ok(None));
    on(vm, e, METRICS, &["GetTotalSizeOfNonASRMReadsBytes"], 1, true, |_, _, a| {
        bool_arg(&a[0])?;
        Ok(Some(Value::I64(0)))
    });
    for (name, arity) in [("GetMetrics_Internal", 1usize), ("GetMetrics_Filtered_Internal", 2)] {
        on(vm, e, METRICS, &[name], arity, true, |e, vm, _| {
            let ty = e.managed_type(vm, "Unity.IO.LowLevel.Unsafe.AsyncReadManagerRequestMetric")?;
            Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
        });
    }
    for (name, arity) in [("GetMetrics_NoAlloc_Internal", 2usize), ("GetMetrics_NoAlloc_Filtered_Internal", 3)] {
        on(vm, e, METRICS, &[name], arity, true, |_, vm, a| {
            vm.list_assign(a[0].as_object()?, Vec::new())?;
            Ok(None)
        });
    }
    for (name, arity) in [
        ("GetSummaryMetrics_Internal", 1usize),
        ("GetSummaryMetricsWithFilters_Internal", 2),
        ("GetSummaryOfMetrics_Internal", 1),
        ("GetSummaryOfMetrics_FromContainer_Internal", 1),
        ("GetSummaryOfMetricsWithFilters_Internal", 2),
        ("GetSummaryOfMetricsWithFilters_FromContainer_Internal", 2),
    ] {
        on(vm, e, METRICS, &[name], arity, true, |e, vm, _| {
            let ty = e.managed_type(vm, "Unity.IO.LowLevel.Unsafe.AsyncReadManagerSummaryMetrics")?;
            Ok(Some(Value::Object(vm.new_object(&ty)?)))
        });
    }
}
