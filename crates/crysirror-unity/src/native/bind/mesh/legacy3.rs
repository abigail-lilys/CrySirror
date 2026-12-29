// SPDX-License-Identifier: MPL-2.0
//! Managed Mesh readback for exact historical Unity players.
use super::{Engine, MeshData, R, Runtime, Shared, SubMesh, Value, mesh, on};
use crysirror_dotnet::clr::metadata::TypeSig;
use std::sync::Arc;

const OWNER: &str = "UnityEngine.Mesh";
pub(super) fn decode(bytes: &[u8]) -> anyhow::Result<MeshData> {
    let decoded = crate::legacy_scene::mesh8_stock::decode(bytes)?;
    let mut mesh = super::from_mesh6(&decoded.geometry);
    mesh.bounds = (decoded.center.into(), decoded.extent.into());
    Ok(mesh)
}

fn array<const N: usize>(
    e: &Engine,
    vm: &mut Runtime,
    name: &str,
    rows: impl Iterator<Item = [f32; N]>,
) -> R<Value> {
    let t = e.layouts.get(vm, name)?.ty;
    let a = rows
        .map(|row| e.layouts.make(vm, name, &row))
        .collect::<R<Vec<_>>>()?;
    Ok(Value::Object(vm.new_array(t, a)?))
}
fn get(e: &Engine, value: &Value) -> R<Arc<MeshData>> {
    let id = {
        let w = e.world()?;
        let id = w.id(value)?;
        if w.obj(id)?.class != super::CLASS_MESH {
            return Err(super::host("historical Unity Mesh reader requires a Mesh"));
        }
        id
    };
    mesh(e, id)
}

/// Only direct ICALLs present in the original exact public Managed image.
/// Older 1.x can have identical public text but private CIL targets.
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    use crate::player::legacy3::{UNITY_32, UNITY_33, UNITY_35, exact_release, original_main_data_engine, rigid_mesh_release};
    let release = &e.unity_version;
    let stock = crate::player::legacy5::original_stock_mesh_engine(vm, release);
    let module = if exact_release(release) || matches!(release.as_str(), UNITY_32 | UNITY_33 | UNITY_35) || rigid_mesh_release(release) {
        original_main_data_engine(vm, release)
    } else {
        stock.map(|profile| profile.module)
    };
    let Some(module) = module else {
        return;
    };
    for (name, component, count) in [
        ("get_vertices", "UnityEngine.Vector3", 0),
        ("get_normals", "UnityEngine.Vector3", 0),
        ("get_tangents", "UnityEngine.Vector4", 0),
        ("get_uv", "UnityEngine.Vector2", 0),
        ("get_uv2", "UnityEngine.Vector2", 0),
        ("get_uv3", "UnityEngine.Vector2", 0),
        ("get_uv4", "UnityEngine.Vector2", 0),
        ("get_colors", "UnityEngine.Color", 0),
        ("get_colors32", "UnityEngine.Color32", 0),
        ("get_triangles", "System.Int32", 0),
        ("GetTriangles", "System.Int32", 1),
    ] {
        if stock.is_none() && (matches!(name, "get_uv3" | "get_uv4")
            || name == "get_colors32" && release != UNITY_35) {
            continue;
        }
        let matches = (|| {
            let a = vm.assembly(module).ok()?;
            let method = vm.find_method(module, OWNER, name, count).ok()?;
            let m = a.method(method.token).ok()?;
            let item = if component == "System.Int32" {
                TypeSig::I4
            } else {
                TypeSig::ValueType(a.type_def_by_name(component)?)
            };
            let params: &[TypeSig] = if count == 1 { &[TypeSig::I4] } else { &[] };
            Some(
                m.signature.has_this
                    && m.signature.params == params
                    && m.signature.generic_arity == 0
                    && m.signature.return_type == TypeSig::SzArray(Box::new(item))
                    && m.flags & 7 == 6
                    && m.impl_flags & 0x1003 == 0x1000
                    && m.body.is_none(),
            )
        })();
        if matches != Some(true) {
            continue;
        }
        on(vm, e, OWNER, &[name], count, false, move |e, vm, args| {
            let m = get(e, &args[0])?;
            if m.script_access_disabled {
                return Err(crate::native::host("Unity historical mesh is not readable"));
            }
            Ok(Some(match name {
                "get_vertices" => {
                    array(e, vm, component, m.positions.iter().map(|v| v.to_array()))?
                }
                "get_normals" => array(e, vm, component, m.normals.iter().map(|v| v.to_array()))?,
                "get_tangents" => array(e, vm, component, m.tangents.iter().map(|v| v.to_array()))?,
                "get_uv" | "get_uv2" | "get_uv3" | "get_uv4" => {
                    let slot = match name {
                        "get_uv2" => 1,
                        "get_uv3" => 2,
                        "get_uv4" => 3,
                        _ => 0,
                    };
                    array(e, vm, component, m.uv[slot].iter().map(|v| [v.x, v.y]))?
                }
                "get_colors" => array(e, vm, component, m.colors.iter().copied())?,
                "get_colors32" => array(e, vm, component, m.colors.iter().map(|color| {
                    color.map(|value| (value.clamp(0., 1.) * 255.).round())
                }))?,
                "get_triangles" | "GetTriangles" => {
                    let s = if count == 0 {
                        m.submeshes.as_slice()
                    } else {
                        let i = args[1].as_i32()?;
                        match usize::try_from(i).ok().and_then(|i| m.submeshes.get(i)) {
                            Some(s) => std::slice::from_ref(s),
                            None => {
                                e.warn("Failed getting triangles. Submesh index is out of bounds.");
                                &[]
                            }
                        }
                    };
                    index_array(vm, s)?
                }
                _ => unreachable!("shape-gated reader"),
            }))
        });
    }
    if stock.is_some_and(|profile| profile.format == 17 || release == "5.4.6f3") {
        on(vm, e, OWNER, &["GetTrianglesImpl", "GetIndicesImpl"], 1, false, |e, vm, args| {
            let m = get(e, &args[0])?;
            let submesh = args[1].as_i32()?;
            let submeshes = if submesh == -1 {
                m.submeshes.as_slice()
            } else {
                m.submeshes.get(submesh as usize).map_or(&[][..], std::slice::from_ref)
            };
            Ok(Some(index_array(vm, submeshes)?))
        });
    }
}

