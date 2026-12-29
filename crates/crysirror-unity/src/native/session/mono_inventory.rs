// SPDX-License-Identifier: MPL-2.0
//! Scan one standalone Mono framework, without running player or game code.
//! Version and platform are supplied by the package manifest, not inferred
//! from UnityEngine's AssemblyVersion (often 0.0.0.0).
use super::{Runtime, bind, empty_engine_for_target, icall_report};
use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeSet, env, fs, path::PathBuf};

fn standalone_target(backend: &str, platform: &str) -> Result<i32> {
    ensure!(
        backend == "mono",
        "IL2CPP metadata is not a Mono binding inventory"
    );
    Ok(match platform {
        "win32" => 5,
        "win64" => 19,
        "linux64" => 24,
        "macos" => 27,
        _ => bail!("unsupported standalone platform {platform}"),
    })
}

#[test]
fn reject_non_mono_profiles() {
    assert_eq!(standalone_target("mono", "win64").unwrap(), 19);
    assert!(standalone_target("il2cpp", "win64").is_err());
    assert!(standalone_target("mono", "editor").is_err());
}

/// Keep the pinned framework_icall_inventory test and its assertions separate.
/// A row is a registration candidate, never an assertion of ABI or behavior.
#[test]
#[ignore = "requires a standalone Unity Mono framework directory"]
fn standalone_framework() -> Result<()> {
    let get = |key| env::var(key).context(key);
    let version = get("UNITY_FRAMEWORK_VERSION")?;
    let target = standalone_target(
        &get("UNITY_FRAMEWORK_BACKEND")?,
        &get("UNITY_FRAMEWORK_TARGET")?,
    )?;
    let input = PathBuf::from(get("UNITY_FRAMEWORK_DIR")?);
    let output = PathBuf::from(get("UNITY_FRAMEWORK_OUT")?);
    let mut names = BTreeSet::new();
    for file in fs::read_dir(&input)? {
        let file = file?;
        let name = file.file_name();
        let Some(name) = name.to_str() else { continue };
        if name == "UnityEngine.dll"
            || (name.starts_with("UnityEngine.") && name.ends_with("Module.dll"))
        {
            ensure!(
                file.file_type()?.is_file(),
                "expected a regular file: {name}"
            );
            names.insert(name.to_owned());
        }
    }
    let modular = names.contains("UnityEngine.CoreModule.dll");
    ensure!(
        modular || (names.len() == 1 && names.contains("UnityEngine.dll")),
        "missing UnityEngine.dll or CoreModule"
    );
    let mut vm = Runtime::with_game_config(Default::default());
    // Optional second pass with the matching compact Mono library. Keep
    // the framework-only baseline and MethodDef denominator unchanged.
    if env::var_os("UNITY_FRAMEWORK_WITH_CORELIB").is_some() {
        let core = vm.load_assembly(&fs::read(input.join("mscorlib.dll"))?)?;
        ensure!(vm.assembly(core)?.name == "mscorlib", "expected mscorlib");
        vm.select_core_library_types(core, crate::native::CORLIB_IL_TYPES)?;
    }
    let mut seen = BTreeSet::new();
    for name in &names {
        let id = vm
            .load_assembly(&fs::read(input.join(name))?)
            .with_context(|| name.clone())?;
        let asm = vm.assembly(id)?;
        ensure!(
            asm.module_name == *name && format!("{}.dll", asm.name) == *name,
            "assembly mismatch: {name}"
        );
        ensure!(
            seen.insert(asm.module_version_id),
            "duplicate module identity: {name}"
        );
        if modular && name == "UnityEngine.dll" {
            ensure!(
                asm.types
                    .iter()
                    .flat_map(|ty| &ty.methods)
                    .all(|token| asm.method(*token).is_ok_and(|m| m.impl_flags & 0x1000 == 0)),
                "non-facade UnityEngine.dll mixed with modules"
            );
        }
    }
    let engine = empty_engine_for_target(&version, [640, 480], Some(target));
    crate::player_bindings::install_platform(&mut vm, target);
    crate::player_objects::install_legacy_constructor(&mut vm, &version)?;
    crate::player_objects::install_early_2017_constructor(&mut vm, &version, target)?;
    crate::player_prefs::install(&mut vm, engine.storage.clone(), "Harness", "Inventory")?;
    crate::player_paths::install(&mut vm, "Harness_Data", engine.storage.clone());
    crate::burst::install(&mut vm);
    crate::scene_utility::install(&mut vm, engine.build_scenes.clone());
    let fallbacks = bind::inventory::capture(|| bind::install(&mut vm, &engine));
    fs::create_dir(&output).context("use a fresh inventory output directory")?;
    let matrix = output.join("bindings.tsv");
    icall_report(&vm, &engine, Some(&output.join("missing.txt")), Some(&matrix))?;
    let rows = fs::read_to_string(matrix)?;
    let mut detail = String::from("module\tmvid\ttoken\tsource\n");
    for line in rows.lines().skip(1) {
        let cells: Vec<_> = line.split('\t').collect();
        let token = u32::from_str_radix(cells[2], 16)?;
        for kind in [
            "serialized-state", "constant", "typed-zero", "vt-disabled",
            "vt-request-validation", "primitive-geometry",
        ] {
            if fallbacks.contains(&(cells[0].to_owned(), token, kind)) {
                detail.push_str(&format!("{}\t{}\t{}\t{kind}\n", cells[0], cells[1], cells[2]));
            }
        }
    }
    fs::write(output.join("fallbacks.tsv"), detail)?;
    ensure!(rows.lines().count() > 1, "no Mono internal calls");
    Ok(())
}

