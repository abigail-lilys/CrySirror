// SPDX-License-Identifier: MPL-2.0
//! Bone-weight streams are owned by the mesh revision. The packed layout
//! uses word offsets from the start of the same buffer, not byte offsets.
use super::*;
use crate::{
    managed,
    native::{
        bind::{compute, props::mono6},
        gfx::MeshChannelSource,
    },
};
use crysirror_dotnet::clr::{metadata::TypeSig, runtime::MethodKey};
use std::sync::Arc;

const M: &str = "UnityEngine.Mesh";

fn packed_row(words: &[u32], vertex: usize) -> &[u32] {
    &words[words[vertex] as usize..words[vertex + 1] as usize]
}

fn unpack<const N: usize>(values: &[u32]) -> ([f32; N], [u16; N]) {
    let mut bones = [0; N];
    let mut weights = [0.; N];
    let mut sum = 0;
    for (i, &v) in values.iter().take(N).enumerate() {
        bones[i] = v as u16;
        weights[i] = (v >> 16) as f32;
        sum += v >> 16;
    }
    if sum > 0 {
        let scale = 1. / sum as f32;
        for v in &mut weights {
            *v *= scale;
        }
    }
    (weights, bones)
}

pub(crate) fn restore(data: &mut MeshData, f: &managed::Fields) -> R<()> {
    let Some(words) = f
        .fields("m_VariableBoneCountWeights")
        .and_then(|f| f.array("m_Data"))
    else {
        return Ok(());
    };
    if words.is_empty() {
        return Ok(());
    }
    let words = words
        .iter()
        .map(|v| match v {
            managed::Value::Int(x) => {
                u32::try_from(*x).map_err(|_| host("Mesh weight word out of range"))
            }
            _ => Err(host("Mesh variable weights require UInt32 words")),
        })
        .collect::<R<Vec<_>>>()?;
    apply_packed(data, words)
}

fn apply_packed(data: &mut MeshData, words: Vec<u32>) -> R<()> {
    let n = data.positions.len();
    if words.len() <= n
        || words[0] as usize != n + 1
        || words[n] as usize != words.len()
        || words[..=n]
            .windows(2)
            .any(|p| p[1] < p[0] || p[1] - p[0] > 255)
    {
        return Err(host(
            "Mesh variable influence offsets do not cover the vertex table",
        ));
    }
    let skin = Arc::make_mut(data.skin.get_or_insert_with(Default::default));
    (skin.weights, skin.joints) = (0..n).map(|i| unpack::<4>(packed_row(&words, i))).unzip();
    skin.packed_weights = words.into();
    Ok(())
}

pub(super) fn dimension(e: &Engine, id: i32, data: &MeshData) -> R<i32> {
    if data
        .skin
        .as_ref()
        .is_some_and(|s| !s.packed_weights.is_empty())
    {
        return Ok(255);
    }
    if let Some(width) = data.skin.as_ref().and_then(|s| s.weight_layout) {
        return Ok(width);
    }
    if let Some(attrs) = explicit_layout(e, id)? {
        return Ok(attrs.iter().find(|c| c.attr == 13).map_or(0, |c| c.dim));
    }
    if let MeshChannelSource::Serialized(s) = &data.channel_source {
        return Ok(s
            .channels
            .iter()
            .find(|c| c.attribute == 13)
            .map_or(0, |c| c.dimension));
    }
    Ok(
        if data.skin.as_ref().is_some_and(|s| !s.joints.is_empty()) {
            4
        } else {
            0
        },
    )
}

fn image(skin: &MeshSkin, layout: i32) -> R<Vec<u8>> {
    if layout == 255 {
        return Ok(skin
            .packed_weights
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect());
    }
    let mut out = Vec::new();
    for (i, (weights, bones)) in skin.weights.iter().zip(&skin.joints).enumerate() {
        let (mut w, b) = (*weights, *bones);
        match layout {
            1 => out.extend(u32::from(b[0]).to_le_bytes()),
            2 => {
                if !skin.packed_weights.is_empty() {
                    w[..2].copy_from_slice(&unpack::<2>(packed_row(&skin.packed_weights, i)).0);
                } else {
                    let scale = 1. / (w[0] + w[1]);
                    w[0] *= scale;
                    w[1] *= scale;
                }
                for v in &w[..2] {
                    out.extend(v.to_le_bytes());
                }
                for &v in &b[..2] {
                    out.extend(u32::from(v).to_le_bytes());
                }
            }
            4 => {
                for v in w {
                    out.extend(v.to_le_bytes());
                }
                for v in b {
                    out.extend(u32::from(v).to_le_bytes());
                }
            }
            _ => return Err(host("invalid mesh bone-weight layout")),
        }
    }
    Ok(out)
}

