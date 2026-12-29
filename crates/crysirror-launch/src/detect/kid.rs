// SPDX-License-Identifier: MPL-2.0
//! KID's own engine: `LNK` archives, among them `script.dat` with the start scenario of
//! a known profile, next to that profile's voice archive. The scripts archive's index is
//! read and nothing else. Archives stay as they are; the adapter reads parts of them.
use super::*;
use crysirror_kid::{adapter, resources};
use std::io::{Read, Seek, SeekFrom};

struct Folder<'a> {
    dir: &'a SourcePath,
    names: &'a [String],
}

impl Folder<'_> {
    fn path(&self, name: &str) -> Result<Option<SourcePath>> {
        let Some(found) = find(self.names, name) else {
            return Ok(None);
        };
        let path = self.dir.join(found).canonicalize()?;
        ensure!(path.starts_with(self.dir.canonicalize()?), "KID archive escapes the game folder");
        Ok(path.is_file().then_some(path))
    }
}

impl resources::Files for Folder<'_> {
    fn size(&self, name: &str) -> Result<Option<u64>> {
        self.path(name)?.map(|path| Ok(path.metadata()?.len())).transpose()
    }

    fn read(&self, name: &str, offset: u64, length: usize) -> Result<Vec<u8>> {
        let path = self.path(name)?.with_context(|| format!("{name} is missing"))?;
        let mut file = crate::source_path::SourceFile::open(path)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut data = vec![0; length];
        file.read_exact(&mut data)?;
        Ok(data)
    }
}

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    // A file with this name and magic but another content is some other engine's.
    let Some(profile) = resources::detect(&Folder { dir, names }).unwrap_or_default() else {
        return Ok(None);
    };
    let scripts = profile.archives.scripts;
    let scripts = find(names, scripts).context(scripts)?;
    let config = json!({"root": "", "font": "default"});
    Ok(Some(Plan {
        engine: "KID",
        project: project(name, adapter::CANVAS, adapter::ENGINE_ID, config),
        evidence: vec![FileEvidence { path: scripts.clone(), identity: None }],
        profiles: Default::default(),
        mounts: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An archive of empty entries.
    fn archive(names: &[&str]) -> Vec<u8> {
        let mut out = b"LNK\0".to_vec();
        out.extend((names.len() as u32).to_le_bytes());
        out.extend([0; 8]);
        for name in names {
            let mut entry = [0; 32];
            entry[8..8 + name.len()].copy_from_slice(name.as_bytes());
            out.extend(entry);
        }
        out
    }

    #[test]
    fn known_profiles_are_claimed_and_nothing_else() -> Result<()> {
        let known = archive(&["op00.scr"]);
        let cases: [(&[u8], &str, bool); 8] = [
            (&known, "voice.dat", true),
            (&archive(&["OP.SCR"]), "WAVE.DAT", true),
            // Another game of the engine, and the two profiles mixed up.
            (&archive(&["main.scr"]), "voice.dat", false),
            (&known, "wave.dat", false),
            // Other files of that name: empty, short, another magic, no index.
            (b"", "voice.dat", false),
            (b"LNK\0", "voice.dat", false),
            (&[7; 64], "voice.dat", false),
            (&known[..24], "voice.dat", false),
        ];
        for (scripts, voices, claimed) in cases {
            let folder = tempfile::tempdir()?;
            std::fs::write(folder.path().join("Script.dat"), scripts)?;
            std::fs::write(folder.path().join(voices), archive(&[]))?;
            let dir = SourcePath::local(folder.path());
            let plan = detect(&dir, &listing(&dir)?, "game")?;
            assert_eq!(plan.is_some(), claimed, "{voices} {scripts:x?}");
            let Some(plan) = plan else { continue };
            let client = &plan.project["clients"][0];
            assert_eq!(client["adapter"], adapter::ENGINE_ID);
            serde_json::from_value::<adapter::Config>(client["config"].clone())?.validate()?;
            assert_eq!(plan.evidence[0].path, "Script.dat");
        }
        Ok(())
    }
}
