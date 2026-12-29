// SPDX-License-Identifier: MPL-2.0
//! AliceSoft System 1 to 3.0: a scenario volume `ADISK.DAT` (or the other names of the
//! first volume) that is one of the listed titles, or whose pages read as one of the three
//! versions. The adapter opens the volumes itself, so nothing is mounted.
use std::sync::Arc;

use super::*;
use crysirror_core::service::AssetReader;
use crysirror_system3::{ENGINE_ID, services, title::SCENARIOS};
use crysirror_system35::io::Encoding;

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let Some(first) = SCENARIOS.iter().find_map(|n| find(names, n)) else {
        return Ok(None);
    };
    let whole = dir.canonicalize()?;
    let open = |wanted: &str| -> Option<Arc<dyn AssetReader>> {
        let path = dir.join(find(names, wanted)?).canonicalize().ok()?;
        let inside = path.starts_with(&whole) && path.is_file();
        let file = inside.then(|| crate::source_path::SourceFile::open(path))?;
        Some(file.ok()?.into_reader())
    };
    let Some(found) = services::identify(Encoding::Sjis, open) else {
        return Ok(None);
    };
    let evidence = find(names, found.title.scenario()).unwrap_or(first);
    Ok(Some(Plan {
        engine: "AliceSoft System 3",
        project: project(name, [640, 400], ENGINE_ID, json!({})),
        evidence: vec![FileEvidence {
            path: evidence.clone(),
            identity: None,
        }],
        profiles: Default::default(),
        mounts: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A volume with one page.
    fn volume(page: &[u8]) -> Vec<u8> {
        let mut data = vec![2, 0, 3, 0, 4, 0];
        data.resize(256, 0);
        data.extend([1, 1]);
        data.resize(512, 0);
        data.extend_from_slice(page);
        data.resize(768, 0);
        data
    }

    #[test]
    fn scenario_volumes_are_claimed_and_nothing_else() -> Result<()> {
        // Colour 1 for text of System 3, and a wait for ever.
        let page = b"\x02\0Z\x41\x7f\x41\x7f@\x08\0";
        let cases: [(&str, Vec<u8>, bool); 5] = [
            ("adisk.dat", volume(page), true),
            ("ADISK.DAT", volume(b"\x02\0\x01\x01"), false),
            ("ADISK.DAT", b"some other data".to_vec(), false),
            ("ADISK.DAT", vec![], false),
            ("BDISK.DAT", volume(page), false),
        ];
        for (file, data, claimed) in cases {
            let folder = tempfile::tempdir()?;
            std::fs::write(folder.path().join(file), &data)?;
            let dir = SourcePath::local(folder.path());
            let plan = detect(&dir, &listing(&dir)?, "game")?;
            assert_eq!(plan.is_some(), claimed, "{file} of {} bytes", data.len());
            let Some(plan) = plan else { continue };
            let client = &plan.project["clients"][0];
            assert_eq!(client["adapter"], ENGINE_ID);
            let config: crysirror_system3::Config =
                serde_json::from_value(client["config"].clone())?;
            config.validate()?;
            assert_eq!(plan.evidence[0].path, file);
        }
        Ok(())
    }
}
