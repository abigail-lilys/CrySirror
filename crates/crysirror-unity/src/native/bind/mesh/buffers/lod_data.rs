// SPDX-License-Identifier: MPL-2.0
//! MeshData owns a private copy of LOD descriptors, sharing no mutable
//! rows with the source Mesh. Applying publishes them with the index block.
use super::{DATA, Descriptor, Staged, staged, store, writable};
use crate::native::{
    R, Shared,
    bind::{
        extras::get_field,
        managed_utf16::typed_referenced_value,
        mesh::{lod::invalid, modern_submesh_buffer::core, modern_triangle_readback::edit_struct},
    },
    gfx::MeshLods,
    host, math,
};
use crysirror_dotnet::clr::{Runtime, Value, runtime::MethodKey};

fn count(s: &Staged) -> usize {
    s.lods.as_ref().map_or(1, |table| table.count)
}

fn relative(s: &Staged, i: i32, level: i32) -> R<[u32; 2]> {
    let d = s
        .submeshes
        .get(i as usize)
        .ok_or_else(|| invalid("Invalid MeshData submesh"))?;
    if level < 0 || s.lods.is_none() {
        return Ok([0, d.index_count as u32]);
    }
    if level as usize >= count(s) {
        return Err(invalid("Invalid MeshData level"));
    }
    Ok(s.lods
        .as_ref()
        .and_then(|t| t.ranges.get(i as usize))
        .map_or([0, d.index_count as u32], |row| row[level as usize]))
}

pub(super) fn selected(s: &Staged, i: i32, level: i32) -> R<Descriptor> {
    let [at, n] = relative(s, i, level)?;
    let mut d = s.submeshes[i as usize];
    if at
        .checked_add(n)
        .is_none_or(|end| end > d.index_count as u32)
    {
        return Err(invalid("MeshData level exceeds submesh"));
    }
    d.index_start = d
        .index_start
        .checked_add(at as i32)
        .ok_or_else(|| invalid("MeshData index start overflow"))?;
    d.index_count = n as i32;
    Ok(d)
}

