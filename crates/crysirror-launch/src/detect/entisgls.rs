// SPDX-License-Identifier: MPL-2.0
//! Accept a Cotopha image, never a game based on the NOA extension alone.
use super::*;
use crate::source_path::SourceFile;
use crysirror_core::{
    path::{Mount, VfsPath},
    state::ClientId,
};
use crysirror_resource::{DecodeContext, read_exact_at};
use std::io::Read;

const LIMIT: u64 = 64 * 1024 * 1024;

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    if let Some(script) = find(names, "script.csx") {
        return loose(dir, script, name);
    }
    if let Some(system) = find(names, "system").filter(|d| dir.join(d).is_dir()) {
        let folder = dir.join(system).canonicalize()?;
        if folder.starts_with(dir.canonicalize()?) {
            let files = listing(&folder)?;
            if let Some(file) = find(&files, "script.csx") {
                return loose(dir, &format!("{system}/{file}"), name);
            }
        }
    }
    let mut gde = None;
    for script in with_ext(names, "gde") {
        let path = dir.join(script).canonicalize()?;
        if !path.starts_with(dir.canonicalize()?) || !path.is_file() || path.metadata()?.len() < 64
        {
            continue;
        }
        let mut header = [0; 64];
        SourceFile::open(path)?.read_exact(&mut header)?;
        if crysirror_entisgls::is_gds1(&header) {
            ensure!(gde.is_none(), "multiple GDS execution images");
            gde = Some(script);
        }
    }
    if let Some(script) = gde {
        let codec = find(names, "egld1.exe")
            .context("GDS 1 requires the original Egld1.exe for SVRAC images")?;
        ensure!(
            dir.join(codec)
                .canonicalize()?
                .starts_with(dir.canonicalize()?),
            "GDS codec outside selected game"
        );
        return Ok(Some(Plan {
            engine: "Entis GDS 1",
            project: project(
                name,
                [640, 480],
                "entisgds",
                json!({"script":script,"codec":codec}),
            ),
            evidence: vec![],
            profiles: Default::default(),
            mounts: vec![],
        }));
    }
    let mut packs = with_ext(names, "noa").peekable();
    if packs.peek().is_none() {
        return Ok(None);
    }
    let format =
        crysirror_formats_arc::legacy_archive("entis/noa").context("NOA reader unavailable")?;
    let mut cx = DecodeContext::new(ClientId(1));
    cx.limits.max_entry_size = LIMIT;
    let root = dir.canonicalize()?;
    let mut candidate = None;
    let mut sources = Vec::new();
    for (index, file) in packs.enumerate() {
        ensure!(index < 128, "too many NOA candidates");
        let path = dir.join(file).canonicalize()?;
        if !path.starts_with(&root) || !path.is_file() || path.metadata()?.len() < 64 {
            continue;
        }
        let source = SourceFile::open(path)?.into_reader();
        if format.probe(source.as_ref())?.confidence == 0 {
            continue;
        }
        let archive = format
            .open(source, &cx)
            .with_context(|| format!("index NOA {file}"))?;
        sources.push(file.to_owned());
        for entry in archive.entries() {
            let path = entry.path.replace('\\', "/");
            if !path.eq_ignore_ascii_case("script.csx")
                && !path.eq_ignore_ascii_case("system/script.csx")
            {
                continue;
            }
            let reader = archive.open(entry.id, &cx)?;
            let mut prefix = [0; 64];
            read_exact_at(reader.as_ref(), 0, &mut prefix)?;
            if !crysirror_entisgls::is_cotopha(&prefix) {
                continue;
            }
            ensure!(
                candidate.is_none(),
                "multiple Cotopha images in NOA archives"
            );
            let relative = VfsPath::new(Mount::Asset, &path)?;
            candidate = Some((file.clone(), format!("__entis/{}", relative.relative())));
        }
    }
    let Some((source, script)) = candidate else {
        return Ok(None);
    };
    let archives: Vec<_> = sources
        .iter()
        .enumerate()
        .filter(|(_, s)| **s != source)
        .map(|(index, _)| format!("__entis_pack_{index}"))
        .collect();
    Ok(Some(Plan {
        engine: "EntisGLS",
        project: project(
            name,
            [800, 600],
            "entisgls",
            json!({"script":script,"archives":archives}),
        ),
        profiles: std::collections::BTreeMap::from([(
            "entisgls".into(),
            json!({"limits":{"max_entry_size":LIMIT}}),
        )]),
        // The script controls visibility through OpenToAddArchiveFile.
        // Namespace every provider separately to avoid loose-file collisions.
        mounts: sources
            .into_iter()
            .enumerate()
            .map(|(index, file)| ArchiveMount {
                fallback: false,
                target: if file == source {
                    "__entis".into()
                } else {
                    format!("__entis_pack_{index}")
                },
                source: file,
                options: json!({"format":"entis/noa","profile":"entisgls"}),
            })
            .collect(),
        evidence: Vec::new(),
    }))
}

fn loose(dir: &SourcePath, script: &str, name: &str) -> Result<Option<Plan>> {
    let path = dir.join(script).canonicalize()?;
    ensure!(
        path.starts_with(dir.canonicalize()?),
        "CSX outside selected game"
    );
    if !path.is_file() || path.metadata()?.len() < 64 {
        return Ok(None);
    }
    let mut header = [0; 64];
    SourceFile::open(path)?.read_exact(&mut header)?;
    if !crysirror_entisgls::is_cotopha(&header) {
        return Ok(None);
    }
    Ok(Some(Plan {
        engine: "EntisGLS",
        project: project(name, [800, 600], "entisgls", json!({"script":script})),
        // The shared detector adds config.script to the file evidence.
        evidence: Vec::new(),
        profiles: Default::default(),
        mounts: Vec::new(),
    }))
}
