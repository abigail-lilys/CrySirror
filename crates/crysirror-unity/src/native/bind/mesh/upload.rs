// SPDX-License-Identifier: MPL-2.0
//! Mesh's public methods are internal calls through 2017.1. From 2017.2
//! the managed wrappers check canAccess before entering the *Impl methods.
use super::*;
use crate::native::math::boolean;

/// A dynamic Mesh prefers to reuse its storage. update() already detached
/// geometry still held by a previous renderer submission.
pub(super) fn write<T>(dest: &mut Vec<T>, dynamic: bool, source: impl Iterator<Item = T>) {
    if dynamic {
        dest.clear();
        dest.extend(source);
    } else {
        *dest = source.collect();
    }
}

fn mark_dynamic(e: &Engine, id: i32) -> R<()> {
    // Standalone Windows x64 5.6.2f1: 7f29d0 gates on +49; 40bef0 sets
    // bit mask 0x4 at +4c once and invalidates the existing buffer layout.
    let current = mesh(e, id)?;
    if current.script_access_disabled || current.dynamic {
        return Ok(());
    }
    drop(current);
    update(e, id, |m| m.dynamic = true)
}

fn upload(e: &Engine, id: i32, discard: bool) -> R<()> {
    // The host submits its resident revision directly from Gfx.meshes.
    // Force lazy materialization even for UploadMeshData(false). We don't
    // own a GPU queue here and must not construct or publish device pointers.
    let current = mesh(e, id)?;
    if current.script_access_disabled || !discard {
        return Ok(());
    }
    drop(current);
    // 7f2a20 -> 4180d0 clears +49 only for true. The script can no
    // longer get or edit the channels. Keep geometry, bounds and descriptors
    // for the renderer, but drop the redundant editable index staging data.
    let mut gfx = e.gfx()?;
    let data = gfx
        .meshes
        .get_mut(&id)
        .ok_or_else(|| host("mesh storage"))?;
    std::sync::Arc::make_mut(data).script_access_disabled = true;
    buffers::discard_index_staging(&mut gfx, id);
    Ok(())
}

// Earlier standalone players expose array properties as direct internal
// calls. Do not globally switch layouts or intercept newer managed wrappers.
// The release archive calls this 4.7.2; the installer records 4.7.2f1.
fn legacy47(version: &str) -> bool {
    matches!(version, "4.7.2" | "4.7.2f1")
}

fn verified(version: &str) -> bool {
    legacy47(version) || matches!(version, "5.0.4f1" | "5.1.5f1" | "5.2.5f1" | "5.3.8f2")
}

fn direct_channels(version: &str) -> bool {
    let mut parts = version.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    match (parts.next(), parts.next()) {
        (Some(1..=4), _) => true,
        (Some(5), Some(minor)) => minor < 4,
        _ => false,
    }
}

fn uses_public_upload(version: &str) -> bool {
    direct_channels(version)
        || ["5.4.", "5.5.", "5.6.", "2017.1."]
            .iter()
            .any(|prefix| version.starts_with(prefix))
}

