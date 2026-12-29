// SPDX-License-Identifier: MPL-2.0
//! Run a C# probe from `tests/fixtures` against the managed assemblies of one
//! original release, through the public API a game would call.
use super::{Engine, Runtime, Shared};
use crate::native::{bind, session};
use anyhow::{Context, ensure};
use std::{env, fs, path::{Path, PathBuf}, process::Command};

fn load(version: &str, dir: &Path) -> anyhow::Result<(Runtime, Shared, Vec<PathBuf>)> {
    let mut vm = Runtime::with_game_config(Default::default());
    // A player ships its core library; `UNITY_CORLIB_DIR` names one's folder.
    if let Some(corlib) = env::var_os("UNITY_CORLIB_DIR").map(PathBuf::from) {
        let mut core = None;
        for name in ["mscorlib.dll", "System.dll", "System.Core.dll", "System.Xml.dll", "System.Configuration.dll", "System.Security.dll", "System.Numerics.dll", "Mono.Security.dll"] {
            let id = vm.load_assembly(&fs::read(corlib.join(name)).with_context(|| name.to_owned())?)?;
            core.get_or_insert(id);
            if crate::managed_runtime::MANAGED_FACADES.contains(&name) {
                vm.select_managed_framework_assembly(id)?;
            }
        }
        vm.select_core_library_types(core.context("mscorlib")?, crate::native::CORLIB_IL_TYPES)?;
    }
    let mut modules: Vec<PathBuf> = fs::read_dir(dir)?.map(|f| Ok(f?.path())).collect::<std::io::Result<_>>()?;
    modules.retain(|p| {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        (name.starts_with("UnityEngine") || name == "Unity.Scripting.dll") && name.ends_with(".dll")
    });
    modules.sort();
    for path in &modules {
        vm.load_assembly(&fs::read(path)?).with_context(|| path.display().to_string())?;
    }
    // Package assemblies a probe needs, built for this release.
    if let Some(packages) = env::var_os("UNITY_PROBE_PACKAGES").map(PathBuf::from) {
        let mut files: Vec<PathBuf> = fs::read_dir(packages)?.map(|f| Ok(f?.path())).collect::<std::io::Result<_>>()?;
        files.retain(|p| p.extension().is_some_and(|x| x == "dll"));
        files.sort();
        for path in &files {
            vm.load_assembly(&fs::read(path)?).with_context(|| path.display().to_string())?;
        }
        modules.append(&mut files);
    }
    let engine = session::empty_engine_for_target(version, [640, 480], Some(19));
    engine.files()?.without_player();
    {
        let mut clock = engine.clock.lock().expect("clock");
        (clock.time_scale, clock.fixed_delta, clock.maximum_delta) = (1., 0.02, 1. / 3.);
    }
    engine.input()?.add_default_axes();
    crate::burst::install(&mut vm);
    bind::install(&mut vm, &engine);
    bind::tasks::start(&engine, &mut vm)?;
    let scene = engine.world()?.new_scene("Probe", "Probe.unity", 0);
    engine.world()?.active_scene = scene;
    Ok((vm, engine, modules))
}

