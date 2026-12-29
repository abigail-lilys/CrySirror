// SPDX-License-Identifier: MPL-2.0
//! DetailPatch type trees: layouts/release.tsv 4439–4440, 4553, 4572–4573.
//! Keep patch-local layer order. Generation seeds default to the byte
//! plane offset, which need not equal the global prototype index.
use super::*;
use managed::Value as Field;

fn bytes<'a>(patch: &'a managed::Fields, name: &str) -> R<&'a [u8]> {
    match patch.get(name) {
        Some(Field::Bytes(b)) => Ok(b),
        Some(Field::Array(b)) if b.is_empty() => Ok(&[]),
        None if patch.0.is_empty() => Ok(&[]), // reset by SetDetailScatterMode
        _ => Err(host(format!("invalid terrain patch {name}"))),
    }
}

pub(super) fn extract(
    fields: &managed::Fields,
    index: usize,
    layer: u8,
    per: usize,
    old: bool,
) -> R<Option<(usize, Vec<u8>)>> {
    let Some(patches) = props::field(fields, "m_DetailDatabase.m_Patches") else {
        return Ok(None);
    };
    let Field::Array(patches) = patches else {
        return Err(host("invalid terrain patch list"));
    };
    if patches.is_empty() {
        return Ok(None);
    }
    let Some(Field::Struct(p)) = patches.get(index) else {
        return Err(host("missing terrain patch"));
    };
    let layers = bytes(p, "layerIndices")?;
    let cells = bytes(p, if old { "numberOfObjects" } else { "coverage" })?;
    let area = per
        .checked_mul(per)
        .ok_or_else(|| host("detail patch size overflow"))?;
    if layers.len().checked_mul(area) != Some(cells.len()) {
        return Err(host("detail patch layer count and byte count disagree"));
    }
    let Some(order) = layers.iter().position(|&n| n == layer) else {
        return Ok(None);
    };
    Ok(Some((
        order,
        cells[order * area..(order + 1) * area].to_vec(),
    )))
}

pub(super) fn prototype(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    layer: usize,
    old: bool,
) -> R<crysirror_dotnet::clr::ObjectRef> {
    if let Some(array) = stored_array(e, id, "crysirror:get_detailPrototypes")? {
        return vm
            .array_values(&Value::Object(array.object()))?
            .get(layer)
            .ok_or_else(|| host("missing terrain detail prototype"))?
            .as_object();
    }
    let (fields, file) = props::with_fields(e, id, |f, file| {
        let Some(Field::Array(protos)) = props::field(f, PROTOTYPES) else {
            return None;
        };
        let Field::Struct(p) = protos.get(layer)? else {
            return None;
        };
        Some((p.clone(), file))
    })?
    .ok_or_else(|| host("missing serialized detail prototype"))?;
    let prefab = props::resolve_pointer(e, vm, file, fields.pptr("prototype"))?;
    let ty = e.managed_type(vm, "UnityEngine.DetailPrototype")?;
    let p = vm.new_object(&ty)?;
    vm.set_field(p, "m_Prototype", prefab)?;
    for (src, dst) in [
        ("noiseSeed", "m_NoiseSeed"),
        ("useInstancing", "m_UseInstancing"),
        ("useDensityScaling", "m_UseDensityScaling"),
    ] {
        if old && src == "useDensityScaling" {
            continue;
        }
        let v = fields
            .int(src)
            .ok_or_else(|| host(format!("missing detail prototype {src}")))?;
        vm.set_field(p, dst, Value::I32(v as i32))?;
    }
    for (src, dst) in [
        ("minWidth", "m_MinWidth"),
        ("maxWidth", "m_MaxWidth"),
        ("minHeight", "m_MinHeight"),
        ("maxHeight", "m_MaxHeight"),
        ("noiseSpread", "m_NoiseSpread"),
        ("holeTestRadius", "m_HoleEdgePadding"),
        ("alignToGround", "m_AlignToGround"),
        ("positionJitter", "m_PositionJitter"),
    ] {
        if old && matches!(src, "alignToGround" | "positionJitter") {
            continue;
        }
        let v = fields
            .float(src)
            .ok_or_else(|| host(format!("missing detail prototype {src}")))?;
        vm.set_field(p, dst, Value::F32(v as f32))?;
    }
    if !old {
        if let Some(density) = fields.float("density") {
            vm.set_field(p, "m_Density", Value::F32(density as f32))?;
        }
    }
    Ok(p)
}