pub(super) fn acquire(e: &Engine, vm: &mut Runtime, id: i32, requested: i32) -> R<isize> {
    let data = mesh(e, id)?;
    let stride = match requested {
        1 | 255 => 4,
        2 => 16,
        4 => 32,
        _ => return Ok(0),
    };
    if requested > dimension(e, id, &data)? || data.positions.is_empty() {
        return Ok(0);
    }
    let Some(skin) = &data.skin else { return Ok(0) };
    if skin.joints.len() != data.positions.len() || skin.weights.len() != data.positions.len() {
        return Err(host("incomplete mesh weight stream"));
    }
    release_stale_views(e, vm)?;
    let key = (id, requested);
    let cached = e.gfx()?.weight_views.get(&key).copied();
    let address = if let Some((_, addr)) = cached {
        addr
    } else {
        let bytes = image(skin, requested)?;
        if bytes.is_empty() {
            return Ok(0);
        }
        let addr = vm.allocate_domain_storage(bytes.len(), 16)?;
        if let Err(err) = vm.write_native(addr, &bytes) {
            vm.release_domain_storage(addr)?;
            return Err(err);
        }
        e.gfx()?.weight_views.insert(key, (data.revision, addr));
        addr
    };
    let size = vm
        .domain_storage_length(address)
        .ok_or_else(|| host("expired Mesh weight storage"))?;
    // Our software skinning backend reads it as a vertex stream.
    compute::skin_view(e, address, size / stride, stride, 1)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some((asm, _)) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
    }) else {
        return;
    };
    let Ok(ty) = vm.find_type(asm, M) else { return };
    let upload = "InternalSetBoneWeights_Injected";
    if vm
        .find_method(asm, M, upload, 5)
        .and_then(|m| vm.assembly(asm)?.method(m.token))
        .is_ok_and(|d| {
            d.owner == ty.token
                && mono6::matches_call(
                    d,
                    &[TypeSig::I, TypeSig::I, TypeSig::I4, TypeSig::I, TypeSig::I4],
                    &TypeSig::Void,
                )
        })
    {
        let (engine, ty) = (e.clone(), ty.clone());
        vm.bind(
            MethodKey::new(
                M,
                upload,
                &[
                    "System.IntPtr",
                    "System.IntPtr",
                    "System.Int32",
                    "System.IntPtr",
                    "System.Int32",
                ],
                true,
            ),
            move |vm, a| {
                let obj = mono6::asset_receiver(&engine, vm, &ty, CLASS_MESH, &a[0])?;
                let id = engine.world()?.id(&obj)?;
                set_weights(&engine, vm, id, &a[1..])?;
                Ok(None)
            },
        );
    }
    for (name, ret) in [
        ("GetAllBoneWeightsArraySize_Injected", TypeSig::I4),
        ("GetAllBoneWeightsArray_Injected", TypeSig::I),
        ("GetBonesPerVertexArray_Injected", TypeSig::I),
    ] {
        if !vm
            .find_method(asm, M, name, 1)
            .and_then(|m| vm.assembly(asm)?.method(m.token))
            .is_ok_and(|d| d.owner == ty.token && mono6::matches_call(d, &[TypeSig::I], &ret))
        {
            continue;
        }
        let (engine, ty) = (e.clone(), ty.clone());
        vm.bind(
            MethodKey::new(M, name, &["System.IntPtr"], true),
            move |vm, a| {
                let obj = mono6::asset_receiver(&engine, vm, &ty, CLASS_MESH, &a[0])?;
                let id = engine.world()?.id(&obj)?;
                if name == "GetAllBoneWeightsArraySize_Injected" {
                    let (_, skin) = super::super::skin_channels::mesh_skin(&engine, id)?;
                    let n = skin
                        .as_deref()
                        .map_or(0, super::super::skin_channels::influence_count);
                    return Ok(Some(Value::I32(
                        i32::try_from(n).map_err(|_| host("bone influence count overflow"))?,
                    )));
                }
                let (weights, counts) = super::super::skin_channels::skin_view(&engine, vm, id)?;
                let p = if name == "GetAllBoneWeightsArray_Injected" {
                    weights
                } else {
                    counts
                };
                Ok(Some(Value::NativeInt(p as isize)))
            },
        );
    }
    for (name, get_layout) in [
        ("GetBoneWeightBufferLayoutInternal_Injected", true),
        ("GetBoneWeightBufferImpl_Injected", false),
    ] {
        let (params, keys, ret) = if get_layout {
            (vec![TypeSig::I], vec!["System.IntPtr"], TypeSig::I4)
        } else {
            (
                vec![TypeSig::I, TypeSig::I4],
                vec!["System.IntPtr", "System.Int32"],
                TypeSig::I,
            )
        };
        if !vm
            .find_method(asm, M, name, keys.len())
            .and_then(|m| vm.assembly(asm)?.method(m.token))
            .is_ok_and(|d| d.owner == ty.token && mono6::matches_call(d, &params, &ret))
        {
            continue;
        }
        let (engine, ty) = (e.clone(), ty.clone());
        vm.bind(MethodKey::new(M, name, &keys, true), move |vm, a| {
            let obj = mono6::asset_receiver(&engine, vm, &ty, CLASS_MESH, &a[0])?;
            let id = engine.world()?.id(&obj)?;
            Ok(Some(if get_layout {
                Value::I32(dimension(&engine, id, mesh(&engine, id)?.as_ref())?)
            } else {
                Value::NativeInt(acquire(&engine, vm, id, a[1].as_i32()?)?)
            }))
        });
    }
}