fn install_direct_channels(vm: &mut Runtime, e: &Shared) {
    const M: &str = "UnityEngine.Mesh";
    // Before 5.4 there are no managed ShaderChannel enum arguments here.
    // Translate the named properties into the host's channel numbering.
    let (tangent, color, uv) = if e.legacy_channels() {
        (7, 2, 3)
    } else {
        (2, 3, 4)
    };
    for (property, index, ty, width) in [
        ("vertices", 0, "UnityEngine.Vector3", 3),
        ("normals", 1, "UnityEngine.Vector3", 3),
        ("tangents", tangent, "UnityEngine.Vector4", 4),
        ("uv", uv, "UnityEngine.Vector2", 2),
        ("uv2", uv + 1, "UnityEngine.Vector2", 2),
        ("uv3", uv + 2, "UnityEngine.Vector2", 2),
        ("uv4", uv + 3, "UnityEngine.Vector2", 2),
        ("colors", color, "UnityEngine.Color", 4),
        ("colors32", color, "UnityEngine.Color32", 4),
    ] {
        // uv3 and uv4 arrived with 5.0.
        if !e.legacy_channels() && matches!(property, "uv3" | "uv4") {
            continue;
        }
        let getter = format!("get_{property}");
        let verified_reader = !verified(&e.unity_version) && vm.has_any_binding(M, &getter, 0, false);
        if !verified_reader { on(
            vm,
            e,
            M,
            &[&getter],
            0,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let layout = e.layouts.get(vm, ty)?.ty;
                let data = if mesh(e, id)?.script_access_disabled {
                    e.warn(format!("Cannot read {property}: mesh is not readable"));
                    Vec::new()
                } else {
                    let (_, rows) = get_channel(e, vm, id, index, width, property == "colors32")?;
                    rows.iter()
                        .map(|r| e.layouts.make(vm, ty, r))
                        .collect::<R<Vec<_>>>()?
                };
                Ok(Some(Value::Object(vm.new_array(layout, data)?)))
            },
        ); }
        on(
            vm,
            e,
            M,
            &[&format!("set_{property}")],
            1,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                if mesh(e, id)?.script_access_disabled {
                    e.warn(format!("Cannot write {property}: mesh is not readable"));
                    return Ok(None);
                }
                let size = if a[1].is_null() {
                    0
                } else if let ObjectData::Array { elements, .. } = vm.heap.get(a[1].as_object()?)? {
                    elements.len()
                } else {
                    return Err(host("expected a Mesh channel array"));
                };
                set_channel(e, vm, id, index, &a[1], size, 0)?;
                Ok(None)
            },
        );
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let direct = direct_channels(&e.unity_version);
    if direct {
        install_direct_channels(vm, e);
    }
    let (mark, transfer) = if uses_public_upload(&e.unity_version) {
        ("MarkDynamic", "UploadMeshData")
    } else {
        ("MarkDynamicImpl", "UploadMeshDataImpl")
    };
    super::original(vm, e, &[mark], 0, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        mark_dynamic(e, id)?;
        Ok(None)
    });
    super::original(vm, e, &[transfer], 1, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        upload(e, id, bool_arg(&a[1])?)?;
        Ok(None)
    });
    // 88a6b0 and 7f18e0 -> 261a60 both read +49 in this player.
    super::original(vm, e, &["get_isReadable", "get_canAccess"], 0, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(!mesh(e, id)?.script_access_disabled))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{Context, Result};
    use std::path::Path;

    #[test]
    fn upload_retains_renderer_geometry_and_access_lifetime() -> Result<()> {
        let e = crate::native::session::empty_engine("5.6.2f1", [16, 16]);
        let mut initial = MeshData {
            positions: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            submeshes: vec![SubMesh {
                indices: vec![0, 1, 2],
                ..Default::default()
            }],
            ..Default::default()
        };
        initial.recalculate_bounds();
        e.gfx()?.store_mesh(12, initial);
        let submitted = mesh(&e, 12)?;
        mark_dynamic(&e, 12)?;
        let rev = mesh(&e, 12)?.revision;
        mark_dynamic(&e, 12)?;
        assert_eq!(mesh(&e, 12)?.revision, rev);
        assert!(!submitted.dynamic);
        assert!(mesh(&e, 12)?.dynamic);
        upload(&e, 12, false)?;
        assert!(!mesh(&e, 12)?.script_access_disabled);
        let original_allocation = mesh(&e, 12)?.positions.as_ptr();
        update(&e, 12, |m| {
            write(
                &mut m.positions,
                m.dynamic,
                [Vec3::Z, Vec3::X, Vec3::Y].into_iter(),
            );
            m.recalculate_bounds();
        })?;
        assert_eq!(mesh(&e, 12)?.positions.as_ptr(), original_allocation);
        assert_eq!(submitted.positions[0], Vec3::ZERO);
        upload(&e, 12, true)?;
        let frozen = mesh(&e, 12)?;
        assert!(frozen.script_access_disabled);
        assert_eq!(frozen.positions[0], Vec3::Z);
        assert_eq!(frozen.submeshes[0].indices, [0, 1, 2]);
        assert_eq!(frozen.bounds, (Vec3::splat(0.5), Vec3::splat(0.5)));
        upload(&e, 12, false)?;
        assert_eq!(mesh(&e, 12)?.revision, frozen.revision);
        e.gfx()?.store_mesh(12, MeshData::default());
        assert!(mesh(&e, 12)?.script_access_disabled);
        e.gfx()?.forget_mesh(12);
        e.gfx()?.store_mesh(12, MeshData::default());
        assert!(!mesh(&e, 12)?.script_access_disabled);
        upload(&e, 12, true)?;
        mark_dynamic(&e, 12)?;
        assert!(!mesh(&e, 12)?.dynamic);
        Ok(())
    }

    fn check_framework(version: &str, folder: &Path) -> Result<()> {
        use std::{env, fs, path::PathBuf};
        const M: &str = "UnityEngine.Mesh";
        let mut vm = Runtime::with_game_config(Default::default());
        let monolithic = uses_public_upload(version);
        let (key, assembly) = if monolithic {
            ("UNITY_MESH_MONOLITHIC".to_owned(), "UnityEngine.dll")
        } else {
            (
                format!("UNITY_MODULES_{}", &version[..4]),
                "UnityEngine.CoreModule.dll",
            )
        };
        let core = PathBuf::from(env::var_os(&key).context(key)?).join("mscorlib.dll");
        vm.load_assembly(&fs::read(core)?)?;
        let module = vm.load_assembly(&fs::read(folder.join(assembly))?)?;
        let e = crate::native::session::empty_engine(version, [16, 16]);
        crate::native::bind::install(&mut vm, &e);
        let ty = vm.find_type(module, M)?;
        let receiver = Value::Object(vm.new_object(&ty)?);
        let call = |vm: &mut Runtime, name: &str, args: &[Value]| -> Result<Value> {
            let method = vm.find_method(module, M, name, args.len())?;
            let mut argv = vec![receiver.clone()];
            argv.extend_from_slice(args);
            Ok(vm
                .invoke(method, &argv)
                .with_context(|| name.to_owned())?
                .unwrap_or(Value::Null))
        };
        call(&mut vm, ".ctor", &[])?;
        let id = e.world()?.id(&receiver)?;
        assert_eq!(call(&mut vm, "get_isReadable", &[])?, Value::I32(1));
        call(&mut vm, "MarkDynamic", &[])?;
        assert!(mesh(&e, id)?.dynamic);
        let vertices = |vm: &mut Runtime| -> Result<Value> {
            let ty = e.layouts.get(vm, "UnityEngine.Vector3")?.ty;
            let data = [Vec3::ZERO, Vec3::X, Vec3::Y]
                .into_iter()
                .map(|p| e.layouts.new_vec3(vm, p))
                .collect::<R<Vec<_>>>()?;
            Ok(Value::Object(vm.new_array(ty, data)?))
        };
        let input = vertices(&mut vm)?;
        call(&mut vm, "set_vertices", &[input])?;
        if direct_channels(version) {
            // Distinct UV values catch old channel numbering and color/tangent aliases.
            let mut expected = vec![
                ("normals", "UnityEngine.Vector3", vec![0., 1., 0.]),
                ("tangents", "UnityEngine.Vector4", vec![1., 0., 0., -1.]),
                ("uv", "UnityEngine.Vector2", vec![0.25, 0.5]),
                ("uv2", "UnityEngine.Vector2", vec![0.125, 0.25]),
            ];
            if !legacy47(version) {
                expected.push(("uv3", "UnityEngine.Vector2", vec![0.5, 0.75]));
                expected.push(("uv4", "UnityEngine.Vector2", vec![0.75, 1.]));
            }
            expected.push(("colors", "UnityEngine.Color", vec![0., 1., 0., 1.]));
            expected.push(("colors32", "UnityEngine.Color32", vec![0., 255., 0., 255.]));
            for (name, ty, components) in &expected {
                let handle = e.layouts.get(&mut vm, ty)?.ty;
                let sample = e.layouts.make(&mut vm, ty, components)?;
                let array = vm.new_array(handle, vec![sample; 3])?;
                call(&mut vm, &format!("set_{name}"), &[Value::Object(array)])?;
            }
            for (name, ty, components) in &expected {
                let out = call(&mut vm, &format!("get_{name}"), &[])?;
                let vals = vm.array_values(&out)?;
                assert_eq!(vals.len(), 3, "{version} {name}");
                assert_eq!(
                    &e.layouts.read(&mut vm, ty, &vals[0])?,
                    components,
                    "{version} {name}"
                );
            }
        }
        call(&mut vm, "UploadMeshData", &[Value::I32(0)])?;
        assert_eq!(call(&mut vm, "get_isReadable", &[])?, Value::I32(1));
        let result = call(&mut vm, "get_vertices", &[])?;
        assert_eq!(vm.array_values(&result)?.len(), 3);
        call(&mut vm, "UploadMeshData", &[Value::I32(1)])?;
        assert_eq!(call(&mut vm, "get_isReadable", &[])?, Value::I32(0));
        assert_eq!(call(&mut vm, "get_canAccess", &[])?, Value::I32(0));
        let result = call(&mut vm, "get_vertices", &[])?;
        assert!(vm.array_values(&result)?.is_empty());
        call(&mut vm, "set_vertices", &[Value::Null])?;
        call(&mut vm, "UploadMeshData", &[Value::I32(0)])?;
        assert_eq!(call(&mut vm, "get_isReadable", &[])?, Value::I32(0));
        assert_eq!(call(&mut vm, "get_vertexCount", &[])?, Value::I32(3));
        assert_eq!(mesh(&e, id)?.positions, [Vec3::ZERO, Vec3::X, Vec3::Y]);
        Ok(())
    }

    #[test]
    #[ignore = "set UNITY_MONO_FRAMEWORKS to Windows Mono release directories, UNITY_MESH_MONOLITHIC and UNITY_MODULES_<year> to matching Managed directories"]
    fn standalone_mono_mesh_upload_through_public_api() -> Result<()> {
        use std::{env, fs};
        let base = env::var_os("UNITY_MONO_FRAMEWORKS").context("UNITY_MONO_FRAMEWORKS")?;
        let mut versions = vec![];
        for folder in fs::read_dir(base)? {
            let folder = folder?.path();
            if folder.join("UnityEngine.dll").is_file() {
                versions.push(folder);
            }
        }
        versions.sort();
        anyhow::ensure!(!versions.is_empty(), "no standalone player DLLs");
        for folder in versions {
            let v = folder
                .file_name()
                .and_then(|n| n.to_str())
                .context("release name")?;
            check_framework(v, &folder).with_context(|| v.to_owned())?;
            eprintln!(
                "{v}: public Mesh upload/readback, script access and retained geometry passed"
            );
        }
        Ok(())
    }
}