/// `UNITY_PROBE` names the fixture; its `Probe.Run` returns 1 or throws.
#[test]
#[ignore = "requires original Unity assemblies and mcs"]
fn original_release_probe() -> anyhow::Result<()> {
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var_os("UNITY_FRAMEWORK_DIR").context("UNITY_FRAMEWORK_DIR")?);
    let (mut vm, engine, modules) = load(&version, &dir)?;
    let _: &Engine = &engine;
    for name in env::var("UNITY_PROBE")?.split(',') {
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(format!("{name}.cs"));
        let out = env::temp_dir().join(format!("crysirror-{name}-{}.dll", std::process::id()));
        let mut mcs = Command::new("mcs");
        mcs.args(["-target:library", "-unsafe", "-nowarn:1701,1702", "-r:netstandard.dll"]);
        if let Ok(corlib) = env::var("UNITY_CORLIB_DIR") {
            mcs.arg(format!("-lib:{corlib}"));
        }
        // R<year>_<minor> for this release and every one before it.
        let number: Vec<u32> = version.split('.').take(2).filter_map(|n| n.parse().ok()).collect();
        for (year, minor) in (2018..=2023).flat_map(|y| (1..=4).map(move |m| (y, m))).chain((0..=7).map(|m| (6000, m))) {
            if number[..] >= [year, minor][..] {
                mcs.arg(format!("-define:R{year}_{minor}"));
            }
        }
        for path in &modules {
            mcs.arg(format!("-r:{}", path.display()));
        }
        let built = mcs.arg(format!("-out:{}", out.display())).arg(source).output()?;
        ensure!(built.status.success(), "{}{}", String::from_utf8_lossy(&built.stdout), String::from_utf8_lossy(&built.stderr));
        let bytes = fs::read(&out);
        fs::remove_file(&out)?;
        let probe = vm.load_assembly(&bytes?)?;
        let result = vm.invoke_static(probe, "Probe", "Run", &[]);
        if result.is_err() {
            eprintln!("{}", engine.log.lock().map(|log| log.join("\n")).unwrap_or_default());
        }
        let result = result.with_context(|| format!("{name} on {version}"))?;
        ensure!(result.context("probe result")?.as_i32()? == 1, "{name} on {version}");
        // A probe with frame work is asked after each frame until it is done.
        if vm.find_method(probe, "Probe", "Done", 0).is_ok() {
            let mut done = false;
            for _ in 0..200 {
                engine.clock.lock().expect("clock").advance_frame(20, 0);
                crate::native::lifecycle::frame(&engine, &mut vm).with_context(|| format!("{name} on {version}"))?;
                let result = vm.invoke_static(probe, "Probe", "Done", &[]).with_context(|| format!("{name} on {version}"))?;
                if result.context("probe result")?.as_i32()? != 0 {
                    done = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let log = engine.log.lock().map(|log| log.join("\n")).unwrap_or_default();
            ensure!(done, "{name} on {version} did not finish: {log}");
        }
        if name == "NativeViews" {
            // What the scripts set reaches the simulated system.
            let id = {
                let w = engine.world()?;
                w.objects.iter().filter(|(_, o)| o.class == crate::particles::PARTICLE_SYSTEM && o.name == "system").map(|(id, _)| *id).next().context("particle system")?
            };
            let fields = bind::particles::effective_fields(&engine, &mut vm, id)?;
            let at = |path: &str| bind::props::num(bind::props::field(&fields, path));
            let count = match bind::props::field(&fields, "EmissionModule.m_Bursts") {
                Some(crate::managed::Value::Array(bursts)) => bursts.iter().map(|b| match b {
                    crate::managed::Value::Struct(b) => b.fields("countCurve").and_then(|c| c.float("scalar")),
                    _ => None,
                }).collect(),
                _ => Vec::new(),
            };
            ensure!(
                at("InitialModule.startSpeed.scalar") == Some(3.) && at("lengthInSec") == Some(7.) && at("ShapeModule.radius.value") == Some(2.5) && count == [Some(5.)],
                "{name} on {version}: simulated values {:?} {:?} {:?} {count:?}", at("InitialModule.startSpeed.scalar"), at("lengthInSec"), at("ShapeModule.radius.value")
            );
        }
        // A probe with a UI Toolkit panel checks one repaint.
        if vm.find_method(probe, "Probe", "Drawn", 1).is_ok() {
            bind::uir::repaint_overlays(&engine, &mut vm).with_context(|| format!("{name} on {version}"))?;
            let report = bind::uir::report(&engine, glam::Vec2::new(640., 480.))?;
            eprintln!("{}", engine.log.lock().map(|log| log.join("\n")).unwrap_or_default());
            let report = engine.string(&mut vm, &report)?.context("report text")?;
            let result = vm.invoke_static(probe, "Probe", "Drawn", &[report]).with_context(|| format!("{name} on {version}"))?;
            ensure!(result.context("probe result")?.as_i32()? == 1, "{name} on {version}");
        }
        // A probe with a render pipeline asset checks one rendered frame.
        if vm.find_method(probe, "Probe", "Pipeline", 0).is_ok() {
            let asset = vm.invoke_static(probe, "Probe", "Pipeline", &[])?.context("pipeline asset")?;
            bind::srp::render_once(&engine, &mut vm, asset).with_context(|| format!("{name} on {version}"))?;
            eprintln!("{}", engine.log.lock().map(|log| log.join("\n")).unwrap_or_default());
            if name == "Universal" {
                let g = engine.gfx()?;
                let lit = g.srp.submitted.lights.values().flat_map(|l| l.values()).any(|l| !l.is_empty());
                let count = g.global_vectors.get("_AdditionalLightsCount").copied();
                let post = &g.srp.submitted.post.values().next().context("no post effects")?.env;
                eprintln!("post effects {post:?}");
                ensure!(post["tonemap"] == "aces_fitted" && post["exposure"] == 1.5 && post["glow"]["gain"][0].as_f64().is_some_and(|g| (g - 2.).abs() < 1e-3) && !post.contains_key("vignette"), "{name} on {version}: post effects {post:?}");
                ensure!(lit, "{name} on {version}: no additional light reaches a renderer; count {count:?}, drawn {:?}", g.srp.submitted.order);
            }
            let result = vm.invoke_static(probe, "Probe", "Finish", &[]).with_context(|| format!("{name} on {version}"))?;
            ensure!(result.context("probe result")?.as_i32()? == 1, "{name} on {version}");
        }
    }
    Ok(())
}