// 6000.7 Linux player InternalSetBoneWeights at 0x2d034b0, variable
// table encoder at 0x266a530. Validate every row before replacing the mesh.
fn set_weights(e: &Engine, vm: &mut Runtime, id: i32, args: &[Value]) -> R<()> {
    let count = args[1].as_i32()?;
    let n = args[3].as_i32()?;
    let data = mesh(e, id)?;
    if count == 0 {
        update(e, id, |m| {
            if let Some(s) = &mut m.skin {
                let s = Arc::make_mut(s);
                s.weights.clear();
                s.joints.clear();
                s.packed_weights = Default::default();
                s.weight_layout = Some(0);
            }
        })?;
        return Ok(());
    }
    if count as usize != data.positions.len() {
        e.warn("Mesh.SetBoneWeights requires one count per vertex");
        return Ok(());
    }
    let counts = native_bytes(vm, &args[0], 0, count, 1)?;
    if counts.contains(&0) || counts.iter().map(|&c| usize::from(c)).sum::<usize>() != n as usize {
        e.warn("Mesh.SetBoneWeights received inconsistent influence counts");
        return Ok(());
    }
    let max = counts.iter().copied().max().unwrap_or(0);
    let bytes = native_bytes(vm, &args[2], 0, n, 8)?;
    let mut input = bytes.chunks_exact(8);
    let mut next = (*data).clone();
    let mut words = vec![0u32; counts.len() + 1];
    let mut fixed = Vec::new();
    for (i, &len) in counts.iter().enumerate() {
        let mut row = Vec::with_capacity(usize::from(len));
        for bytes in input.by_ref().take(len as usize) {
            let w = f32::from_le_bytes(bytes[..4].try_into().unwrap());
            let bone = i32::from_le_bytes(bytes[4..].try_into().unwrap());
            if !w.is_finite() || w < 0. || u16::try_from(bone).is_err() {
                e.warn("Mesh.SetBoneWeights invalid weight or joint index");
                return Ok(());
            }
            row.push((w, bone as u16));
        }
        if max <= 4 {
            let mut w = [0.; 4];
            let mut b = [0u16; 4];
            for (k, (weight, joint)) in row.into_iter().enumerate() {
                w[k] = weight;
                b[k] = joint;
            }
            if max == 1 {
                w[0] = 1.;
            }
            fixed.push((w, b));
        } else {
            words[i] = words.len() as u32;
            let sum: f32 = row.iter().map(|v| v.0).sum();
            if sum <= 1e-5 || !sum.is_finite() || row.windows(2).any(|p| p[0].0 < p[1].0) {
                e.warn("Mesh.SetBoneWeights needs decreasing weights with positive sum");
                return Ok(());
            }
            let scale = 1. / sum;
            let mut remaining = 65535i32;
            for (weight, joint) in row {
                let q = (weight * scale * 65535. + 0.5) as u32;
                if q == 0 {
                    break;
                }
                remaining -= q as i32;
                words.push(q << 16 | u32::from(joint));
            }
            let start = words[i] as usize;
            words[start] = words[start].wrapping_add((remaining as u32) << 16);
        }
    }
    if max > 4 {
        words[counts.len()] = words.len() as u32;
        apply_packed(&mut next, words)?;
    } else {
        let s = Arc::make_mut(next.skin.get_or_insert_with(Default::default));
        s.packed_weights = Default::default();
        s.weight_layout = Some(i32::from(max.next_power_of_two()));
        (s.weights, s.joints) = fixed.into_iter().unzip();
    }
    e.gfx()?.store_mesh(id, next);
    Ok(())
}