/// CoreCLR uses managed calli stubs. Count these by table field and MethodDef,
/// separately from the traditional InternalCall list and native imports.
#[test]
#[ignore = "official 7000.0.0b2 Linux CoreCLR Managed directory"]
fn standalone_coreclr() -> Result<()> {
    use bind::coreclr7::{VERSION, is_core, is_input, key, slot};
    use std::fmt::Write;
    ensure!(env::var("UNITY_FRAMEWORK_BACKEND")? == "coreclr");
    ensure!(env::var("UNITY_FRAMEWORK_VERSION")? == VERSION);
    ensure!(env::var("UNITY_FRAMEWORK_TARGET")? == "linux64");
    let input = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let output = PathBuf::from(env::var("UNITY_FRAMEWORK_OUT")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(input)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name == "UnityEngine.dll"
            || name.starts_with("UnityEngine.") && name.ends_with("Module.dll")
        {
            ensure!(entry.file_type()?.is_file());
            names.insert(entry.path());
        }
    }
    let mut identities = BTreeSet::new();
    for path in names {
        let id = vm
            .load_assembly(&fs::read(&path)?)
            .with_context(|| path.display().to_string())?;
        let asm = vm.assembly(id)?;
        ensure!(path.ends_with(&asm.module_name) && asm.module_name == format!("{}.dll", asm.name));
        ensure!(identities.insert(asm.module_version_id));
    }
    ensure!(vm.assemblies().any(|(_, asm)| is_core(asm)));
    let engine = empty_engine_for_target(VERSION, [640, 480], Some(24));
    bind::install(&mut vm, &engine);
    let mut calls = String::from("module\tmvid\ttoken\tfield\towner\tname\tcoreclr_bridge\n");
    let mut imports = String::from("module\tmvid\ttoken\tlibrary\tname\n");
    let mut seen = BTreeSet::new();
    let mut bridged = std::collections::BTreeMap::<&str, BTreeSet<u32>>::new();
    for (_, asm) in vm.assemblies() {
        let mut id = asm.module_version_id;
        id[..4].reverse();
        id[4..6].reverse();
        id[6..8].reverse();
        let mut mvid = String::new();
        for (i, byte) in id.into_iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                mvid.push('-');
            }
            write!(mvid, "{byte:02x}")?;
        }
        for m in &asm.methods {
            let Some((field, _)) = slot(asm, m) else {
                continue;
            };
            ensure!(
                seen.insert((id, field)),
                "duplicate native field {field:08X}"
            );
            let owner = asm.type_name(m.owner)?;
            let status = if (is_core(asm) || is_input(asm))
                && key(asm, &owner, m).is_some_and(|k| vm.has_exact_binding(&k))
            {
                bridged.entry(&asm.name).or_default().insert(m.token);
                "exact"
            } else {
                "unverified"
            };
            writeln!(
                calls,
                "{}\t{mvid}\t{:08X}\t{field:08X}\t{owner}\t{}\t{status}",
                asm.module_name, m.token, m.name
            )?;
        }
        for import in &asm.impl_maps {
            writeln!(
                imports,
                "{}\t{mvid}\t{:08X}\t{}\t{}",
                asm.module_name, import.member, import.module_name, import.import_name
            )?;
        }
    }
    fs::create_dir(&output).context("use a fresh inventory output directory")?;
    icall_report(
        &vm,
        &engine,
        Some(&output.join("missing.txt")),
        Some(&output.join("bindings.tsv")),
    )?;
    fs::write(output.join("tables.tsv"), calls)?;
    fs::write(output.join("imports.tsv"), imports)?;
    eprintln!(
        "Unity {VERSION} Linux CoreCLR: {} table calls, {} exact bridge candidates",
        seen.len(),
        bridged.values().map(BTreeSet::len).sum::<usize>()
    );
    // Independently enumerated via Mono.Cecil from the same support package.
    assert_eq!(seen.len(), 12121);
    assert_eq!(bridged.len(), 2);
    assert_eq!(
        bridged["UnityEngine.CoreModule"],
        BTreeSet::from([
            0x0600074e, 0x0600074f, 0x0600076d, 0x0600076e, 0x06000ef8, 0x06000ef9, 0x0600214d,
            0x0600214e, 0x0600214f, 0x06002150, 0x060023c2, 0x060023c3, 0x060023c4, 0x060023c5,
            0x060023c6, 0x060023c7, 0x060023c8, 0x060023c9, 0x060023ca, 0x060023cb, 0x060023cc,
            0x06002cf2, 0x06002cf3, 0x06002cf4, 0x06002cf5, 0x06002cf6, 0x06002cf7, 0x06002cf8,
            0x06002cf9, 0x06002cfa, 0x06002cfb, 0x06002cfc, 0x06002cfd, 0x06002cfe, 0x06002cff,
            0x06002d00, 0x06002d01, 0x06002d02, 0x06002d03, 0x06002d07, 0x06002d08, 0x06002d09,
            0x06002d0a, 0x06002d0b, 0x06002d0c, 0x06002d0d, 0x06002d0e, 0x06002d0f, 0x06002d10,
            0x06002d11
        ])
    );
    assert_eq!(
        bridged["UnityEngine.InputLegacyModule"],
        BTreeSet::from([
            0x060000b1, 0x060000b2, 0x060000b3, 0x060000b4, 0x060000b5, 0x060000b6, 0x060000b7,
            0x060000c2, 0x060000c3, 0x060000c5, 0x060000c6, 0x060000c7
        ])
    );
    Ok(())
}