fn resize(s: &mut Staged, n: usize, limit: Option<usize>) -> R<()> {
    let entries = n
        .checked_mul(s.submeshes.len().max(1))
        .ok_or_else(|| host("MeshData level overflow"))?;
    if n == 0 || entries > crate::MAX_OBJECTS || limit.is_some_and(|l| entries > l / 8) {
        return Err(invalid("MeshData LOD count exceeds budget"));
    }
    if n == 1 {
        if s.lods.is_some() {
            s.submeshes = (0..s.submeshes.len())
                .map(|i| selected(s, i as i32, 0))
                .collect::<R<_>>()?;
            s.lods = None;
        }
        return Ok(());
    }
    let table = s.lods.get_or_insert_with(|| {
        Box::new(MeshLods {
            count: n,
            ranges: Vec::new(),
        })
    });
    table.count = n;
    table.ranges.resize_with(s.submeshes.len(), Vec::new);
    for (row, d) in table.ranges.iter_mut().zip(&s.submeshes) {
        row.resize(n, [0, d.index_count as u32]);
    }
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const PTR: &str = "System.IntPtr";
    const INT: &str = "System.Int32";
    const CURVE: &str = "UnityEngine.Mesh+LodSelectionCurve&";
    const RANGE: &str = "UnityEngine.MeshLodRange&";
    let Some(asm) = core(vm, e) else { return };
    let (Ok(curve), Ok(range)) = (
        vm.find_type(asm, CURVE.trim_end_matches('&')),
        vm.find_type(asm, RANGE.trim_end_matches('&')),
    ) else {
        return;
    };
    for (name, params) in [
        ("GetLodCount", &[PTR][..]),
        ("SetLodCount", &[PTR, INT]),
        ("GetLodSelectionCurve_Injected", &[PTR, CURVE]),
        ("SetLodSelectionCurve_Injected", &[PTR, CURVE]),
        ("GetLod_Injected", &[PTR, INT, INT, RANGE]),
        (
            "SetLod_Injected",
            &[
                PTR,
                INT,
                INT,
                RANGE,
                "UnityEngine.Rendering.MeshUpdateFlags",
            ],
        ),
    ] {
        if vm.find_method(asm, DATA, name, params.len()).is_err() {
            continue;
        }
        let (e, range, curve) = (e.clone(), range.clone(), curve.clone());
        vm.bind(MethodKey::new(DATA, name, params, true), move |vm, a| {
            let this = &a[0];
            match name {
                "GetLodCount" => {
                    return staged(&e, this, |s| Ok(Some(Value::I32(count(s) as i32))));
                }
                "SetLodCount" => {
                    let mut s = writable(&e, this)?;
                    let n = usize::try_from(a[1].as_i32()?)
                        .map_err(|_| invalid("Negative MeshData LOD count"))?;
                    resize(&mut s, n, vm.resource_limits().max_native_allocation_bytes)?;
                    store(&e, this, s)?;
                }
                "GetLodSelectionCurve_Injected" => {
                    let [s, b] = staged(&e, this, |s| Ok(s.lod_curve))?;
                    let mut v = typed_referenced_value(vm, &a[1], &curve)?;
                    edit_struct(
                        vm,
                        &mut v,
                        &[("m_LodSlope", Value::F32(s)), ("m_LodBias", Value::F32(b))],
                    )?;
                    math::put(vm, &a[1], v)?;
                }
                "SetLodSelectionCurve_Injected" => {
                    let mut s = writable(&e, this)?;
                    let v = typed_referenced_value(vm, &a[1], &curve)?;
                    let slope = get_field(vm, &v, "m_LodSlope")?.as_f32()?;
                    if slope.is_nan() || slope <= 0.001 {
                        return Err(invalid("LodSlope needs to be set to a positive number."));
                    }
                    s.lod_curve = [slope, get_field(vm, &v, "m_LodBias")?.as_f32()?];
                    store(&e, this, s)?;
                }
                "GetLod_Injected" => {
                    let [at, n] =
                        staged(&e, this, |s| relative(s, a[1].as_i32()?, a[2].as_i32()?))?;
                    let mut out = typed_referenced_value(vm, &a[3], &range)?;
                    edit_struct(
                        vm,
                        &mut out,
                        &[
                            ("m_IndexStart", Value::I32(at as i32)),
                            ("m_IndexCount", Value::I32(n as i32)),
                        ],
                    )?;
                    math::put(vm, &a[3], out)?;
                }
                "SetLod_Injected" => {
                    let mut s = writable(&e, this)?;
                    let i = a[1].as_i32()? as usize;
                    let level = a[2].as_i32()? as usize;
                    let size = s
                        .submeshes
                        .get(i)
                        .ok_or_else(|| invalid("Invalid submesh"))?
                        .index_count as u32;
                    let n = count(&s);
                    if n < 2 || level >= n {
                        return Err(invalid("Invalid MeshData level"));
                    }
                    let entry = typed_referenced_value(vm, &a[3], &range)?;
                    let at = get_field(vm, &entry, "m_IndexStart")?.as_i32()? as u32;
                    let len = get_field(vm, &entry, "m_IndexCount")?.as_i32()? as u32;
                    if a[4].as_i32()? & 16 == 0 && (at > size || len > size - at) {
                        return Err(invalid("LOD range exceeds submesh"));
                    }
                    if s.lods.as_ref().is_none_or(|t| i >= t.ranges.len()) {
                        resize(&mut s, n, vm.resource_limits().max_native_allocation_bytes)?;
                    }
                    s.lods.as_mut().unwrap().ranges[i][level] = [at, len];
                    store(&e, this, s)?;
                }
                _ => return Err(host("unknown MeshData LOD operation")),
            }
            Ok(None)
        });
    }
}