#[cfg(test)]
pub(super) fn exercise(
    e: &Engine,
    vm: &mut Runtime,
    asm: usize,
    id: i32,
    asset: &Value,
) -> anyhow::Result<()> {
    let get = vm.find_method(asm, M, "GetBoneWeightBuffer", 1)?;
    let layout = vm.find_method(asm, M, "get_skinWeightBufferLayout", 0)?;
    let check = |vm: &mut Runtime, kind: i32| -> anyhow::Result<Option<Vec<u8>>> {
        let b = vm
            .invoke(get.clone(), &[asset.clone(), Value::I32(kind)])?
            .unwrap();
        if b.is_null() {
            return Ok(None);
        }
        let _hold = vm.root(b.as_object()?)?;
        let (p, size) = compute::readback_range(e, vm, &b, None)?.unwrap();
        let raw = vm.read_native(p, size)?.to_vec();
        let dispose = vm.find_method(asm, "UnityEngine.GraphicsBuffer", "Dispose", 0)?;
        vm.invoke(dispose, &[b])?;
        Ok(Some(raw))
    };
    assert_eq!(
        vm.invoke(layout.clone(), &[asset.clone()])?,
        Some(Value::I32(0))
    );
    assert_eq!(check(vm, 4)?, None);
    let original = mesh(e, id)?;
    update(e, id, |m| {
        m.skin = Some(Arc::new(MeshSkin {
            weights: vec![[0.5, 0.25, 0.125, 0.125]; 3],
            joints: vec![[8, 7, 6, 5]; 3],
            ..Default::default()
        }));
    })?;
    assert_eq!(
        vm.invoke(layout.clone(), &[asset.clone()])?,
        Some(Value::I32(4))
    );
    assert_eq!(check(vm, 255)?, None);
    let one = check(vm, 1)?.unwrap();
    assert_eq!(one, 8u32.to_le_bytes().repeat(3));
    let two = check(vm, 2)?.unwrap();
    assert_eq!(two.len(), 48);
    assert_eq!(two[..4], (2f32 / 3.).to_le_bytes());
    assert_eq!(two[4..8], (1f32 / 3.).to_le_bytes());
    assert_eq!(two[8..12], 8u32.to_le_bytes());
    assert_eq!(two[12..16], 7u32.to_le_bytes());
    let four = check(vm, 4)?.unwrap();
    assert_eq!(four.len(), 96);
    assert_eq!(four[12..16], 0.125f32.to_le_bytes());
    assert_eq!(four[28..32], 5u32.to_le_bytes());
    let words: Vec<u32> = vec![
        4,
        9,
        10,
        11,
        30000 << 16 | 4,
        15000 << 16 | 3,
        10000 << 16 | 2,
        8000 << 16 | 1,
        2535 << 16 | 0,
        65535 << 16 | 5,
        65535 << 16 | 9,
    ];
    let mut sample = (*original).clone();
    assert!(apply_packed(&mut sample, vec![4, 7, 5, 6, 0, 0]).is_err());
    assert!(sample.skin.is_none());
    apply_packed(&mut sample, words.clone())?;
    e.gfx()?.store_mesh(id, sample);
    assert_eq!(vm.invoke(layout, &[asset.clone()])?, Some(Value::I32(255)));
    assert_eq!(
        check(vm, 255)?.unwrap(),
        words
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect::<Vec<_>>()
    );
    let single = check(vm, 1)?.unwrap();
    assert_eq!(
        single,
        [4u32, 5, 9]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
    );
    assert_eq!(check(vm, 2)?.unwrap()[8..12], 4u32.to_le_bytes());
    assert_eq!(check(vm, 4)?.unwrap()[28..32], 1u32.to_le_bytes());
    let upload = vm.find_method(asm, M, "InternalSetBoneWeights", 4)?;
    let counts = vm.allocate_domain_storage(3, 1)?;
    let influence = vm.allocate_domain_storage(7 * 8, 4)?;
    let mut source = Vec::new();
    for &item in &words[4..] {
        source.extend_from_slice(&(((item >> 16) as f32) / 65535.).to_le_bytes());
        source.extend_from_slice(&(item & 65535).to_le_bytes());
    }
    vm.write_native(counts, &[5, 1, 1])?;
    vm.write_native(influence, &source)?;
    let upload_data = |vm: &mut Runtime, n| {
        vm.invoke(
            upload.clone(),
            &[
                asset.clone(),
                Value::NativeInt(counts as isize),
                Value::I32(3),
                Value::NativeInt(influence as isize),
                Value::I32(n),
            ],
        )
    };
    let before = mesh(e, id)?.revision;
    upload_data(vm, 6)?;
    assert_eq!(mesh(e, id)?.revision, before);
    upload_data(vm, 7)?;
    assert_ne!(mesh(e, id)?.revision, before);
    assert_eq!(
        check(vm, 255)?.unwrap(),
        words
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .collect::<Vec<_>>()
    );
    let mut storage = vec![];
    for (getter, len) in [("GetBonesPerVertex", 3), ("GetAllBoneWeights", 7)] {
        let method = vm.find_method(asm, M, getter, 0)?;
        let array = vm.invoke(method.clone(), &[asset.clone()])?.unwrap();
        let field = crate::native::bind::extras::get_field;
        assert_eq!(field(vm, &array, "m_Length")?.as_i32()?, len);
        let p = field(vm, &array, "m_Buffer")?.as_native_int()? as usize;
        let again = vm.invoke(method, &[asset.clone()])?.unwrap();
        assert_eq!(p, field(vm, &again, "m_Buffer")?.as_native_int()? as usize);
        storage.push(p);
        if len == 3 {
            assert_eq!(vm.read_native(p, 3)?, [5, 1, 1]);
        } else {
            let rows = vm.read_native(p, 7 * 8)?;
            assert_eq!(&rows[32..36], &(2535f32 * (1. / 65535.)).to_le_bytes());
            assert_eq!(&rows[36..40], &0i32.to_le_bytes());
            assert_eq!(&rows[52..56], &9i32.to_le_bytes());
        }
    }
    vm.write_native(counts, &[1, 1, 1])?;
    upload_data(vm, 3)?;
    assert_eq!(dimension(e, id, mesh(e, id)?.as_ref())?, 1);
    assert_eq!(
        check(vm, 1)?.unwrap(),
        [4u32, 3, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
    );
    assert_eq!(check(vm, 2)?, None);
    vm.release_domain_storage(counts)?;
    vm.release_domain_storage(influence)?;
    e.gfx()?.store_mesh(id, original);
    release_stale_views(e, vm)?;
    for p in storage {
        assert!(vm.domain_storage_length(p).is_none());
    }
    assert!(e.gfx()?.weight_views.keys().all(|(mid, _)| *mid != id));
    Ok(())
}