fn index_array(vm: &mut Runtime, submeshes: &[SubMesh]) -> R<Value> {
    let values = submeshes.iter()
        .flat_map(|submesh| submesh.indices.iter().map(|&index| Value::I32(index as i32)))
        .collect();
    let int32 = vm.builtin("System.Int32");
    Ok(Value::Object(vm.new_array(int32, values)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use crate::SerializedFile;
    use glam::Vec3;
    use std::{env, fs};
    fn sha(data: &[u8]) -> String {
        crysirror_resource::checksum::sha256(data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    #[test]
    #[ignore = "set UNITY_FORMAT8_RESOURCES_FILENAME to the original 3.0.0f5 or 3.1.0f4 Win32 template and UNITY_3_STOCK_MESH_TABLE to stock_mesh.py TSV"]
    fn original_compact3_mesh_stock_geometry_exact() -> Result<()> {
        let data = fs::read(env::var("UNITY_FORMAT8_RESOURCES_FILENAME")?)?;
        let oracle = fs::read_to_string(env::var("UNITY_3_STOCK_MESH_TABLE")?)?;
        let stock = SerializedFile::open(crysirror_resource::io::memory(data))?;
        let mut total = 0;
        for line in oracle.lines().skip(1) {
            let p = line.split('\t').collect::<Vec<_>>();
            let id = p[0].parse()?;
            let bytes = stock.bytes_of(id)?;
            let m = decode(&bytes)?;
            assert_eq!(m.positions.len(), p[2].parse::<usize>()?);
            assert_eq!(m.submeshes.len(), p[4].parse::<usize>()?);
            let mut channel = Vec::new();
            for v in &m.positions {
                channel.extend(v.to_array().into_iter().flat_map(f32::to_le_bytes));
            }
            for v in &m.normals {
                channel.extend(v.to_array().into_iter().flat_map(f32::to_le_bytes));
            }
            for v in &m.tangents {
                channel.extend(v.to_array().into_iter().flat_map(f32::to_le_bytes));
            }
            for i in 0..2 {
                for v in &m.uv[i] {
                    channel.extend([v.x, v.y].into_iter().flat_map(f32::to_le_bytes));
                }
            }
            let indices: Vec<_> = m
                .submeshes
                .iter()
                .flat_map(|s| s.indices.iter().flat_map(|v| v.to_le_bytes()))
                .collect();
            assert_eq!(indices.len() / 12, p[3].parse::<usize>()?);
            assert_eq!(sha(&channel), p[9]);
            assert_eq!(sha(&indices), p[8]);
            assert!(decode(&bytes[..bytes.len() - 1]).is_err(), "truncated {id}");
            let name = p[1];
            if name == "Cube" {
                assert_eq!(m.bounds.0, Vec3::ZERO);
                assert_eq!(m.bounds.1, Vec3::splat(0.5));
                let mut compressed = bytes.clone();
                let n = u32::from_le_bytes(compressed[..4].try_into()?) as usize;
                let compression = 4 + n.next_multiple_of(4) + 8 + 48;
                assert_eq!(compressed[compression], 0);
                compressed[compression] = 1;
                assert!(
                    decode(&compressed)
                        .unwrap_err()
                        .to_string()
                        .contains("packed")
                );
            }
            total += 1;
        }
        assert_eq!(total, 9);
        eprintln!(
            "{}: nine original stock Mesh payloads, exact topology, 5 channels and negative controls",
            stock.unity_version
        );
        Ok(())
    }
}
