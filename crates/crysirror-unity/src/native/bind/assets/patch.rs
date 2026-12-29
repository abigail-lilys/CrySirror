// SPDX-License-Identifier: MPL-2.0
//! Live bundle replacement for future loads. Existing assets keep their
//! serialized source and stream readers until their owners release them.
use super::*;
fn compatible_platform(player: i32, target: i32) -> bool {
    // -2 denotes a platform-independent file. Windows players use
    // StandaloneWindows or StandaloneWindows64 for the same assets.
    player == target
        || target == -2
        || player == -2
        || matches!((player, target), (5, 19) | (19, 5))
}
pub(super) fn compatible(e: &Engine, v: &Value) -> R<bool> {
    let index = bundle_of(&*e.bundles()?, v)?.index;
    let files = e.files()?;
    let Some(player) = files.files.iter().find(|f| f.bundle.is_none()) else {
        return Err(host("no serialized player for bundle check"));
    };
    Ok(files.bundles[index]
        .files
        .iter()
        .all(|&i| compatible_platform(player.file.platform, files.files[i].file.platform)))
}
fn replace(e: &Engine, vm: &mut Runtime, args: &[Value]) -> R<Option<Value>> {
    let live = vm.array_values(&args[0])?;
    let names = vm.array_values(&args[1])?;
    if live.len() != names.len() {
        return Err(host("PatchAssetBundles requires one file per bundle"));
    }
    let mut old = vec![];
    let mut prepared = vec![];
    for (v, name) in live.iter().zip(&names) {
        let index = bundle_of(&*e.bundles()?, v)?.index;
        if old.contains(&index) {
            return Err(host("duplicate AssetBundle patch target"));
        }
        old.push(index);
        let path = guest_asset(&text(vm, name)?)?;
        let sources = e.files()?.sources.clone();
        let source = sources
            .open(&path)
            .map_err(|err| host(format!("patch file: {err}")))?;
        prepared.push((
            path,
            crate::bundle::Bundle::open(source).map_err(anyhow_err)?,
        ));
    }
    let checkpoint = e.files()?.patch_snapshot();
    for &index in &old {
        e.files()?.unload_bundle(index)
    }
    let mut replacements = vec![];
    let result = (|| -> R<()> {
        for (path, bundle) in prepared {
            let index = e.files()?.open_bundle(&path, bundle).map_err(anyhow_err)?;
            let obj = create_bundle_wrapper(e, vm, &path, index)?;
            replacements.push(obj);
            if !compatible(e, &Value::Object(obj))? {
                return Err(host("incompatible AssetBundle patch platform"));
            }
        }
        Ok(())
    })();
    if let Err(err) = result {
        e.files()?.restore_patch(checkpoint, &old);
        let mut table = e.bundles()?;
        for obj in replacements {
            table.live.remove(&obj);
        }
        return Err(err);
    }
    e.files()?.invalidate_external_targets(&old);
    let mut b = e.bundles()?;
    for (v, replacement) in live.iter().zip(replacements) {
        let mut next = b
            .live
            .remove(&replacement)
            .ok_or_else(|| host("prepared bundle expired"))?;
        let object = v.as_object()?;
        let mut previous = b
            .live
            .remove(&object)
            .ok_or_else(|| host("patch target expired"))?;
        std::mem::swap(&mut next.wrapper, &mut previous.wrapper);
        b.live.insert(object, next);
    }
    Ok(None)
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // 2019.4 keeps the request flag (+312, 3ACFA0) and patch entry (3ADBF0).
    if !e.since(2018, 1) {
        return;
    }
    on(
        vm,
        e,
        "UnityEngine.AssetBundleCreateRequest",
        &["SetEnableCompatibilityChecks"],
        1,
        false,
        |e, vm, a| {
            let id = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
            let skip = !bool_arg(&a[1])?;
            e.with_op(id, |o| o.skip_bundle_checks = skip)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        "UnityEngine.Experimental.AssetBundlePatching.AssetBundleUtility",
        &["PatchAssetBundles"],
        2,
        true,
        replace,
    );
}
#[test]
fn serialized_target_pair() {
    assert!(compatible_platform(19, 5));
    assert!(compatible_platform(19, -2));
    assert!(!compatible_platform(19, 13));
}
