// SPDX-License-Identifier: MPL-2.0
//! Engine detection for launching an installed game in place
//! (`crysirror play [dir]`, or the binary double-clicked inside the game
//! folder). It recognizes the engine from the folder's own files, opens the
//! protected archives through the shared resource formats to choose their
//! profile, and produces a typed engine resource plan. Only data is read;
//! no native executable or external launcher script runs.
mod majiro;
mod silky;
#[cfg(feature = "core-script-vm")]
mod cocos2d;
#[cfg(feature = "core-script-vm")]
mod tyrano;
mod flash;
mod minori;
mod exhibit;
#[cfg(all(not(target_arch = "wasm32"), feature = "core-script-vm"))]
mod rgss;
#[cfg(all(not(target_arch = "wasm32"), feature = "core-script-vm"))]
mod rpg2k;
#[cfg(all(not(target_arch = "wasm32"), feature = "core-script-vm"))]
mod wolf;
#[cfg(all(not(target_arch = "wasm32"), feature = "core-script-vm"))]
mod rmmv;
#[cfg(all(not(target_arch = "wasm32"), feature = "core-script-vm"))]
mod vnm;
#[cfg(feature = "core-script-vm")]
mod renpy;
#[cfg(feature = "core-3d-unity")]
mod amanatsu;
#[cfg(feature = "unity-player")]
mod unity;
#[cfg(feature = "core-3d-unity")]
mod naughty_dog;
#[cfg(feature = "core-3d-unity")]
mod cm3d2;
#[cfg(feature = "core-3d-unity")]
mod com3d2;
#[cfg(feature = "core-cmvs")]
mod cmvs;
mod system_nnn;
mod system4;
mod ai5win;
mod system3;
mod system35;
mod bgi;
mod softpal;
mod qlie;
mod entisgls;
mod sugarpot;
mod nsystem;
mod n2system;
mod malie;
mod rscript;
mod willplus;
mod aoi;
mod srpgstudio;
mod artemis;
mod bishop;
mod pasture;
mod luca;
mod mages;
mod kid;
mod leaf;
mod illusion;
mod livemaker;
mod yuris;
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use crate::source_path::SourcePath;
use crysirror_translation::siglus as scene_patches;

/// Installation identified from its on-disk structure without an executable
/// runtime. Kept separate from Plan so no caller can start a placeholder VM.
#[derive(Debug, serde::Serialize)]
pub struct RecognitionOnly {
    engine: &'static str,
    profile: &'static str,
    playable: bool,
    executable: String,
    evidence: Value,
}

impl std::fmt::Display for RecognitionOnly {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "recognized {} ({}, {}), but this engine profile has no runtime yet",
               self.engine, self.profile, self.executable)
    }
}

impl std::error::Error for RecognitionOnly {}

/// What `play` runs.
#[derive(Debug, serde::Serialize)]
pub struct Plan {
    pub engine: &'static str,
    pub project: Value,
    pub profiles: std::collections::BTreeMap<String, Value>,
    pub mounts: Vec<ArchiveMount>,
    pub evidence: Vec<FileEvidence>,
}

#[derive(Debug, serde::Serialize)]
pub struct FileEvidence {
    pub path: String,
    pub identity: Option<crysirror_resource::sniff::FileIdentity>,
}

#[derive(Debug, serde::Serialize)]
pub struct ArchiveMount {
    #[serde(skip_serializing_if="std::ops::Not::not")]
    pub fallback: bool,
    pub source: String,
    pub target: String,
    pub options: Value,
}

// The bootstrap script selects its active revision and domains at runtime.
// A sibling discovered by extension can be an unused or unsupported pack.
const HXV4_COMPANION_PROFILE: &str = "hxv4-companion";

impl ArchiveMount {
    pub(crate) fn is_hxv4_companion(&self) -> bool {
        self.options["profile"].as_str() == Some(HXV4_COMPANION_PROFILE)
    }
}

/// File names in `dir`, as found.
fn listing(dir: &SourcePath) -> Result<Vec<String>> {
    let mut names: Vec<String> = dir.read_dir()
        .with_context(|| format!("read {}", dir.display()))?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    names.sort();
    Ok(names)
}

fn find<'a>(names: &'a [String], wanted: &str) -> Option<&'a String> {
    names.iter().find(|n| n.eq_ignore_ascii_case(wanted))
}

fn with_ext<'a>(names: &'a [String], ext: &str) -> impl Iterator<Item = &'a String> {
    let ext = ext.to_owned();
    names.iter().filter(move |n| {
        Path::new(n)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(&ext))
    })
}

/// The game's main executable: signed/configured companions first, then the
/// largest, skipping obvious tools.
fn main_exe(dir: &SourcePath, names: &[String]) -> Option<String> {
    let tool = |n: &str| {
        let l = n.to_ascii_lowercase();
        [
            "support", "setup", "config", "uninst", "launcher", "update", "crash",
        ]
        .iter()
        .any(|t| l.contains(t))
    };
    let exes: Vec<&String> = with_ext(names, "exe").filter(|n| !tool(n)).collect();
    if let Some(e) = exes.iter().find(|e| {
        find(names, &format!("{e}.sig")).is_some() || find(names, &format!("{e}.emb")).is_some()
    }) {
        return Some((*e).clone());
    }
    exes.into_iter()
        .max_by_key(|e| dir.join(e).metadata().map(|m| m.len()).unwrap_or(0))
        .cloned()
}

/// The bounded magic classifier supplies content evidence. Native engine
/// parsers still decide layout/profile support, including encrypted scripts.
pub fn detect(dir: &Path) -> Result<Plan> {
    detect_source(&SourcePath::local(dir))
}

pub fn detect_source(dir: &SourcePath) -> Result<Plan> {
    detect_source_with_entry(dir, None)
}

/// Preserve a file explicitly selected by the host. Directory discovery keeps
/// the existing ranking. The selected entry must belong to this directory.
pub fn detect_source_with_entry(dir: &SourcePath, entry: Option<&str>) -> Result<Plan> {
    let executable = entry.filter(|name| {
        let name = name.to_ascii_lowercase();
        name.ends_with(".exe") || name.ends_with(".x86_64")
    });
    if let Some(entry) = executable {
        ensure!(!entry.contains(['/', '\\', ':']) && !entry.contains('\0'), "invalid executable name");
    }
    let explicit_exe = executable.filter(|s| s.to_ascii_lowercase().ends_with(".exe"));
    let movie = entry.filter(|s| s.to_ascii_lowercase().ends_with(".swf"));
    let mut plan = match movie {
        Some(movie) => {
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "game".into());
            flash::plan(dir, movie, &name)?
        }
        None => detect_layout(dir, explicit_exe, executable, entry)?,
    };
    // Original engines clear the game screen to black before their first
    // draw; the authored-project default is a demo colour.
    if plan.project.get("background").is_none() {
        plan.project["background"] = serde_json::json!([0, 0, 0, 255]);
    }
    let prefix = plan.project["clients"][0]["asset_prefix"].as_str().unwrap_or("");
    if !prefix.is_empty() {
        crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, prefix)?;
    }
    let client_dir = dir.join(prefix).canonicalize()?;
    ensure!(client_dir.starts_with(dir.canonicalize()?), "detection asset prefix escapes game folder");
    let names = listing(&client_dir)?;
    let scoped = |path: &str| if prefix.is_empty() { path.to_owned() } else { format!("{prefix}/{path}") };
    let detector = crysirror_resource::sniff::FileDetector::new()?;
    let mut inputs = std::collections::BTreeSet::new();
    if plan.engine == "KiriKiri" {
        if let Some(entry) = explicit_exe {
            inputs.insert(scoped(entry));
        }
    }
    for mount in &plan.mounts {
        inputs.insert(scoped(&mount.source));
    }
    let config = &plan.project["clients"][0]["config"];
    for key in ["script", "scene", "gameexe", "executable", "movie"] {
        if let Some(path) = config[key].as_str() {
            if client_dir.join(path).is_file() {
                inputs.insert(scoped(path));
            }
        }
    }
    if let Some(exe) = main_exe(&client_dir, &names) {
        inputs.insert(scoped(&exe));
    }
    if plan.engine == "Siglus" && config["scene"].as_str()
        .and_then(|s| s.rsplit('/').next()).is_some_and(|f| f.eq_ignore_ascii_case(scene_patches::BASE)) {
        let folder = config["scene"].as_str().and_then(|p| p.rsplit_once('/')).map(|(d, _)| d);
        let nested;
        let files = if let Some(d) = folder {
            nested = listing(&client_dir.join(d))?;
            &nested
        } else {
            &names
        };
        if let Some(patch) = scene_patches::lookup(files, scene_patches::PATCH)? {
            let relative = folder.map_or_else(|| patch.to_owned(), |d| format!("{d}/{patch}"));
            inputs.insert(scoped(&relative));
        }
    }
    if plan.engine == "RFVP" {
        inputs.extend(with_ext(&names, "hcb").map(|p|scoped(p)));
    }
    if plan.engine == "RealLive" || plan.engine == "AVG32" {
        for key in ["Gameexe.ini", "Seen.txt"] {
            if let Some(path) = find(&names, key) {
                inputs.insert(scoped(path));
            }
        }
    }
    for path in inputs {
        let full = dir.join(&path).canonicalize()?;
        ensure!(
            full.starts_with(&client_dir),
            "detection input escapes client capability root: {path}"
        );
        use std::io::Read;
        let mut file = crate::source_path::SourceFile::open(full)?;
        let length = file.metadata()?.len();
        let expected = length.min(crysirror_resource::sniff::MAX_FILE_PREFIX_BYTES as u64);
        let mut prefix = Vec::new();
        file.by_ref().take(expected).read_to_end(&mut prefix)?;
        ensure!(
            prefix.len() as u64 == expected && file.metadata()?.len() == length,
            "detection input changed or ended during prefix read: {path}"
        );
        // Script bytes are classified before decode only as evidence. Validate
        // the selected NS source after its native XOR transform as well.
        let mut identity = detector.identify_bytes(&prefix)?;
        if let Some(identity) = &mut identity {
            identity.prefix_truncated |= length > prefix.len() as u64;
        }
        plan.evidence.push(FileEvidence { path, identity });
    }
    Ok(plan)
}

fn detect_layout(dir: &SourcePath, explicit_exe: Option<&str>, _unity_executable: Option<&str>, entry: Option<&str>) -> Result<Plan> {
    let names = listing(dir)?;
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "game".into());
    // CatSystem2 installers can carry the actual capability root in data/.
    // Select it from its own startup/INT content, without executing the wrapper.
    for prefix in std::iter::once("").chain(find(&names,"data").map(String::as_str)) {
        let root = dir.join(prefix).canonicalize()?;
        ensure!(root.starts_with(dir.canonicalize()?), "nested game root escapes selected directory");
        if !root.is_dir() { continue; }
        let local = listing(&root)?;
        let Some(config) = find(&local,"config").filter(|n|root.join(n).is_dir()) else { continue; };
        let settings = root.join(config).canonicalize()?;
        ensure!(settings.starts_with(&root), "game config escapes capability root");
        let files = listing(&settings)?;
        let Some(startup) = find(&files,"startup.xml") else { continue; };
        let Some(archive) = with_ext(&local,"int").next() else { continue; };
        let path = root.join(archive).canonicalize()?;
        ensure!(path.starts_with(&root), "native archive escapes capability root");
        use std::io::Read;
        let mut signature = [0;4];
        if crate::source_path::SourceFile::open(path)?.read_exact(&mut signature).is_err() || signature != *b"KIF\0" { continue; }
        return catsystem2(dir,&local,&name,prefix,&format!("{config}/{startup}"));
    }
    #[cfg(feature = "core-3d-unity")]
    if let Some(plan) = com3d2::detect(dir, &names, &name)? { return Ok(plan); }
    #[cfg(feature = "core-3d-unity")]
    if let Some(plan) = cm3d2::detect(dir, &names, &name)? { return Ok(plan); }
    #[cfg(feature = "core-script-vm")]
    if let Some(plan) = renpy::detect(dir, &name)? { return Ok(plan); }
    #[cfg(feature = "core-script-vm")]
    if let Some(plan) = cocos2d::detect(dir, &names, &name)? { return Ok(plan); }
    #[cfg(feature = "core-script-vm")]
    if let Some(plan) = tyrano::detect(dir, &names, &name)? { return Ok(plan); }
    if let Some(plan) = exhibit::detect(dir, &names, &name)? { return Ok(plan); }
    #[cfg(all(not(target_arch = "wasm32"), feature = "core-script-vm"))]
    if let Some(plan) = rgss::detect(dir, &names, &name)? { return Ok(plan); }
    #[cfg(all(not(target_arch = "wasm32"), feature = "core-script-vm"))]
    if let Some(plan) = rpg2k::detect(dir, &names, &name)? { return Ok(plan); }
    #[cfg(all(not(target_arch = "wasm32"), feature = "core-script-vm"))]
    if let Some(plan) = wolf::detect(dir, &names, &name)? { return Ok(plan); }
    #[cfg(all(not(target_arch = "wasm32"), feature = "core-script-vm"))]
    if let Some(plan) = rmmv::detect(dir, &names, &name)? { return Ok(plan); }
    #[cfg(all(not(target_arch = "wasm32"), feature = "core-script-vm"))]
    if let Some(plan) = vnm::detect(dir, &names, &name)? { return Ok(plan); }
    #[cfg(feature = "core-3d-unity")]
    if let Some(plan) = amanatsu::detect(dir, &names, &name)? { return Ok(plan); }
    #[cfg(feature = "core-3d-unity")]
    if let Some(plan) = naughty_dog::detect(dir, &names, &name)? { return Ok(plan); }
    if let Some(plan) = system4::detect(dir, &names, &name)? { return Ok(plan); }
    if let Some(plan) = system35::detect(dir, &names, &name)? { return Ok(plan); }
    if let Some(plan) = system3::detect(dir, &names, &name)? { return Ok(plan); }
    if let Some(plan) = ai5win::detect(dir, &names, &name)? { return Ok(plan); }
    if let Some(plan) = majiro::detect(dir, &names, &name)? { return Ok(plan); }
    if let Some(plan) = silky::detect(dir, &names, &name, explicit_exe)? { return Ok(plan); }
    #[cfg(feature = "core-cmvs")]
    if let Some(plan) = cmvs::detect(dir, &names, &name)? { return Ok(plan); }
    if let Some(plan) = system_nnn::detect(dir, &names, &name)? { return Ok(plan); }
    if let Some(plan) = bgi::detect(dir,&names,&name)? {return Ok(plan);}
    if let Some(plan) = softpal::detect(dir,&names,&name)? {return Ok(plan);}
    if let Some(plan) = qlie::detect(dir,&names,&name,explicit_exe)? {return Ok(plan);}
    if let Some(plan) = minori::detect(dir, &names, &name)? { return Ok(plan); }
    if let Some(plan) = entisgls::detect(dir,&names,&name)? {return Ok(plan);}
    if let Some(plan) = sugarpot::detect(dir,&names,&name)? {return Ok(plan);}
    if let Some(plan) = nsystem::detect(dir,&names,&name)? {return Ok(plan);}
    if let Some(plan) = malie::detect(dir,&names,&name)? {return Ok(plan);}
    if let Some(plan) = n2system::detect(dir,&names,&name)? {return Ok(plan);}
    if let Some(plan) = rscript::detect(dir,&names,&name)? {return Ok(plan);}
    if let Some(plan) = willplus::detect(dir,&names,&name)? {return Ok(plan);}
    if let Some(plan) = aoi::detect(dir,&names,&name)? {return Ok(plan);}
    if let Some(plan) = srpgstudio::detect(dir, &names, &name)? { return Ok(plan); }
    if let Some(plan) = artemis::detect(dir,&names,&name)? {return Ok(plan);}
    if let Some(plan) = bishop::detect(dir,&names,&name)? {return Ok(plan);}
    if let Some(plan) = pasture::detect(dir, &names, &name)? { return Ok(plan); }
    if let Some(plan) = livemaker::detect(dir,&names,&name)? {return Ok(plan);}
    if let Some(plan) = yuris::detect(dir, &name)? { return Ok(plan); }
    if let Some(plan) = luca::detect(dir, &names, explicit_exe, &name)? { return Ok(plan); }
    if let Some(plan) = mages::detect(dir, &names, &name)? { return Ok(plan); }
    if let Some(plan) = kid::detect(dir, &names, &name)? { return Ok(plan); }
    if let Some(plan) = leaf::detect(dir, &names, &name)? { return Ok(plan); }
    if find(&names, "data.xp3").is_some() || find(&names, "arc").is_some() {
        let archives = krkr_probe::with_archive_directory(dir, &names)?;
        if krkr_probe::startup_archive(&archives).is_some() {
            return krkr(dir, &archives, &name, explicit_exe);
        }
    }
    if find(&names, "gameexe.ini").is_some() && find(&names, "seen.txt").is_some() {
        return reallive(dir, &names, &name);
    }
    if find(&names, "gameexe.ini").is_some()
        && (find(&names, "pdt").is_some()
            || with_ext(&names, "exe").any(|e| e.to_ascii_lowercase().starts_with("avg32")))
    {
        return Ok(Plan {
            engine: "AVG32",
            project: project(
                &name,
                [640, 480],
                "avg32",
                json!({"root": "", "font": "default"}),
            ),
            evidence: Vec::new(),
            profiles: Default::default(),
            mounts: Vec::new(),
        });
    }
    if ["nscript.dat", "pscript.dat", "0.txt", "00.txt"]
        .iter()
        .any(|s| find(&names, s).is_some())
    {
        return nscripter(dir, &names, &name);
    }
    if let Some((scene, gameexe)) = siglus_pair(&names, entry)? {
        return siglus_plan(dir, &names, &name, scene.to_owned(), gameexe, true);
    }
    if find(&names, scene_patches::BASE).is_some() {
        return siglus(dir, &names, &name, "", &names);
    }
    if ["Gameexe.dat", "Gameexe.ini"].iter().any(|n| find(&names, n).is_some()) {
        if find(&names, scene_patches::PATCH).is_some() {
            return siglus(dir, &names, &name, "", &names);
        }
        if let Some(data) = find(&names, "Data")
            && dir.join(data).is_dir()
        {
            let folder = dir.join(data).canonicalize()?;
            ensure!(folder.starts_with(dir.canonicalize()?), "Siglus Data escapes root");
            let files = listing(&folder)?;
            if find(&files, scene_patches::BASE).is_some() || find(&files, scene_patches::PATCH).is_some() {
                return siglus(dir, &names, &name, data, &files);
            }
        }
    }
    if with_ext(&names, "hcb").next().is_some() {
        return rfvp(dir, &names, &name);
    }
    if let Some(adv) = find(&names, "Advdata") {
        let root = dir.join(adv);
        let entries = listing(&root)?;
        if let Some(mes) = find(&entries, "MES") {
            let scripts = listing(&root.join(mes))?;
            if let Some(start) = find(&scripts, "start.mes") {
                // Select only the bounded native execution ABI implemented
                // by the first-class adapter; images alone never establish it.
                let path = root.join(mes).join(start).canonicalize()?;
                ensure!(
                    path.starts_with(dir.canonicalize()?),
                    "Circus script escapes game folder"
                );
                use std::io::Read;
                let mut bytes = Vec::new();
                crate::source_path::SourceFile::open(path)?
                    .take(16 * 1024 * 1024 + 1)
                    .read_to_end(&mut bytes)?;
                if bytes.len() >= 8 && bytes.len() <= 16 * 1024 * 1024 {
                    let count = u32::from_le_bytes(bytes[..4].try_into()?) as usize;
                    let marker = u32::from_le_bytes(bytes[4..8].try_into()?);
                    if count <= 65535 && marker == 3 {
                        let offset = 4 + count * 6;
                        if let Some(version) = bytes.get(offset..offset + 3) {
                            let abi = match version {
                                [0xb6, 0xaa, 0] => Some("dc4 / 0xaab6"),
                                [0xb6, 0xab, 0] => Some("dc4ph / 0xabb6"),
                                [0x9f, 0xa0, 0] => Some("dc3wy / 0xa09f"),
                                [0x71, 0x8a, 0] => Some("dc3 / 0x8a71"),
                                [0xb9, 0xa6, 0] => Some("adv32 / 0xa6b9"),
                                [0x9a, 0x9f, 0] => Some("adv32 / 0x9f9a"),
                                [0x97, 0x9e, 0] => Some("adv32 / 0x9e97"),
                                _ => None,
                            };
                            if let Some(abi) = abi {
                                if matches!(version,[0xb6,0xaa,0]|[0xb6,0xab,0]|[0x9f,0xa0,0]|[0x71,0x8a,0]|[0xb9,0xa6,0]|[0x9a,0x9f,0]|[0x97,0x9e,0]) {
                                    {
                                        let program=crysirror_circus::Program::parse(&bytes)?;
                                        let (canvas,config)=match program.profile {
                                            crysirror_circus::Profile::Dc4PlusHarmony=>([1280,720],json!({"script":"start","font":"default"})),
                                            crysirror_circus::Profile::Dc3WithYou=>([1024,576],json!({"script":"start","font":"default","abi":"dc3wy-a09f","installation_policy":"mounted-resources"})),
                                            //D.C.III runs on the DC3WY interpreter through
                                            //crysirror_circus::dc3_original's opcode translation.
                                            crysirror_circus::Profile::Dc3=>([1024,576],json!({"script":"start","font":"default","abi":"dc3-8a71","installation_policy":"mounted-resources"})),
                                            crysirror_circus::Profile::Adv32A6b9=>([1280,720],json!({"script":"start","font":"default","abi":"adv32-a6b9"})),
                                            crysirror_circus::Profile::Adv32A9f9a=>([1280,720],json!({"script":"start","font":"default","abi":"adv32-a9f9a"})),
                                            crysirror_circus::Profile::Dc4=>([1280,720],json!({"script":"start","font":"default","abi":"dc4-aab6"})),
                                            crysirror_circus::Profile::Adv32A9e97=>([1280,720],json!({"script":"start","font":"default","abi":"adv32-9e97"})),
                                            _=>bail!("Circus execution/header profile mismatch"),
                                        };
                                        return Ok(Plan {
                                            engine:"circus",
                                            project:project(&name,canvas,"circus",config),
                                            evidence:vec![FileEvidence {path:format!("{adv}/{mes}/{start}"),identity:None}],
                                            profiles:Default::default(),mounts:Vec::new(),
                                        });
                                    }
                                }
                                bail!("recognized Circus MES ({abi}) in {}; native execution for this ABI is not implemented",dir.display());
                            }
                            if version[2]==0 {
                                let abi=u16::from_le_bytes([version[0],version[1]]);
                                bail!("recognized Circus MES ABI {abi:#06x} in {}; this script version has no native interpreter yet",dir.display());
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(system)=find(&names,"System.MES") {
        use std::io::Read;
        let mut signature=[0;9];
        let mut file=crate::source_path::SourceFile::open(dir.join(system))?;
        if file.read_exact(&mut signature).is_ok() && &signature==b"#SYS_SET\0" {
            ensure!(find(&names,"DC.EXE").is_some(),"recognized early Circus System.MES in {} without the reviewed DC.EXE front end",dir.display());
            return Ok(Plan {
                engine:"circus",
                project:project(&name,[800,600],"circus",json!({"script":"start","font":"default","abi":"dc1-advtxt","installation_policy":"mounted-resources"})),
                evidence:vec![FileEvidence{path:system.clone(),identity:None}],
                profiles:Default::default(),mounts:Vec::new(),
            });
        }
    }
    if let Some(mes)=find(&names,"MES") {
        let scripts=listing(&dir.join(mes))?;
        if let Some(start)=find(&scripts,"start.mes") {
            use std::io::Read;
            let mut bytes=Vec::new();
            crate::source_path::SourceFile::open(dir.join(mes).join(start))?.take(16*1024*1024+1).read_to_end(&mut bytes)?;
            if bytes.len()>=4 && bytes.len()<=16*1024*1024 {
                let count=u32::from_le_bytes(bytes[..4].try_into()?) as usize;
                if count<=65535 && bytes.get(4+count*4..6+count*4)==Some(&[0x69,0x57]) {
                    let program=crysirror_circus::Program::parse(&bytes)?;
                    ensure!(program.profile==crysirror_circus::Profile::Dc2PlusCommunication,"Circus root MES execution/header mismatch");
                    return Ok(Plan {engine:"circus",project:project(&name,[800,600],"circus",json!({"script":"start","font":"default","abi":"dc2pc-5769","installation_policy":"mounted-resources"})),evidence:vec![FileEvidence{path:format!("{mes}/{start}"),identity:None}],profiles:Default::default(),mounts:Vec::new()});
                }
            }
        }
    }
    if let Some(plan) = flash::detect(dir, &names, &name)? { return Ok(plan); }
    #[cfg(feature = "unity-player")]
    if let Some(plan) = unity::detect(dir, &names, &name, _unity_executable)? { return Ok(plan); }
    if let Some(report) = illusion::recognize(dir, &names, entry)? {
        if let Some(plan) = illusion::scene_plan(dir, &names, &name, &report)? {
            return Ok(plan);
        }
        return Err(report.into());
    }
    bail!("no supported game engine recognized in {}", dir.display())
}

pub(crate) const INSTALLED_GAME: &str = "local-installed";

fn project(name: &str, canvas: [u32; 2], adapter: &str, config: Value) -> Value {
    json!({
        "schema": 2,
        "name": name,
        "content_revision": "1",
        // Informational: `play` passes the game folder as the asset root.
        "assets": "game",
        "canvas": canvas,
        "clients": [{"name": "game", "game": INSTALLED_GAME, "adapter": adapter, "config": config}],
    })
}

fn catsystem2(dir:&SourcePath,names:&[String],name:&str,prefix:&str,startup_path:&str)->Result<Plan> {
    {
        use std::io::Read;
        let root=dir.join(prefix).canonicalize()?;
        let startup_file=root.join(startup_path).canonicalize()?;
        ensure!(startup_file.starts_with(&root),"CatSystem2 startup escapes capability root");
        let mut bytes=Vec::new();
        crate::source_path::SourceFile::open(startup_file)?.take(1024*1024+1).read_to_end(&mut bytes)?;
        let startup=crysirror_catsystem2::parse_startup(&bytes)?;
        let executable=find(names,"cs2.exe").cloned().or_else(||main_exe(&root,names)).context("CatSystem2 archive profile executable missing")?;
        let archive=startup.script.split('/').next().context("CatSystem2 script path missing")?;
        ensure!(find(names,archive).is_some_and(|p|Path::new(p).extension().and_then(|e|e.to_str()).is_some_and(|e|e.eq_ignore_ascii_case("int"))),"CatSystem2 startup archive is absent");
        let mut p=project(name,startup.canvas,"catsystem2",json!({"script":startup.script,"font":"default","heap_bytes":startup.heap_bytes,"executable":executable.clone(),"canvas":startup.canvas}));
        if !prefix.is_empty(){p["clients"][0]["asset_prefix"]=json!(prefix);}
        // Some titles ship an ordinary archive as `<name>.int.FWP`; it serves as `<name>.int`.
        let renamed=with_ext(names,"fwp").filter(|n|n.len()>4&&n[..n.len()-4].to_ascii_lowercase().ends_with(".int")).map(|source|(source.clone(),source[..source.len()-4].to_owned()));
        let mounts=with_ext(names,"int").map(|source|(source.clone(),source.clone())).chain(renamed).map(|(source,target)|ArchiveMount{fallback:false,source,target,options:json!({"format":"cat-system/int","profile":"game"})}).collect();
        Ok(Plan{engine:"CatSystem2",project:p,profiles:std::collections::BTreeMap::from([("game".into(),json!({"limits":{"max_entry_size":1024u64*1024*1024},"parameters":{"cat-system/int":{"executable":executable}}}))]),mounts,evidence:vec![FileEvidence{path:if prefix.is_empty(){startup_path.to_owned()}else{format!("{prefix}/{startup_path}")},identity:None}]})
    }
}

/// RealLive: `#SCREENSIZE_MOD` selects the canvas (0 = 640x480, 1 = 800x600,
/// 999 = explicit size).
fn reallive(dir: &SourcePath, names: &[String], name: &str) -> Result<Plan> {
    let ini = dir.join(find(names, "gameexe.ini").unwrap()).read()?;
    let text = String::from_utf8_lossy(&ini);
    let mut canvas = [640, 480];
    if let Some(line) = text
        .lines()
        .find(|l| l.trim_start().starts_with("#SCREENSIZE_MOD"))
    {
        let nums: Vec<u32> = line
            .split(['=', '.', ',', ' '])
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        canvas = match nums.as_slice() {
            [0, ..] => [640, 480],
            [1, ..] => [800, 600],
            [999, w, h, ..] => [*w, *h],
            _ => bail!("unrecognized RealLive #SCREENSIZE_MOD: {line}"),
        };
    }
    Ok(Plan {
        engine: "RealLive",
        project: project(name, canvas, "reallive", json!({"root": ""})),
        evidence: Vec::new(),
        profiles: Default::default(),
        mounts: reallive_voice_mounts(dir, &ini)?,
    })
}

// Keep the original voice packs intact. The common resource registry indexes
// their numbered audio entries; the VM only selects the native pack/sample ID.
fn reallive_voice_mounts(dir: &SourcePath, ini: &[u8]) -> Result<Vec<ArchiveMount>> {
    use crysirror_reallive::vm::{Gameexe, Nls};
    let exe = Gameexe::from_bytes(ini, Nls::Sjis);
    let requested = exe.get("FOLDNAME.KOE").and_then(|e| e.str(0)).unwrap_or("koe").replace('\\', "/");
    let root = dir.canonicalize()?;
    let mut folder = dir.to_path_buf();
    if !requested.is_empty() && requested != "." {
        let path = crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, &requested)?;
        for component in path.relative().split('/') {
            let names = listing(&folder)?;
            let Some(actual) = find(&names, component) else { return voice_packs_in(dir, &root, &[dir.to_path_buf()]); };
            folder = folder.join(actual);
            ensure!(folder.canonicalize()?.starts_with(&root), "RealLive voice directory escapes game capability root");
        }
    }
    voice_packs_in(dir, &root, &[dir.to_path_buf(), folder])
}

fn voice_packs_in(dir: &SourcePath, root: &SourcePath, folders: &[SourcePath]) -> Result<Vec<ArchiveMount>> {
    let mut packs = std::collections::BTreeMap::new();
    for folder in folders {
        if !folder.is_dir() { continue; }
        let names = listing(folder)?;
        ensure!(names.len() <= 32768, "RealLive voice directory entry budget");
        for name in names {
            let format = match Path::new(&name).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
                Some("koe") => "real-live/koepac",
                Some("ovk") => "real-live/ovk",
                Some("nwk") => "real-live/nwk",
                _ => continue,
            };
            let file = folder.join(&name);
            ensure!(file.is_file() && file.canonicalize()?.starts_with(root), "RealLive voice pack escapes game capability root");
            let relative = file.strip_prefix(dir)?.to_str().context("RealLive voice path is not UTF-8")?.replace('\\', "/");
            packs.insert(relative, format);
            ensure!(packs.len() <= crysirror_runtime::vfs::MAX_PROVIDER_MOUNTS, "RealLive voice archive mount budget");
        }
    }
    Ok(packs.into_iter().map(|(source, format)| ArchiveMount { fallback:false, target: source.clone(), source, options: json!({"format":format}) }).collect())
}

struct KrkrEntry {
    executable: String,
    overlay: Option<crysirror_krkr::storage::LauncherOverlay>,
    language: Option<&'static str>,
    offline_steam_app_id: Option<u32>,
}

fn kari_offline_steam_app_id(dir: &SourcePath, names: &[String]) -> Option<u32> {
    let provider = find(names, "steam_api.dll")?;
    let bytes = read_bounded(dir, provider, 16 * 1024 * 1024).ok()?;
    // This edition ships a local Steam API provider alongside the language
    // launcher. Ordinary Steam SDK DLLs export the same functions, so their
    // presence alone cannot select the local mode.
    let markers: &[&[u8]] = &[b"gbe_fork", b"steam_settings", b"SteamAPI_Init\0",
        b"SteamAPI_RestartAppIfNecessary\0"];
    (bytes.starts_with(b"MZ") && markers.iter().all(|marker|
        bytes.windows(marker.len()).any(|part| part == *marker)
    )).then_some(4204940)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct KrkrPatchManifest {
    game_executable_file: String,
    #[serde(default)]
    patch_archives: Vec<String>,
    #[serde(default)]
    patch_protocols: Vec<String>,
    #[serde(default)]
    patch_no_protocol: bool,
}

fn krkr_entry(dir: &SourcePath, names: &[String], entry: Option<&str>) -> Result<KrkrEntry> {
    let root = dir.canonicalize()?;
    let scoped_file = |name: &str| -> Result<SourcePath> {
        let file = root.join(name).canonicalize()?;
        ensure!(file.starts_with(&root) && file.is_file(), "KiriKiri entry outside game directory");
        Ok(file)
    };
    // This launcher supplies the locale the runtime needs before it loads
    // localization scripts. Recognize its bounded command data only. The
    // native datapath is replaced by CrySirror's scoped save root.
    if entry.is_none_or(|name| name.eq_ignore_ascii_case("karigurashi.exe"))
        && let Some(launcher) = find(names, "karigurashi.exe")
    {
        scoped_file(launcher)?;
        if let Ok(bytes) = read_bounded(dir, launcher, 1024 * 1024) {
            let command: Vec<_> = "kari.exe\" -datapath=$(exepath)\\savedata_chs -langid=chs\0"
                .encode_utf16().flat_map(u16::to_le_bytes).collect();
            if bytes.starts_with(b"MZ") && bytes.windows(command.len()).any(|part| part == command) {
                let runtime = find(names, "kari.exe").context("Kari launcher runtime kari.exe missing")?;
                scoped_file(runtime)?;
                log::info!("KiriKiri selected launcher {launcher}; runtime {runtime}, language chs");
                return Ok(KrkrEntry {
                    executable: runtime.clone(),
                    overlay: None,
                    language: Some("chs"),
                    offline_steam_app_id: kari_offline_steam_app_id(dir, names),
                });
            }
        }
    }
    let Some(entry) = entry else {
        let executable = main_exe(dir, names).context("KiriKiri game without an executable")?;
        return Ok(KrkrEntry { executable, overlay: None, language: None, offline_steam_app_id: None });
    };
    let selected = find(names, entry).context("selected KiriKiri executable missing")?;
    let selected_file = scoped_file(selected)?;
    if let Some(manifest) = find(names, "KrkrPatch.json") {
        // Identify the launcher before consulting its manifest. A second
        // standalone game EXE in the directory remains selectable on its own.
        use std::io::Read;
        let mut prefix = Vec::new();
        crate::source_path::SourceFile::open(selected_file)?.take(1024 * 1024).read_to_end(&mut prefix)?;
        let manifest_name = b"KrkrPatch.json";
        let utf16: Vec<u8> = manifest_name.iter().flat_map(|&c| [c, 0]).collect();
        if prefix.starts_with(b"MZ") && [manifest_name.as_slice(), utf16.as_slice()].iter()
            .any(|needle| prefix.windows(needle.len()).any(|s| s.eq_ignore_ascii_case(needle))) {
            scoped_file(manifest)?;
            let bytes = read_bounded(dir, manifest, 64 * 1024)?;
            let config: KrkrPatchManifest = serde_json::from_slice(
                bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes),
            ).with_context(|| format!("parse {manifest}"))?;
            let runtime = &config.game_executable_file;
            ensure!(runtime.to_ascii_lowercase().ends_with(".exe") && !runtime.contains(['/', '\\', ':', '\0']), "invalid launcher runtime name");
            let runtime = find(names, runtime).context("launcher runtime executable missing")?;
            scoped_file(runtime)?;
            log::info!("KiriKiri selected launcher {selected}; runtime {runtime}");
            let overlay = if config.patch_archives.is_empty() {
                None
            } else {
                let protocols = config.patch_protocols.iter().map(|protocol| {
                    protocol.strip_suffix("://").map(str::to_ascii_lowercase)
                        .with_context(|| format!("invalid KiriKiri launcher protocol: {protocol}"))
                }).collect::<Result<Vec<_>>>()?;
                let mut overlay = crysirror_krkr::storage::LauncherOverlay {
                    archives: config.patch_archives,
                    protocols,
                    no_protocol: config.patch_no_protocol,
                };
                overlay.validate()?;
                for archive in &mut overlay.archives {
                    let file = find(names, archive).with_context(|| format!("KiriKiri launcher XP3 `{archive}` is missing"))?;
                    scoped_file(file)?;
                    archive.clone_from(file);
                }
                Some(overlay)
            };
            return Ok(KrkrEntry { executable: runtime.to_owned(), overlay, language: None, offline_steam_app_id: None });
        }
    }
    log::info!("KiriKiri selected runtime {selected}");
    Ok(KrkrEntry { executable: selected.to_owned(), overlay: None, language: None, offline_steam_app_id: None })
}

fn krkr(dir: &SourcePath, names: &[String], name: &str, explicit_exe: Option<&str>) -> Result<Plan> {
    use krkr_probe::*;
    let KrkrEntry { executable: exe, overlay, language, offline_steam_app_id } =
        krkr_entry(dir, names, explicit_exe)?;
    let tpm = filter_modules(dir, names);
    // Profiles in order of evidence; the first that opens data.xp3 and
    // finds its startup wins.
    let mut tried = Vec::new();
    let mut candidates = Vec::new();
    if let Some(profile) = find(names, "crysirror-nana.local.json") {
        let setup_file = exe.rsplit_once('.')
            .and_then(|(stem, _)| find(names, &format!("{stem}.key")))
            .filter(|name| dir.join(name).is_file()).cloned();
        candidates.push(Protection::Nana { profile: profile.clone(), setup_file });
    }
    candidates.push(Protection::ArchiveFilter);
    if !tpm.is_empty() {
        candidates.push(Protection::AdlerXor {
            modules: tpm.clone(),
        });
        candidates.push(Protection::Cxdec {
            modules: tpm.clone(),
            setup: false,
        });
        // Some classic filters keep the boundary config in the executable
        // and an encoded generator/table in a companion. Recovery must see
        // both capabilities; trying each module in isolation cannot combine
        // their structurally validated facts. Keep the shared module bound.
        if tpm.len() < 16 {
            let mut modules = vec![exe.clone()];
            modules.extend(tpm.iter().cloned());
            candidates.push(Protection::Cxdec { modules, setup: false });
        }
    }
    candidates.push(Protection::Hxv4);
    candidates.push(Protection::Cxdec {
        modules: vec![exe.clone()],
        setup: true,
    });
    candidates.push(Protection::HashFoldXor { key_bias: None, zero_key: None });
    candidates.push(Protection::Plain);
    for protection in candidates {
        match open(dir, &exe, &protection) {
            Ok(archive) => {
                let protection = match protection.authenticated(&archive) {
                    Ok(profile) => profile,
                    Err(err) => {
                        tried.push(format!("{}: {err:#}", protection.label()));
                        continue;
                    }
                };
                match canvas(dir, &exe, &archive, &protection) {
                    Ok(canvas) => {
                        let archives: Vec<_> = with_ext(names, "xp3")
                            .filter(|n| !dir.join(n).is_dir()).cloned().collect();
                        let prmi = matches!(protection, Protection::AdlerXor { .. })
                            && archive.has_prmi_filter(dir);
                        let mut plan = plan(&archives, name, &exe, protection, canvas)?;
                        if prmi {
                            let mut shells = vec!["prmi.tpm"];
                            if exe.eq_ignore_ascii_case("プラマイウォーズ.exe") {
                                // This release only registers krflash. A shell is valid
                                // solely on hosts without the built-in SWF player.
                                if !crysirror_krkr::has_builtin_plugin("krflash.dll")
                                    && prumai_krflash_revision(dir)
                                {
                                    shells.push("krflash.dll");
                                }
                                if prumai_chinese_patch(dir, names) {
                                    plan.project["clients"][0]["config"]["locale"] = json!("zh-CN");
                                }
                            }
                            plan.project["clients"][0]["config"]["plugin_shells"] = json!(shells);
                        }
                        if let Some(language) = language {
                            plan.project["clients"][0]["config"]["arguments"]["-langid"] = json!(language);
                            plan.project["clients"][0]["config"]["locale"] = json!("zh-CN");
                        }
                        if exe.eq_ignore_ascii_case("WagamamaHighSpecOC_ct.exe")
                            && wagamama_localized_project(dir) {
                            plan.project["clients"][0]["config"]["loose_override_directory"] = json!("Project");
                            log::info!("KiriKiri selected the launcher's Project resource directory");
                        }
                        if let Some(app_id) = offline_steam_app_id {
                            plan.project["clients"][0]["config"]["offline_steam_app_id"] = json!(app_id);
                            log::info!("KiriKiri using the launcher's local Steam API profile");
                        }
                        if let Some(overlay) = overlay {
                            configure_krkr_overlay(&mut plan, overlay)?;
                        }
                        return Ok(plan);
                    }
                    Err(e) => tried.push(format!("{} canvas: {e:#}", protection.label())),
                }
            },
            Err(e) => tried.push(format!("{}: {e:#}", protection.label())),
        }
    }
    bail!(
        "KiriKiri startup detection failed (archive protection or initial canvas):\n  {}",
        tried.join("\n  ")
    )
}

fn configure_krkr_overlay(
    plan: &mut Plan,
    overlay: crysirror_krkr::storage::LauncherOverlay,
) -> Result<()> {
    let profile = "launcher-overlay";
    for archive in &overlay.archives {
        let mount = plan.mounts.iter_mut().find(|mount| &mount.source == archive)
            .with_context(|| format!("missing KiriKiri launcher mount for `{archive}`"))?;
        // Explicit launcher archives are ordinary XP3. An HXV4 companion
        // profile would leak the base executable's protection into this mount.
        mount.options["profile"] = json!(profile);
    }
    let limits = plan.profiles["game"]["limits"].clone();
    plan.profiles.insert(profile.into(), json!({ "limits": limits }));
    log::info!("KiriKiri launcher override archives (first match wins): {}", overlay.archives.join(", "));
    plan.project["clients"][0]["config"]["launcher_overlay"] = serde_json::to_value(overlay)?;
    Ok(())
}


/// Developer search over a KiriKiri game's own script text: opens every XP3
/// with the protection profile that startup detection selects and returns
/// `archive:entry: line` for each script line (or compiled-TJS2 UTF-16
/// constant) containing `needle`. Reads only; nothing leaves the caller.
pub fn kirikiri_script_search(dir: &Path, needle: &str, limit: usize) -> Result<Vec<String>> {
    use crysirror_resource::read_all;
    use krkr_probe::*;
    let dir = SourcePath::local(dir);
    let names = with_archive_directory(&dir, &listing(&dir)?)?;
    let exe = main_exe(&dir, &names).context("KiriKiri game without an executable")?;
    let tpm = filter_modules(&dir, &names);
    let mut candidates = vec![Protection::ArchiveFilter];
    if !tpm.is_empty() {
        candidates.push(Protection::AdlerXor { modules: tpm.clone() });
        candidates.push(Protection::Cxdec { modules: tpm.clone(), setup: false });
    }
    candidates.extend([
        Protection::Hxv4,
        Protection::Cxdec { modules: vec![exe.clone()], setup: true },
        Protection::HashFoldXor { key_bias: None, zero_key: None },
        Protection::Plain,
    ]);
    let protection = candidates.into_iter()
        .find_map(|p| open(&dir, &exe, &p).ok().and_then(|a| p.authenticated(&a).ok()))
        .context("no protection profile opens data.xp3")?;
    let context: usize = std::env::var("KRKR_GREP_CONTEXT").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut out = Vec::new();
    let mut archives: Vec<String> = names.iter().filter(|n| n.to_ascii_lowercase().ends_with(".xp3")).cloned().collect();
    archives.sort();
    for name in archives {
        let Ok(opened) = open_archive(&dir, &name, &exe, &protection) else { continue };
        for entry in opened.archive.entries() {
            let lower = entry.path.to_ascii_lowercase();
            // `ext:.psd` lists entry names instead of searching text.
            if let Some(ext) = needle.strip_prefix("ext:") {
                if lower.ends_with(&ext.to_ascii_lowercase()) {
                    out.push(format!("{name}:{} ({} bytes)", entry.path, entry.size));
                    if out.len() >= limit { return Ok(out); }
                }
                continue;
            }
            // `file:path` prints one whole entry instead of searching.
            let whole = needle.strip_prefix("file:");
            if whole.is_some_and(|f| !lower.ends_with(&f.to_ascii_lowercase())) {
                continue;
            }
            let named = [".tjs", ".ks", ".txt", ".csv", ".ini", ".json", ".func", ".scn"].iter().any(|e| lower.ends_with(e));
            // Hash-named archives (HXV4) carry no extension: sniff content.
            let hashed = !lower.contains('.') && entry.size <= 8 << 20;
            if !named && !hashed {
                continue;
            }
            let Ok(reader) = opened.archive.open(entry.id, &opened.context) else { continue };
            let Ok(bytes) = read_all(reader.as_ref(), 64 * 1024 * 1024) else { continue };
            if hashed && !(bytes.starts_with(b"TJS2") || bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xfe])) {
                continue;
            }
            let text = if bytes.starts_with(b"TJS2") {
                let decompiled = crysirror_tjs2::bytecode::BytecodeFile::parse(&bytes).ok().and_then(|file| {
                    // KRKR_GREP_OBJECTS lists code objects; KRKR_GREP_OBJECT=n
                    // decompiles only object n.
                    if whole.is_some() && std::env::var_os("KRKR_GREP_OBJECTS").is_some() {
                        let text = file.objects.iter().enumerate().map(|(i, o)| format!(
                            "#{i} parent={:?} {:?} {}", o.parent, o.context_type, o.name(&file).unwrap_or(""),
                        )).collect::<Vec<_>>().join("\n");
                        return Some(text);
                    }
                    let object_index = std::env::var("KRKR_GREP_OBJECT").ok().and_then(|v| v.parse().ok());
                    if let (Some(n), Some(_)) = (object_index, std::env::var_os("KRKR_GREP_DISASM")) {
                        return file.disassemble_object_full(n).ok();
                    }
                    crysirror_tjs2::decompile::decompile(&file, &crysirror_tjs2::decompile::DecompileOptions { object_index, ..Default::default() }).ok()
                        .map(|out| out.sources.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join("\n"))
                });
                match decompiled {
                    Some(text) => text,
                    None => continue,
                }
            } else {
                let Ok(text) = crysirror_resource::text_stream::decode_auto(&bytes, 64 * 1024 * 1024) else { continue };
                text
            };
            let lines: Vec<&str> = text.lines().collect();
            if whole.is_some() {
                out.extend(lines.iter().enumerate().map(|(k, l)| format!("{name}:{}:{}: {}", entry.path, k + 1, l.trim_end())));
                return Ok(out);
            }
            for (line_no, line) in lines.iter().enumerate() {
                if line.contains(needle) {
                    for (k, shown) in lines.iter().enumerate().skip(line_no).take(context + 1) {
                        out.push(format!("{name}:{}:{}: {}", entry.path, k + 1, shown.trim_end()));
                    }
                    if out.len() >= limit { return Ok(out); }
                }
            }
        }
    }
    Ok(out)
}

mod krkr_probe {
    use super::*;
    use crysirror_core::{service::AssetReader, state::ClientId};
    use crysirror_resource::{read_all, Archive, ArchiveFormat, DecodeContext, DependencyResolver};
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    pub enum Protection {
        ArchiveFilter,
        Hxv4,
        Nana { profile: String, setup_file: Option<String> },
        Cxdec { modules: Vec<String>, setup: bool },
        AdlerXor { modules: Vec<String> },
        HashFoldXor { key_bias: Option<u8>, zero_key: Option<u8> },
        Plain,
    }
    impl Protection {
        pub fn label(&self) -> &'static str {
            match self {
                Self::ArchiveFilter => "archive-authenticated XP3 filter",
                Self::Hxv4 => "HXV4",
                Self::Nana { .. } => "Nana (local dls profile)",
                Self::HashFoldXor { .. } => "checksum-authenticated folded Adler XOR",
                Self::AdlerXor { .. } => "rotating Adler XOR",
                Self::Cxdec { modules, setup: false } if modules.len() > 1 => "CXDEC (combined modules)",
                Self::Cxdec { setup: false, .. } => "CXDEC (classic module)",
                Self::Cxdec { .. } => "CXDEC",
                Self::Plain => "plain XP3",
            }
        }
        pub(super) fn authenticated(&self, opened: &Opened) -> Result<Self> {
            if matches!(self, Self::ArchiveFilter) {
                let recognized = |archive: &dyn Archive| archive.entries().iter().any(|entry| {
                    let metadata = archive.entry_metadata(entry.id);
                    metadata["adler_xor"]["family"] == "MadoCrypt" || metadata["cxdec"]["special"] == "dls:"
                });
                if !recognized(opened.archive.as_ref()) {
                    // A plain startup archive can use a separately protected foreground pack.
                    let mut found = false;
                    for name in ["fgimage.xp3", "arc/fgimage.xp3"] {
                        let Ok(reader) = opened.context.open_sibling(name) else { continue };
                        let mut ctx = opened.context.clone();
                        let parent = ctx.source_name.as_deref().and_then(|p| p.rsplit_once('/'));
                        ctx.source_name = Some(parent.map_or_else(|| name.into(), |(p, _)| format!("{p}/{name}")));
                        if crysirror_formats_arc::Xp3.open(reader, &ctx).is_ok_and(|a| recognized(a.as_ref())) {
                            found = true;
                            break;
                        }
                    }
                    ensure!(found, "no MadoCrypt or Nana evidence");
                }
                let startup = opened.find("startup.tjs").context("missing KiriKiri startup script")?;
                opened.archive.open(startup, &opened.context)?;
                return Ok(self.clone());
            }

            if matches!(self, Self::Nana { setup_file: Some(_), .. }) {
                ensure!(opened.find("__cxdec/protection.json").is_some(),
                    "Nana startup input has no matching archive bootstrap");
            }
            if let Self::Cxdec{modules,setup:true}=self {
                // The format publishes a bootstrap only for setupArchiveData
                // startup redirects. Classic CXDEC uses ordinary startup.tjs
                // and must not require a synthetic protection.json resource.
                if opened.find("__cxdec/protection.json").is_none() {
                    return Ok(Self::Cxdec{modules:modules.clone(),setup:false});
                }
            }
            if !matches!(self, Self::HashFoldXor { .. }) { return Ok(self.clone()); }
            let profile = opened.archive.entries().iter()
                .find_map(|e| opened.archive.entry_metadata(e.id).get("hash_fold_xor").cloned())
                .context("folded Adler XOR profile has no authenticated entry metadata")?;
            let bias = u8::try_from(profile["key_bias"].as_u64().context("folded Adler XOR key bias")?)?;
            let zero_key = profile["zero_key"].as_u64().map(u8::try_from).transpose()?;
            Ok(Self::HashFoldXor { key_bias: Some(bias), zero_key })
        }
        /// `kirikiri/xp3` profile parameters, as the mount script declares.
        pub fn parameters(&self, exe: &str) -> Value {
            match self {
                Self::AdlerXor { modules } => json!({"adler_xor_modules": modules}),
                Self::HashFoldXor { key_bias, zero_key } => {
                    let mut profile = serde_json::Map::new();
                    if let Some(bias) = key_bias { profile.insert("key_bias".into(), json!(bias)); }
                    if let Some(key) = zero_key { profile.insert("zero_key".into(), json!(key)); }
                    json!({"hash_fold_xor": profile})
                },
                Self::Hxv4 => {
                    json!({"hxv4_executable": exe, "hxv4_startup_target": "__bootstrap/startup.tjs",
                    "hxv4_bootstrap_profile": "__bootstrap/protection.json", "hxv4_hashed_root": "__hxv4"})
                }
                Self::Cxdec {
                    modules,
                    setup: true,
                } => json!({"cxdec_modules": modules,
                    "cxdec_bootstrap_profile": "__cxdec/protection.json"}),
                Self::Cxdec { modules, .. } => json!({"cxdec_modules": modules}),
                Self::Nana { profile, setup_file: Some(setup_file) } => json!({
                    "cxdec_nana_profile": profile, "cxdec_nana_setup_file": setup_file,
                    "cxdec_bootstrap_profile": "__cxdec/protection.json",
                }),
                Self::Nana { profile, setup_file: None } => json!({"cxdec_nana_profile": profile}),
                Self::ArchiveFilter | Self::Plain => json!({}),
            }
        }
    }

    struct File(Mutex<crate::source_path::SourceFile>);
    impl AssetReader for File {
        fn len(&self) -> crysirror_core::Result<u64> {
            let f = self
                .0
                .lock()
                .map_err(|_| crysirror_core::Error::Io("poisoned".into()))?;
            f.metadata()
                .map(|m| m.len())
                .map_err(|e| crysirror_core::Error::Io(e.to_string()))
        }
        fn read_at(&self, offset: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
            use std::io::{Read, Seek, SeekFrom};
            let mut f = self
                .0
                .lock()
                .map_err(|_| crysirror_core::Error::Io("poisoned".into()))?;
            f.seek(SeekFrom::Start(offset))
                .and_then(|_| f.read(out))
                .map_err(|e| crysirror_core::Error::Io(e.to_string()))
        }
    }
    pub(super) fn filter_modules(dir: &SourcePath, names: &[String]) -> Vec<String> {
        let mut modules = with_ext(names, "tpm").cloned().collect::<Vec<_>>();
        if let Some(plugin) = find(names, "plugin") {
            let files = listing(&dir.join(plugin)).unwrap_or_default();
            modules.extend(with_ext(&files, "tpm").map(|name| format!("{plugin}/{name}")));
        }
        modules
    }

    pub(super) fn with_archive_directory(dir: &SourcePath, names: &[String]) -> Result<Vec<String>> {
        let mut all = names.to_vec();
        if let Some(arc) = find(names, "arc") {
            let folder = dir.join(arc);
            if folder.is_dir() && folder.canonicalize()?.starts_with(dir.canonicalize()?) {
                all.extend(with_ext(&listing(&folder)?, "xp3").map(|file| format!("{arc}/{file}")));
            }
        }
        Ok(all)
    }

    pub(super) fn startup_archive(names: &[String]) -> Option<&String> {
        find(names, "data.xp3").or_else(|| find(names, "arc/data.xp3"))
    }

    /// Companion modules, confined to the game folder.
    struct Companions(SourcePath);
    impl DependencyResolver for Companions {
        fn open(&self, path: &str) -> anyhow::Result<Arc<dyn AssetReader>> {
            let file = self.0.join(path).canonicalize()?;
            ensure!(file.starts_with(self.0.canonicalize()?), "XP3 companion escapes game folder");
            Ok(Arc::new(File(Mutex::new(crate::source_path::SourceFile::open(file)?))))
        }
    }

    pub struct Opened {
        pub(super) archive: Box<dyn Archive>,
        pub(super) context: DecodeContext,
    }

    // This revision's V2Link/V2Unlink only set/clear the XP3 extraction
    // callback. The archive reader has already assumed that responsibility.
    // A matching filter inside a different plug-in does not prove that its
    // remaining entry-point behavior can be represented as registration only.
    const PRMI_FILTER_SHA256: [u8; 32] = [
        0x35, 0x9a, 0xbb, 0xe2, 0x4e, 0xfb, 0x60, 0xa7,
        0x40, 0xf4, 0xcc, 0x4b, 0xd2, 0x44, 0x7a, 0x4a,
        0xc9, 0x7a, 0xc5, 0xa3, 0x48, 0xb9, 0x5a, 0xe0,
        0x2f, 0xac, 0x84, 0x40, 0xaa, 0x01, 0xee, 0x58,
    ];

    // This companion opens its translation assets in Project by basename.
    pub(super) fn wagamama_localized_project(dir: &SourcePath) -> bool {
        const MODULE_SHA256: [u8; 32] = [
            0x25,0x83,0x70,0x74,0x3b,0x72,0x32,0x09,0x0e,0x5f,0x8e,0x7e,0x00,0x1b,0x45,0xe3,
            0xa3,0xc2,0x06,0xc4,0xb2,0xf6,0x59,0x05,0xc3,0x5a,0x11,0xf0,0xee,0x44,0x95,0x8e,
        ];
        dir.join("Project/first.ks").is_file()
            && read_bounded(dir, "WagamamaHighSpecOC.dll", 128 * 1024).is_ok_and(|bytes|
                crysirror_resource::checksum::sha256(&bytes) == MODULE_SHA256)
    }

    pub(super) fn prumai_krflash_revision(dir: &SourcePath) -> bool {
        const MODULE_SHA256: [u8; 32] = [
            0x3e, 0x43, 0x02, 0x05, 0xce, 0x45, 0x28, 0x79,
            0x1e, 0x35, 0x16, 0xf8, 0x93, 0x6c, 0x7f, 0x31,
            0xdb, 0x16, 0x25, 0xea, 0x4a, 0xec, 0x9e, 0xa1,
            0x9c, 0x0d, 0xad, 0xa1, 0xbc, 0xc9, 0xe4, 0x57,
        ];
        read_bounded(dir, "plugin/krflash.dll", 512 * 1024).is_ok_and(|bytes| {
            crysirror_resource::checksum::sha256(&bytes) == MODULE_SHA256
        })
    }

    pub(super) fn prumai_chinese_patch(dir: &SourcePath, names: &[String]) -> bool {
        const PATCH_SHA256: [u8; 32] = [
            0x06, 0x93, 0x14, 0xfd, 0xf6, 0xcf, 0x4f, 0x8a,
            0x39, 0x4e, 0x8c, 0x20, 0x67, 0x4f, 0x42, 0x13,
            0xf2, 0x4d, 0xfe, 0x6b, 0xe2, 0x48, 0xa2, 0x3e,
            0x16, 0x16, 0x2c, 0xce, 0xa8, 0x3d, 0xd3, 0xd2,
        ];
        ["patch2.xp3", "patch.xp3"].iter().find_map(|name| find(names, name))
            .is_some_and(|name| read_bounded(dir, name, 8 * 1024 * 1024).is_ok_and(|bytes| {
                crysirror_resource::checksum::sha256(&bytes) == PATCH_SHA256
            }))
    }

    fn reported_prmi_modules(metadata: &Value) -> impl Iterator<Item = &str> {
        let filter = &metadata["adler_xor"];
        filter["modules"].as_array().into_iter().flatten()
            .filter_map(Value::as_str)
            .filter(|module| filter["period"] == 31 && (
                module.eq_ignore_ascii_case("prmi.tpm")
                    || module.eq_ignore_ascii_case("plugin/prmi.tpm")))
    }

    impl Opened {
        pub(super) fn has_prmi_filter(&self, dir: &SourcePath) -> bool {
            let Some(metadata) = self.archive.entries().iter().find_map(|entry| {
                let metadata = self.archive.entry_metadata(entry.id);
                metadata["adler_xor"]["modules"].is_array().then_some(metadata)
            }) else {
                return false;
            };
            reported_prmi_modules(&metadata)
                .any(|module| read_bounded(dir, module, 64 * 1024).is_ok_and(|bytes| {
                    crysirror_resource::checksum::sha256(&bytes) == PRMI_FILTER_SHA256
                }))
        }
    }

    #[cfg(test)]
    #[test]
    fn prmi_requires_the_matching_reported_archive_companion() {
        let report = json!({"adler_xor": {"period": 31, "modules": ["Plugin/PRMI.tpm", "plugin/unrelated.tpm"]}});
        assert_eq!(reported_prmi_modules(&report).collect::<Vec<_>>(), ["Plugin/PRMI.tpm"]);
        let wrong_family = json!({"adler_xor": {"period": 17, "modules": ["prmi.tpm"]}});
        assert!(reported_prmi_modules(&wrong_family).next().is_none());
        assert!(reported_prmi_modules(&json!({})).next().is_none());
    }

    pub fn open(dir: &SourcePath, exe: &str, protection: &Protection) -> Result<Opened> {
        let paths = with_archive_directory(dir, &listing(dir)?)?;
        let data = startup_archive(&paths).context("missing XP3 startup archive")?;
        let opened = open_archive(dir, data, exe, protection)?;
        // The profile must reach the game's startup script.
        let startup = match protection {
            Protection::Hxv4 => "__bootstrap/protection.json",
            _ => "startup.tjs",
        };
        anyhow::ensure!(
            opened.find(startup).is_some(),
            "{startup} not found in data.xp3"
        );
        Ok(opened)
    }

    pub fn open_archive(
        dir: &SourcePath,
        name: &str,
        exe: &str,
        protection: &Protection,
    ) -> Result<Opened> {
        let mut context = DecodeContext::new(ClientId(1));
        context.source_name = Some(name.into());
        context.resolver = Some(Arc::new(Companions(dir.to_path_buf())));
        context.limits.max_entry_size = 256 * 1024 * 1024;
        context.limits.max_index_size = 64 * 1024 * 1024;
        context.limits.max_entries = 1_000_000;
        context
            .parameters
            .insert("kirikiri/xp3".into(), protection.parameters(exe));
        let data = names_ci(dir, name)?;
        let source = Arc::new(File(Mutex::new(crate::source_path::SourceFile::open(&data)?)));
        let archive = crysirror_formats_arc::Xp3.open(source, &context)?;
        Ok(Opened { archive, context })
    }

    fn names_ci(dir: &SourcePath, name: &str) -> Result<SourcePath> {
        let names = with_archive_directory(dir, &listing(dir)?)?;
        let path = dir.join(find(&names, name).with_context(|| format!("{name} missing"))?).canonicalize()?;
        ensure!(path.starts_with(dir.canonicalize()?), "XP3 archive escapes game folder");
        Ok(path)
    }

    impl Opened {
        fn find(&self, path: &str) -> Option<u32> {
            self.archive.resolve(path).or_else(|| {
                self.archive
                    .entries()
                    .iter()
                    .find(|e| e.path.eq_ignore_ascii_case(path))
                    .map(|e| e.id)
            })
        }
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            let id = self.find(path)?;
            read_all(
                self.archive.open(id, &self.context).ok()?.as_ref(),
                4 * 1024 * 1024,
            )
            .ok()
        }
    }

    /// `scWidth`/`scHeight` from the game's Config.tjs (source text, krkr
    /// encrypted text, or compiled TJS2 decompiled by the shared VM).
    /// `scWidth`/`scHeight` from Config.tjs in data.xp3 or, failing that, the
    /// other archives (some titles keep `main/` in its own `main.xp3`).
    pub fn canvas(
        dir: &SourcePath,
        exe: &str,
        archive: &Opened,
        protection: &Protection,
    ) -> Result<[u32; 2]> {
        match canvas_in(archive, protection) {
            Ok(c) => return Ok(c),
            Err(e) => log::warn!("canvas data.xp3: {e:#}"),
        }
        for name in with_archive_directory(dir, &listing(dir)?)?
            .iter()
            .filter(|n| n.to_ascii_lowercase().ends_with(".xp3"))
        {
            if name.eq_ignore_ascii_case("data.xp3") {
                continue;
            }
            if let Some(c) = open_archive(dir, name, exe, protection)
                .ok()
                .and_then(|other| canvas_in(&other, protection).ok())
            {
                return Ok(c);
            }
        }
        bail!("initial canvas constants not found in supported KiriKiri startup scripts")
    }

    fn canvas_in(archive: &Opened, protection: &Protection) -> Result<[u32; 2]> {
        let prefix = if matches!(protection, Protection::Hxv4) {
            "__hxv4/"
        } else {
            ""
        };
        for path in [
            "system/Config.tjs",
            "Config.tjs",
            "main/Config.tjs",
            "data/system/Config.tjs",
            "sys_source/FixNum.tjs",
            "sys_source/Init.tjs",
            "sys_source/MainWindow.tjs",
            "macro/userFix.ks",
            "macro/userMacro.ks",
            "startup.tjs",
        ] {
            let full = format!("{prefix}{path}");
            let Some(id) = archive.find(&full) else { continue };
            let bytes = match archive.archive.open(id, &archive.context)
                .map_err(anyhow::Error::from)
                .and_then(|r| read_all(r.as_ref(), 4 * 1024 * 1024)
                    .map_err(anyhow::Error::from))
            {
                Ok(b) => b,
                Err(e) => {
                    log::warn!("canvas: {full} read failed: {e:#}");
                    continue;
                }
            };
            log::warn!("canvas: {full} read ok, {} bytes", bytes.len());
            let text = if bytes.starts_with(b"TJS2") {
                let file = crysirror_tjs2::bytecode::BytecodeFile::parse(&bytes)?;
                let out = crysirror_tjs2::decompile::decompile(&file, &Default::default())?;
                out.sources
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                crysirror_resource::text_stream::decode_auto(&bytes, 4 * 1024 * 1024)?
            };
            if std::env::var_os("CRYSIRROR_DETECT_TRACE").is_some() {
                for l in text
                    .lines()
                    .filter(|l| {let lower=l.to_ascii_lowercase();lower.contains("width") || lower.contains("height") || lower.contains("size")})
                {
                    eprintln!("[detect] {path}: {}", l.trim());
                }
            }
            for (width,height) in [("scWidth","scHeight"),("nWND_WIDTH","nWND_HEIGHT")] {
                if let Some(canvas)=canvas_assignments(&text,width,height) {
                    return Ok(canvas);
                }
            }
        }
        bail!("initial canvas constants scWidth/scHeight or nWND_WIDTH/nWND_HEIGHT not found")
    }

    fn canvas_assignments(text:&str,width:&str,height:&str)->Option<[u32;2]> {
        let (mut w,mut h)=(None,None);
        let mut pairs=Vec::new();
        for line in text.lines() {
            if let Some(value)=assignment(line,width){w=Some(value);}
            if let Some(value)=assignment(line,height){h=Some(value);}
            if let (Some(x),Some(y))=(w,h) {
                pairs.push([x,y]);w=None;h=None;
            }
        }
        // Keep width/height from the same declaration pair. Independently
        // taking maxima invents1280x768 for1280x720 vs1024x768 branches.
        pairs.into_iter().max_by_key(|[w,h]|(u64::from(*w)*u64::from(*h),*w,*h))
    }

    /// The largest `name = <integer>` assignment outside line comments. A
    /// Config.tjs may choose between sizes at run time (`if (FullHDMode)`);
    /// the largest declared size is the canvas the window scales from.
    fn assignment(text: &str, name: &str) -> Option<u32> {
        text.lines()
            .map(|l| l.split("//").next().unwrap_or(""))
            .filter_map(|l| {
                let at = l.find(name)?;
                let rest = l[at + name.len()..]
                    .trim_start()
                    .strip_prefix('=')?
                    .trim_start();
                let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
                digits.parse().ok()
            })
            .filter(|v| (64..=8192).contains(v))
            .max()
    }

    pub fn plan(
        names: &[String],
        name: &str,
        exe: &str,
        protection: Protection,
        canvas: [u32; 2],
    ) -> Result<Plan> {
        // Ordinary player launches select the game's own production path.
        // Without this explicit native option, some packed titles compile
        // DEBUG=1 and lazily open Win32-only developer consoles during play.
        let mut config = json!({"canvas": canvas, "executable": exe,
            "arguments":{"-debugwin":"no"}});
        match &protection {
            Protection::Hxv4 => {
                config["startup"] = "__bootstrap/startup.tjs".into();
                config["bootstrap_profile"] = "__bootstrap/protection.json".into();
                config.as_object_mut().unwrap().remove("executable");
            }
            Protection::Cxdec { setup: true, .. } | Protection::Nana { setup_file: Some(_), .. } => {
                config["startup"] = "startup.tjs".into();
                config["bootstrap_profile"] = "__cxdec/protection.json".into();
            }
            _ => config["startup"] = "startup.tjs".into(),
        }
        let profile = json!({"limits": {"max_entry_size": 268435456u64, "max_index_size": 67108864, "max_entries": 1000000},
            "parameters": {"kirikiri/xp3": protection.parameters(exe)}});
        let data = startup_archive(names)
            .cloned()
            .unwrap_or_else(|| "data.xp3".into());
        let mut companions = with_ext(names, "xp3").filter(|n| **n != data).peekable();
        let mut profiles = std::collections::BTreeMap::new();
        let companion_profile = if matches!(protection, Protection::Hxv4) && companions.peek().is_some() {
            let mut companion = profile.clone();
            companion["parameters"]["kirikiri/xp3"] = json!({
                "hxv4_executable": exe, "hxv4_hashed_root": "__hxv4",
            });
            profiles.insert(HXV4_COMPANION_PROFILE.into(), companion);
            HXV4_COMPANION_PROFILE
        } else {
            "game"
        };
        profiles.insert("game".into(), profile);
        let mut mounts = vec![ArchiveMount {
            source: data.clone(), target: String::new(), fallback: false,
            options: json!({"format":"kirikiri/xp3","profile":"game"}),
        }];
        let mut points = std::collections::BTreeSet::new();
        for source in companions {
            ensure!(mounts.len() < crysirror_runtime::vfs::MAX_PROVIDER_MOUNTS, "KiriKiri archive mount limit");
            let stem = source[..source.len() - 4].to_ascii_lowercase();
            ensure!(stem != "data" && points.insert(stem.clone()), "ambiguous KiriKiri archive: {source}");
            mounts.push(ArchiveMount {
                source: source.clone(), target: format!("__xp3/{stem}"), fallback: false,
                options: json!({"format":"kirikiri/xp3","profile":companion_profile}),
            });
        }
        Ok(Plan {
            engine: "KiriKiri",
            project: project(name, canvas, "krkr", config),
            evidence: Vec::new(),
            profiles,
            mounts,
        })
    }
}

/// Symlinks must resolve inside the selected game's capability root.
fn metadata_file(dir: &SourcePath, path: &str) -> Result<crate::source_path::SourceFile> {
    let full = dir.join(path).canonicalize()?;
    let root = dir.canonicalize()?;
    ensure!(
        full.starts_with(root),
        "launch metadata escapes game folder: {path}"
    );
    Ok(crate::source_path::SourceFile::open(full)?)
}

fn read_bounded(dir: &SourcePath, path: &str, limit: usize) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    metadata_file(dir, path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= limit,
        "launch metadata exceeds {limit} bytes: {path}"
    );
    Ok(bytes)
}

fn nscripter(dir: &SourcePath, names: &[String], name: &str) -> Result<Plan> {
    let script = ["0.txt", "00.txt", "nscript.dat", "pscript.dat"]
        .into_iter()
        .find_map(|s| find(names, s))
        .context("NScripter native script missing")?;
    let mut bytes = read_bounded(dir, script, 16 * 1024 * 1024)?;
    if script.eq_ignore_ascii_case("nscript.dat") || script.eq_ignore_ascii_case("pscript.dat") {
        crysirror_resource::transforms::xor_cycle_in_place(&mut bytes, &[0x84], 0);
    }
    let detector = crysirror_resource::sniff::FileDetector::new()?;
    if let Some(identity) = detector.identify_bytes(&bytes)? {
        let mime = &identity.mime_type;
        ensure!(
            !mime.starts_with("image/")
                && !mime.starts_with("audio/")
                && !mime.starts_with("video/")
                && !matches!(
                    mime.as_str(),
                    "application/zip"
                        | "application/x-7z-compressed"
                        | "application/x-rar"
                        | "application/x-dosexec"
                        | "application/x-executable"
                ),
            "NScripter source {script} contains {mime}, not a supported native script"
        );
    }
    let canvas = nscript_canvas(&bytes)?;
    let mut project = project(
        name,
        canvas,
        "nscripter",
        json!({
            "script":script,"font":"default","encoding":if script.eq_ignore_ascii_case("pscript.dat") {"utf8"} else {"sjis"}, "canvas":canvas,
        }),
    );
    if let Some(font) = find(names, "default.ttf").or_else(|| find(names, "default.otf")) {
        project["fonts"] = json!({"default":font});
    }
    let mut archives: Vec<(u32, String)> = names
        .iter()
        .filter_map(|n| {
            let lower = n.to_ascii_lowercase();
            let stem = lower.strip_prefix("arc")?.strip_suffix(".nsa")?;
            let rank = if stem.is_empty() {
                0
            } else {
                stem.parse::<u32>().ok()?
            };
            Some((rank, n.clone()))
        })
        .collect();
    archives.sort();
    let mut sources: Vec<String> = find(names, "arc.sar").cloned().into_iter().collect();
    sources.extend(archives.into_iter().map(|(_, n)| n));
    ensure!(sources.len() <= 64, "NScripter archive mount limit");
    let mounts: Vec<ArchiveMount> = sources
        .into_iter()
        .map(|source| {
            let format = if source.to_ascii_lowercase().ends_with(".sar") {
                "nscripter/sar"
            } else {
                "nscripter/nsa"
            };
            ArchiveMount {
                fallback:false,
                target: format!("__nscript/{source}"),
                source,
                options: json!({"format":format}),
            }
        })
        .collect();
    project["clients"][0]["config"]["archives"] =
        json!(mounts.iter().rev().map(|m| &m.target).collect::<Vec<_>>());
    Ok(Plan {
        engine: "NScripter",
        project,
        evidence: Vec::new(),
        profiles: Default::default(),
        mounts,
    })
}

/// Native ONS header convention: the first semicolon configuration line,
/// with optional '$', selects logical resolution (ScriptHandler.cpp 1175+).
fn nscript_canvas(bytes: &[u8]) -> Result<[u32; 2]> {
    let prefix = &bytes[..bytes.len().min(65536)];
    let Some(start) = prefix.iter().position(|b| *b == b';') else {
        return Ok([640, 480]);
    };
    let line = prefix[start + 1..]
        .split(|b| *b == b'\n' || *b == b'\r')
        .next()
        .unwrap_or_default();
    let text = String::from_utf8_lossy(line);
    let mut rest = text.trim_start().trim_start_matches('$');
    let mut canvas = [640, 480];
    fn number(rest: &mut &str) -> Option<u32> {
        *rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        let len = rest.bytes().take_while(u8::is_ascii_digit).count();
        if len == 0 {
            return None;
        }
        let value = rest[..len].parse().unwrap_or(u32::MAX);
        *rest = &rest[len..];
        Some(value)
    }
    while !rest.is_empty() {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        if let Some(mode) = rest.strip_prefix("mode") {
            let (size, consumed) = if mode.starts_with("800") {
                ([800, 600], 3)
            } else if mode.starts_with("400") {
                ([400, 300], 3)
            } else if mode.starts_with("320") {
                ([320, 240], 3)
            } else if mode.starts_with("w720") {
                ([1280, 720], 4)
            } else {
                bail!("unsupported NScripter screen declaration: {rest}")
            };
            canvas = size;
            rest = &mode[consumed..];
        } else if rest.starts_with(['s', 'S']) {
            let mut size = &rest[1..];
            let Some(w) = number(&mut size) else { break };
            let h = number(&mut size).context("NScripter header height missing")?;
            canvas = [w, h];
            rest = size;
        } else if let Some(value) = rest.strip_prefix("value") {
            rest = value;
            if number(&mut rest).is_none() {
                break;
            }
        } else if rest.starts_with(['v', 'V', 'g', 'G', 'l', 'L']) {
            rest = &rest[1..];
            if number(&mut rest).is_none() {
                break;
            }
        } else {
            // Ordinary comments end configuration parsing, as in ONS. A
            // later word such as "mode800" is not another directive.
            break;
        }
    }
    ensure!(
        canvas.iter().all(|n| (1..=8192).contains(n)),
        "NScripter canvas limit"
    );
    Ok(canvas)
}

fn rfvp(dir: &SourcePath, names: &[String], name: &str) -> Result<Plan> {
    let scripts: Vec<_> = with_ext(names, "hcb").collect();
    ensure!(
        scripts.len() == 1,
        "RFVP HCB selection is ambiguous ({} files)",
        scripts.len()
    );
    let bytes = read_bounded(dir, scripts[0], 64 * 1024 * 1024)?;
    let parser = crysirror_rfvp_vm::script::parser::Parser::from_bytes(
        bytes,
        crysirror_rfvp_vm::script::parser::Nls::ShiftJIS,
    )?;
    ensure!(
        parser.get_game_mode() <= 15,
        "unknown RFVP screen mode {}",
        parser.get_game_mode()
    );
    let (w, h) = parser.get_screen_size();
    let fonts = listing(&dir.join("font")).unwrap_or_default();
    let font = find(names, "default.ttf")
        .cloned()
        .or_else(|| find(&fonts, "default.ttf").map(|f| format!("font/{f}")))
        .or_else(|| with_ext(&fonts, "ttf").next().map(|f| format!("font/{f}")))
        .context("RFVP requires a game-supplied font (default.ttf or font/*.ttf)")?;
    Ok(Plan {
        engine: "RFVP",
        project: project(name, [w, h], "rfvp", json!({"default_font":font,"screen":[w,h]})),
        evidence: Vec::new(),
        profiles: Default::default(),
        mounts: vec![],
    })
}

/// A localized release ships independent scene/configuration pairs. An explicit
/// member selects its language. Ordinary Scene.pck installations keep priority.
fn siglus_pair<'a>(names: &'a [String], entry: Option<&str>) -> Result<Option<(&'a str, &'a str)>> {
    use scene_patches::LOCALIZED_PAIRS as PAIRS;
    let selected = PAIRS.iter().find(|(scene, game)| {
        entry.is_some_and(|f| f.eq_ignore_ascii_case(scene) || f.eq_ignore_ascii_case(game))
    });
    if selected.is_none() && find(names, scene_patches::BASE).is_some() {
        return Ok(None);
    }
    let mut incomplete = false;
    for (scene, game) in PAIRS {
        if selected.is_some_and(|pair| *pair != (scene, game)) {
            continue;
        }
        let pack = scene_patches::lookup(names, scene)?;
        let config = scene_patches::lookup(names, game)?;
        if let (Some(pack), Some(config)) = (pack, config) {
            return Ok(Some((pack, config)));
        }
        ensure!(selected.is_none(), "Siglus needs both {scene} and {game}");
        incomplete |= pack.is_some();
    }
    ensure!(!incomplete, "Siglus localized Scene pack needs a matching Gameexe of the same language");
    Ok(None)
}

fn siglus(
    dir: &SourcePath, names: &[String], name: &str, folder: &str, files: &[String],
) -> Result<Plan> {
    let selected = if find(files, scene_patches::BASE).is_some() {
        scene_patches::BASE
    } else {
        scene_patches::PATCH
    };
    let packs = scene_patches::load(
        Path::new(selected),
        |path| {
            let leaf = path.to_str().context("Siglus scene name")?;
            Ok(scene_patches::lookup(files, leaf)?.map(PathBuf::from))
        },
        |file| {
            let full = dir.join(folder).join(file).canonicalize()?;
            ensure!(full.starts_with(dir.canonicalize()?), "Siglus scene pack escapes root");
            Ok(crate::source_path::SourceFile::open(full)?)
        },
    )?;
    let file = packs.base.to_str().context("Siglus scene name")?;
    let scene = if folder.is_empty() { file.to_owned() } else { format!("{folder}/{file}") };
    let gameexe = find(names, "Gameexe.dat")
        .or_else(|| find(names, "Gameexe.ini"))
        .context("Siglus Gameexe.dat/ini missing")?;
    siglus_plan(dir, names, name, scene, gameexe, false)
}

fn siglus_plan(
    dir: &SourcePath, names: &[String], name: &str, scene: String, gameexe: &str, localized: bool,
) -> Result<Plan> {
    use crysirror_siglus_integrated::{
        gameexe::{decode_gameexe_dat_bytes, GameexeConfig},
        decode_material, key_toml,
    };
    let key = find(names, "key.toml").or_else(|| find(names, ".crysirror-validation-key.toml"));
    let materials = if let Some(path) = key {
        let bytes = read_bounded(dir, path, 64 * 1024)?;
        key_toml::parse_key_toml(std::str::from_utf8(&bytes)?)?
    } else {
        key_toml::KeyTomlConfig::default()
    };
    let bytes = read_bounded(dir, gameexe, 16 * 1024 * 1024)?;
    let materials = if localized {
        scene_patches::validate_localized(metadata_file(dir, &scene)?, &bytes, materials.exe_key16.is_some())
            .map_err(|err| anyhow::anyhow!("{gameexe} / {scene}: {err:#}"))?;
        materials
    } else {
        let scene_bytes = read_bounded(dir, &scene, scene_patches::MAX_BYTES)?;
        decode_material::resolve(&bytes, &scene_bytes, materials)
            .context("Siglus automatic Gameexe/Scene decode material")?
    };
    let options = decode_material::game_options(&materials);
    let (text, _) = decode_gameexe_dat_bytes(&bytes, &options)
        .with_context(|| format!("Siglus cannot read {gameexe} for {scene} with the supplied configuration"))?;
    let ini = GameexeConfig::from_text(&text);
    let size = ini
        .get_entry("SCREEN_SIZE")
        .context("Siglus SCREEN_SIZE missing")?;
    let canvas: [u32; 2] = [
        size.item_unquoted(0)
            .context("SCREEN_SIZE width")?
            .parse()?,
        size.item_unquoted(1)
            .context("SCREEN_SIZE height")?
            .parse()?,
    ];
    ensure!(
        canvas.iter().all(|n| (1..=8192).contains(n)),
        "Siglus screen size limit"
    );
    let mut config = json!({"scene":scene,"gameexe":gameexe});
    if let Some(key) = key {
        config["key_file"] = key.clone().into();
    }
    Ok(Plan {
        engine: "Siglus",
        project: project(name, canvas, "siglus", config),
        evidence: Vec::new(),
        profiles: Default::default(),
        // The integrated runtime opens its original voice packs through the
        // scoped native root. Shared archive mounts belong to the extraction
        // path; adding one per pack here duplicates that work and prevents
        // games with more packs than MAX_PROVIDER_MOUNTS from launching.
        mounts: Vec::new(),
    })
}

/// A system font for engines that need one (the game's own embedded fonts
/// are loaded by the game itself).
pub fn system_font() -> Option<PathBuf> {
    system_font_for_locale(None)
}

/// Pick a suitable host fallback for a detected text locale.
pub fn system_font_for_locale(locale: Option<&str>) -> Option<PathBuf> {
    let simplified_chinese = locale.is_some_and(|value| {
        value.eq_ignore_ascii_case("zh-CN") || value.eq_ignore_ascii_case("zh-Hans")
    });
    let traditional_chinese = locale.is_some_and(|value| {
        value.eq_ignore_ascii_case("zh-TW") || value.eq_ignore_ascii_case("zh-Hant")
    });
    let preferred: &[&str] = if traditional_chinese && cfg!(target_os = "windows") {
        &[
            r"C:\Windows\Fonts\msjh.ttc",
            r"C:\Windows\Fonts\mingliu.ttc",
        ]
    } else if traditional_chinese && cfg!(target_os = "macos") {
        &["/System/Library/Fonts/Hiragino Sans GB.ttc"]
    } else if simplified_chinese && cfg!(target_os = "windows") {
        &[
            "C:\\Windows\\Fonts\\NotoSansSC-VF.ttf",
            "C:\\Windows\\Fonts\\msyh.ttc",
            "C:\\Windows\\Fonts\\simsun.ttc",
        ]
    } else if simplified_chinese && cfg!(target_os = "macos") {
        &["/System/Library/Fonts/Hiragino Sans GB.ttc"]
    } else {
        &[]
    };
    let candidates: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
        ]
    } else if cfg!(target_os = "ios") {
        &["/System/Library/Fonts/LanguageSupport/PingFang.ttc",
          "/System/Library/Fonts/Core/PingFang.ttc"]
    } else if cfg!(target_os = "android") {
        &["/system/fonts/NotoSansCJK-Regular.ttc", "/system/fonts/Roboto-Regular.ttf"]
    } else if cfg!(target_os = "windows") {
        &[
            "C:\\Windows\\Fonts\\msgothic.ttc",
            "C:\\Windows\\Fonts\\YuGothR.ttc",
            "C:\\Windows\\Fonts\\meiryo.ttc",
        ]
    } else {
        &[
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        ]
    };
    preferred.iter().chain(candidates).map(PathBuf::from).find(|p| p.is_file())
}

#[cfg(test)]
#[path = "detect/krkr_overlay_tests.rs"]
mod krkr_overlay_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn kari_launcher_recovers_language_without_changing_a_direct_runtime_launch() {
        let temp = tempfile::tempdir().unwrap();
        let dir = super::SourcePath::local(temp.path());
        let names = ["karigurashi.exe", "kari.exe", "steam_api.dll"].map(String::from);
        let launcher = temp.path().join(&names[0]);
        std::fs::write(temp.path().join(&names[1]), b"MZruntime").unwrap();
        std::fs::write(&launcher, b"MZunrelated").unwrap();
        assert!(super::krkr_entry(&dir, &names, Some("karigurashi.exe")).unwrap().language.is_none());

        let mut wrapper = b"MZ".to_vec();
        wrapper.extend("kari.exe\" -datapath=$(exepath)\\savedata_chs -langid=chs\0".encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(launcher, wrapper).unwrap();
        for selected in [None, Some("KARIGURASHI.EXE")] {
            let entry = super::krkr_entry(&dir, &names, selected).unwrap();
            assert_eq!(entry.executable, "kari.exe");
            assert_eq!(entry.language, Some("chs"));
            assert!(entry.offline_steam_app_id.is_none());
        }
        let provider = temp.path().join(&names[2]);
        let exports = b"MZSteamAPI_Init\0SteamAPI_RestartAppIfNecessary\0";
        std::fs::write(&provider, exports).unwrap();
        assert!(super::krkr_entry(&dir, &names, None).unwrap().offline_steam_app_id.is_none());
        let mut local = exports.to_vec();
        local.extend(b"gbe_fork\0steam_settings\0");
        std::fs::write(provider, local).unwrap();
        for selected in [None, Some("karigurashi.exe")] {
            assert_eq!(super::krkr_entry(&dir, &names, selected).unwrap().offline_steam_app_id,
                Some(4204940));
        }
        let direct = super::krkr_entry(&dir, &names, Some("kari.exe")).unwrap();
        assert_eq!(direct.executable, "kari.exe");
        assert!(direct.language.is_none());
        assert!(direct.offline_steam_app_id.is_none());
    }

    #[test]
    fn explicit_krkr_entry_uses_its_manifest_only_for_the_launcher() {
        let temp = tempfile::tempdir().unwrap();
        let dir = super::SourcePath::local(temp.path());
        let names = ["play.exe", "runtime.exe", "another.exe", "KrkrPatch.json"].map(String::from);
        let mut stub = b"MZ".to_vec();
        stub.extend("KrkrPatch.json".encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(temp.path().join("play.exe"), stub).unwrap();
        std::fs::write(temp.path().join("runtime.exe"), b"MZruntime").unwrap();
        std::fs::write(temp.path().join("another.exe"), b"MZanother").unwrap();
        let manifest = temp.path().join("KrkrPatch.json");
        std::fs::write(&manifest, r#"{"gameExecutableFile":"runtime.exe"}"#).unwrap();
        assert_eq!(super::krkr_entry(&dir, &names, Some("play.exe")).unwrap().executable, "runtime.exe");
        assert_eq!(super::krkr_entry(&dir, &names, Some("another.exe")).unwrap().executable, "another.exe");
        std::fs::write(&manifest, r#"{"gameExecutableFile":"../other.exe"}"#).unwrap();
        assert!(super::krkr_entry(&dir, &names, Some("play.exe")).is_err());
    }
    use super::*;

    #[test]
    fn reallive_voice_archives_use_shared_mounts_without_extraction() {
        let dir=tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("KOE")).unwrap();
        for file in ["KOE/z0629.nwk", "KOE/z0751.ovk", "z0001.koe"] {
            std::fs::write(dir.path().join(file), []).unwrap();
        }
        let mounts=reallive_voice_mounts(&SourcePath::local(dir.path()), b"#FOLDNAME.KOE=\"koe\"\n").unwrap();
        assert_eq!(mounts.len(),3);
        assert_eq!(mounts[0].source,"KOE/z0629.nwk");
        assert_eq!(mounts[0].target,mounts[0].source);
        assert_eq!(mounts[0].options["format"],"real-live/nwk");
        assert_eq!(mounts[1].options["format"],"real-live/ovk");
        assert_eq!(mounts[2].options["format"],"real-live/koepac");
        #[cfg(unix)] {
            let outside=tempfile::tempdir().unwrap();
            std::fs::write(outside.path().join("z0002.nwk"), []).unwrap();
            std::os::unix::fs::symlink(outside.path().join("z0002.nwk"),dir.path().join("KOE/z0002.nwk")).unwrap();
            assert!(reallive_voice_mounts(&SourcePath::local(dir.path()), b"").unwrap_err().to_string().contains("escapes"));
        }
    }

    fn cat_startup_fixture(root:&Path) {
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(root.join("config/startup.xml"),b"<document><SCREEN><width>640</width><height>360</height><v_width>1280</v_width><v_height>720</v_height></SCREEN><SCRIPT><start>kcs.int/main.kcs</start></SCRIPT><ETC><heap>4096</heap></ETC></document>").unwrap();
        std::fs::write(root.join("kcs.int"),b"KIF\0\0\0\0\0").unwrap();
        std::fs::write(root.join("cs2.exe"),b"MZ").unwrap();
    }

    #[test]
    fn system4_detection_builds_original_nested_ini_plan_without_unpacking() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("GAMEDATA");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("System40.ini"), b"CodeName=\"Game.ain\" GameName=\"Example\" ViewWidth=800 ViewHeight=600").unwrap();
        std::fs::write(root.join("Game.ain"), b"AI2\0").unwrap();
        std::fs::write(root.join("GameGA.ald"), []).unwrap();
        std::fs::write(root.join("GameGB.ald"), []).unwrap();
        {
            let plan = detect(dir.path()).unwrap();
            assert_eq!(plan.engine, "System4");
            assert_eq!(plan.project["clients"][0]["adapter"], "system4");
            assert_eq!(plan.project["clients"][0]["asset_prefix"], "GAMEDATA");
            assert_eq!(plan.project["clients"][0]["config"]["program"], "Game.ain");
            assert_eq!(plan.mounts.len(), 2);
            assert!(plan.mounts.iter().all(|m| m.options["format"] == "alice-soft/ald"));
            let typed: crysirror_runtime::Project = serde_json::from_value(plan.project.clone()).unwrap();
            assert!(typed.clients[0].program.is_empty());
            assert_eq!(detect(&root).unwrap().project["clients"][0]["config"]["ini"], "System40.ini");
        }
    }

    #[test]
    fn catsystem2_detection_selects_original_nested_capability_and_startup() {
        let dir=tempfile::tempdir().unwrap();
        cat_startup_fixture(&dir.path().join("data"));
        std::fs::write(dir.path().join("installer.exe"),vec![0;1024]).unwrap();
        {
            let p=detect(dir.path()).unwrap();
            assert_eq!(p.engine,"CatSystem2");
            assert_eq!(p.project["canvas"],json!([1280,720]));
            assert_eq!(p.project["clients"][0]["asset_prefix"],"data");
            let config=&p.project["clients"][0]["config"];
            assert_eq!(config["script"],"kcs.int/main.kcs");
            assert_eq!(config["heap_bytes"],4096);
            assert_eq!(config["executable"],"cs2.exe");
            assert_eq!(p.mounts[0].source,"kcs.int");
            assert_eq!(p.mounts[0].target,"kcs.int");
            assert!(p.evidence.iter().all(|e|e.path.starts_with("data/")));
            let direct=detect(&dir.path().join("data")).unwrap();
            assert!(direct.project["clients"][0].get("asset_prefix").is_none());
        }
    }

    #[test]
    #[cfg(unix)]
    fn catsystem2_evidence_cannot_escape_its_selected_client_root() {
        let dir=tempfile::tempdir().unwrap();
        cat_startup_fixture(&dir.path().join("data"));
        std::fs::remove_file(dir.path().join("data/cs2.exe")).unwrap();
        std::fs::write(dir.path().join("outside-client.exe"),b"MZ").unwrap();
        std::os::unix::fs::symlink("../outside-client.exe",dir.path().join("data/cs2.exe")).unwrap();
        assert!(detect(dir.path()).unwrap_err().to_string().contains("escapes client capability root"));
    }

    fn install_circus_start(root: &Path, version: u16, suffix: u8) {
        let scripts = root.join("Advdata/MES");
        std::fs::create_dir_all(&scripts).unwrap();
        let mut bytes = Vec::new();
        bytes.extend(2u32.to_le_bytes());
        bytes.extend(3u32.to_le_bytes());
        bytes.extend([0; 8]);
        bytes.extend(version.to_le_bytes());
        bytes.extend([suffix, 0, 0, 0]);
        std::fs::write(scripts.join("start.mes"), bytes).unwrap();
    }

    #[test]
    fn circus_detected_mes_profiles_create_a_runtime() -> anyhow::Result<()> {
        for (version, abi, canvas) in [
            (0xabb6, None, [1280, 720]),
            (0xa09f, Some("dc3wy-a09f"), [1024, 576]),
            (0x8a71, Some("dc3-8a71"), [1024, 576]),
            (0xaab6, Some("dc4-aab6"), [1280, 720]),
            (0xa6b9, Some("adv32-a6b9"), [1280, 720]),
            (0x9f9a, Some("adv32-a9f9a"), [1280, 720]),
            (0x9e97, Some("adv32-9e97"), [1280, 720]),
        ] {
            let game = tempfile::tempdir()?;
            let saves = tempfile::tempdir()?;
            install_circus_start(game.path(), version, 0);
            let plan = detect(game.path())?;
            assert_eq!(plan.engine, "circus");
            assert_eq!(plan.project["canvas"], json!(canvas));
            let mut config = json!({"script":"start","font":"default"});
            if let Some(abi) = abi {
                config["abi"] = json!(abi);
            }
            if matches!(version, 0xa09f | 0x8a71) {
                config["installation_policy"] = json!("mounted-resources");
            }
            assert_eq!(plan.project["clients"][0]["config"], config);
            crysirror_runtime::Runtime::with_asset_root(
                serde_json::from_value(plan.project)?,
                game.path(),
                saves.path(),
                crate::core::adapter_registry()?,
            ).with_context(|| format!("creating Circus VM for MES {version:#06x}"))?;
        }
        Ok(())
    }

    #[test]
    fn circus_rejects_unknown_versions_and_invalid_signatures() {
        let game = tempfile::tempdir().unwrap();
        install_circus_start(game.path(), 0xffff, 0);
        let error = detect(game.path()).unwrap_err().to_string();
        assert!(error.contains("recognized Circus MES ABI 0xffff"), "{error}");
        install_circus_start(game.path(), 0xabb6, 1);
        let error = detect(game.path()).unwrap_err().to_string();
        assert!(error.contains("no supported game engine"), "{error}");
    }

    #[test]
    fn native_header_and_unicode_paths_are_bounded() {
        assert_eq!(
            nscript_canvas(b";$mode800,value200\n*define\n").unwrap(),
            [800, 600]
        );
        assert_eq!(
            nscript_canvas(b";$S1920,1080\n*define\n").unwrap(),
            [1920, 1080]
        );
        assert_eq!(
            nscript_canvas(b"; generated script\n*define\n").unwrap(),
            [640, 480]
        );
        assert!(nscript_canvas(b";$s99999,480\n").is_err());
        assert!(nscript_canvas(b";$mode_unknown\n").is_err());
        assert!(nscript_canvas(b";$s9999999999999999999999,480\n").is_err());
        assert_eq!(
            nscript_canvas(b"; description mentions mode800\n").unwrap(),
            [640, 480]
        );
        let names = vec!["日本語".into(), "ゲーム.EXE".into(), "テスト.xp3".into()];
        assert_eq!(with_ext(&names, "exe").count(), 1);
        assert_eq!(with_ext(&names, "xp3").count(), 1);
    }

    #[test]
    fn swf_entries_and_unclaimed_folders_play_the_movie() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("intro.swf"), b"FWS\x0a....").unwrap();
        std::fs::write(dir.path().join("main.swf"), b"CWS\x0a................").unwrap();
        std::fs::write(dir.path().join("fake.swf"), b"not a movie at all, but larger").unwrap();
        let plan = detect(dir.path()).unwrap();
        assert_eq!(plan.engine, "Flash");
        assert_eq!(plan.project["clients"][0]["config"], json!({"movie":"main.swf"}));
        let source = SourcePath::local(dir.path());
        let plan = detect_source_with_entry(&source, Some("intro.swf")).unwrap();
        assert_eq!(plan.project["clients"][0]["config"], json!({"movie":"intro.swf"}));
        assert_eq!(plan.project["name"], "intro");
        assert!(detect_source_with_entry(&source, Some("fake.swf")).is_err());
    }

    #[test]
    fn cocos2d_lua_projects_select_entry_frame_and_release() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::create_dir_all(p.join("runtime/win32")).unwrap();
        std::fs::write(p.join("config.json"), br#"{"init_cfg":{"isLandscape":false,"name":"Plane","width":480,"height":800,"entry":"src/main.lua"}}"#).unwrap();
        std::fs::write(p.join("src/main.lua"), b"local d = cc.Director:getInstance()\n").unwrap();
        std::fs::write(p.join("runtime/win32/Cocos2d.lua"), b"cc = cc or {}\n").unwrap();
        std::fs::write(p.join("runtime/win32/Runtime.exe"), b"MZ....Acocos2d-x 3.2\0....").unwrap();
        let plan = detect(p).unwrap();
        assert_eq!(plan.engine, "cocos2d-x");
        assert_eq!(plan.project["canvas"], json!([480, 800]));
        let c = &plan.project["clients"][0]["config"];
        assert_eq!((c["version"].as_str(), c["entry"].as_str(), c["root"].as_str()), (Some("3.2"), Some("src/main.lua"), Some("")));
        assert_eq!(c["search_paths"], json!(["runtime/win32"]));

        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::create_dir_all(p.join("Resources")).unwrap();
        std::fs::write(p.join("Resources/Main.lua"), b"local s = CCScene:create()\nCCDirector:sharedDirector():runWithScene(s)\n").unwrap();
        let plan = detect(p).unwrap();
        let c = &plan.project["clients"][0]["config"];
        assert_eq!((c["version"].as_str(), c["entry"].as_str(), c["root"].as_str()), (Some("2.2.6"), Some("Main.lua"), Some("Resources")));
    }

    /// A one-member stored zip.
    fn stored_zip(name: &str, body: &[u8]) -> Vec<u8> {
        let mut z = Vec::new();
        let header = |sig: u32, z: &mut Vec<u8>| z.extend(sig.to_le_bytes());
        header(0x0403_4b50, &mut z);
        z.extend([20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        z.extend((body.len() as u32).to_le_bytes());
        z.extend((body.len() as u32).to_le_bytes());
        z.extend((name.len() as u16).to_le_bytes());
        z.extend([0, 0]);
        z.extend(name.as_bytes());
        z.extend(body);
        let cd = z.len() as u32;
        header(0x0201_4b50, &mut z);
        z.extend([20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        z.extend((body.len() as u32).to_le_bytes());
        z.extend((body.len() as u32).to_le_bytes());
        z.extend((name.len() as u16).to_le_bytes());
        z.extend([0; 12]);
        z.extend(0u32.to_le_bytes());
        z.extend(name.as_bytes());
        let cd_len = z.len() as u32 - cd;
        header(0x0605_4b50, &mut z);
        z.extend([0, 0, 0, 0, 1, 0, 1, 0]);
        z.extend(cd_len.to_le_bytes());
        z.extend(cd.to_le_bytes());
        z.extend([0, 0]);
        z
    }

    #[test]
    fn quick_cocos2d_x_2_projects_use_the_fork_profile_and_frame() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::create_dir_all(p.join("scripts")).unwrap();
        std::fs::create_dir_all(p.join("res")).unwrap();
        std::fs::write(p.join("scripts/main.lua"), b"CCLuaLoadChunksFromZIP(\"res/framework_precompiled.zip\")\nrequire(\"framework.init\")\n").unwrap();
        std::fs::write(p.join("scripts/config.lua"), b"CONFIG_SCREEN_WIDTH  = 640\nCONFIG_SCREEN_HEIGHT = 960\nCONFIG_SCREEN_ORIENTATION = \"portrait\"\n").unwrap();
        std::fs::write(p.join("res/framework_precompiled.zip"), stored_zip("framework.init", b"\x1bLJ\x01\x02....\x0aVERSION\x0a2.2.0....")).unwrap();
        let plan = detect(p).unwrap();
        assert_eq!(plan.project["canvas"], json!([640, 960]));
        let c = &plan.project["clients"][0]["config"];
        assert_eq!((c["binding"].as_str(), c["version"].as_str(), c["entry"].as_str()), (Some("quick"), Some("2.2.1"), Some("scripts/main.lua")));
        assert_eq!(c["script_paths"], json!(["scripts"]));
        assert_eq!(plan.profiles["cocos2d"]["profile"], json!("2.2.1-rc"));
    }

    #[test]
    fn nscripter_plan_mounts_original_archives_and_keeps_native_precedence() {
        let dir = tempfile::tempdir().unwrap();
        let mut script = b";$mode800\n*define\ngame\n*start\nend\n".to_vec();
        crysirror_resource::transforms::xor_cycle_in_place(&mut script, &[0x84], 0);
        std::fs::write(dir.path().join("nscript.dat"), script).unwrap();
        for n in ["arc.sar", "arc.nsa", "arc1.nsa", "arc10.nsa", "default.ttf"] {
            std::fs::write(dir.path().join(n), []).unwrap();
        }
        let plan = detect(dir.path()).unwrap();
        assert_eq!(plan.engine, "NScripter");
        assert_eq!(plan.project["canvas"], json!([800, 600]));
        assert_eq!(plan.project["fonts"]["default"], "default.ttf");
        assert_eq!(
            plan.project["clients"][0]["config"]["archives"],
            json!([
                "__nscript/arc10.nsa",
                "__nscript/arc1.nsa",
                "__nscript/arc.nsa",
                "__nscript/arc.sar"
            ])
        );
        assert_eq!(
            plan.mounts
                .iter()
                .map(|m| m.source.as_str())
                .collect::<Vec<_>>(),
            vec!["arc.sar", "arc.nsa", "arc1.nsa", "arc10.nsa"]
        );
        // Plaintext has native precedence over nscript.dat, independent of
        // the folder name. Detection is not a game-name whitelist.
        std::fs::write(dir.path().join("0.txt"), b";plain\n*define\ngame\n").unwrap();
        assert_eq!(
            detect(dir.path()).unwrap().project["clients"][0]["config"]["script"],
            "0.txt"
        );
    }

    #[cfg(unix)]
    #[test]
    fn launch_metadata_cannot_escape_selected_folder() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("source"), b"private").unwrap();
        std::os::unix::fs::symlink(outside.path().join("source"), dir.path().join("0.txt"))
            .unwrap();
        assert!(read_bounded(&SourcePath::local(dir.path()), "0.txt", 1024).is_err());
        std::fs::write(dir.path().join("large"), [0; 16]).unwrap();
        assert!(read_bounded(&SourcePath::local(dir.path()), "large", 8).is_err());
    }

    #[test]
    fn renamed_image_cannot_be_selected_as_native_script() {
        let dir = tempfile::tempdir().unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        std::fs::write(dir.path().join("0.txt"), png.into_inner()).unwrap();
        let error = detect(dir.path()).unwrap_err().to_string();
        assert!(error.contains("image/png"), "{error}");
    }

    #[test]
    fn arc_startup_and_sibling_keep_their_native_container_paths() {
        let names = vec!["arc/data.xp3".to_owned(), "arc/fgimage.xp3".to_owned()];
        let plan = krkr_probe::plan(
            &names, "authored", "game.exe",
            krkr_probe::Protection::ArchiveFilter, [640, 480],
        ).unwrap();
        assert_eq!(plan.mounts[0].source, "arc/data.xp3");
        assert_eq!(plan.mounts[0].target, "");
        assert_eq!(plan.mounts[1].source, "arc/fgimage.xp3");
        assert_eq!(plan.mounts[1].target, "__xp3/arc/fgimage");
    }

    #[test]
    fn hxv4_companions_keep_the_bootstrap_and_root_on_data_only() {
        let names = ["DATA.XP3", "Voice.Xp3", "patch@r10.xp3", "game.exe"].map(String::from);
        let plan = krkr_probe::plan(
            &names, "authored", "game.exe",
            krkr_probe::Protection::Hxv4, [640, 480],
        ).unwrap();
        let mounts: Vec<_> = plan.mounts.iter()
            .map(|m| (m.source.as_str(), m.target.as_str())).collect();
        assert_eq!(mounts, [
            ("DATA.XP3", ""), ("Voice.Xp3", "__xp3/voice"), ("patch@r10.xp3", "__xp3/patch@r10"),
        ]);
        for (index, mount) in plan.mounts.iter().enumerate() {
            assert_eq!(mount.is_hxv4_companion(), index != 0);
            let profile = &plan.profiles[mount.options["profile"].as_str().unwrap()];
            let params = &profile["parameters"]["kirikiri/xp3"];
            assert_eq!(params["hxv4_executable"], "game.exe");
            assert_eq!(params["hxv4_hashed_root"], "__hxv4");
            assert_eq!(params.get("hxv4_startup_target").is_some(), index == 0);
            assert_eq!(params.get("hxv4_bootstrap_profile").is_some(), index == 0);
        }
    }

    #[test]
    fn krkr_archive_plans_reject_collisions_and_provider_overflow() {
        let ambiguous = ["data.xp3", "Voice.xp3", "voice.XP3"].map(String::from);
        let make_plan = |names: &[String]| {
            krkr_probe::plan(names, "authored", "game.exe", krkr_probe::Protection::Hxv4, [640, 480])
        };
        assert!(make_plan(&ambiguous).unwrap_err().to_string().contains("ambiguous"));
        let mut names = vec!["data.xp3".into()];
        names.extend((1..crysirror_runtime::vfs::MAX_PROVIDER_MOUNTS).map(|i| format!("voice{i}.xp3")));
        assert!(make_plan(&names).is_ok());
        names.push("excess.xp3".into());
        assert!(make_plan(&names).unwrap_err().to_string().contains("mount limit"));
    }

    #[test]
    fn installed_player_selects_native_production_mode_before_game_scripts() {
        let names = vec!["data.xp3".to_owned(), "voice.xp3".to_owned()];
        let plan = krkr_probe::plan(
            &names,
            "authored",
            "game.exe",
            krkr_probe::Protection::Plain,
            [640, 480],
        ).unwrap();
        assert_eq!(plan.mounts.len(), 2);
        assert!(plan.mounts.iter().all(|m| m.options["profile"] == "game" && !m.is_hxv4_companion()));
        assert_eq!(
            plan.project["clients"][0]["config"]["arguments"],
            json!({"-debugwin":"no"})
        );
        assert_eq!(
            plan.project["clients"][0]["config"]["startup"],
            "startup.tjs"
        );
    }
}

#[cfg(test)]
fn patch_share(entries: &[(&str, &[u8])]) -> SourcePath {
    use crysirror_core::{Error, vfs::VfsProvider};
    use crysirror_network::{Metadata, RemoteStorage};
    use std::collections::BTreeMap;
    struct Share(BTreeMap<String, Vec<u8>>);
    impl VfsProvider for Share {
        fn kind(&self) -> &'static str {
            "translation-test"
        }
        fn read(&self, file: &str) -> crysirror_core::Result<Vec<u8>> {
            self.0.get(file).cloned().ok_or(Error::NotFound)
        }
        fn list(&self) -> crysirror_core::Result<Vec<String>> {
            Ok(self.0.keys().cloned().collect())
        }
    }
    impl RemoteStorage for Share {
        fn origin(&self) -> &str {
            "translation-test://"
        }
        fn metadata(&self, file: &str) -> crysirror_core::Result<Metadata> {
            let directory = file.is_empty();
            let len = if directory {
                0
            } else {
                self.0.get(file).ok_or(Error::NotFound)?.len() as u64
            };
            Ok(Metadata { directory, len })
        }
    }
    let files = entries
        .iter()
        .map(|(file, data)| (file.to_string(), data.to_vec()))
        .collect();
    SourcePath::from_provider(std::sync::Arc::new(Share(files)))
}

#[cfg(test)]
mod siglus_override_tests {
    use super::*;

    const GAMEEXE: &[u8] = b"#START_SCENE=\"entry\"\n#SCREEN_SIZE=640,360\n#MENU_SCENE=\"_menu\"\n";

    fn scene_pack(tag: &[u8]) -> Vec<u8> {
        named_scene_pack("entry", tag)
    }

    fn named_scene_pack(name: &str, tag: &[u8]) -> Vec<u8> {
        let chunk = if tag.is_empty() {
            vec![0u8; 8]
        } else {
            tag.to_vec()
        };
        let name: Vec<u16> = name.encode_utf16().collect();
        let name_index_ofs = 92usize;
        let name_list_ofs = name_index_ofs + 8;
        let data_index_ofs = name_list_ofs + name.len() * 2;
        let data_list_ofs = data_index_ofs + 8;
        let mut header = [0i32; 23];
        header[0] = 92;
        header[13] = name_index_ofs as i32;
        header[14] = 1;
        header[15] = name_list_ofs as i32;
        header[16] = 1;
        header[17] = data_index_ofs as i32;
        header[18] = 1;
        header[19] = data_list_ofs as i32;
        header[20] = 1;
        header[21] = 0;
        header[22] = 0;
        let mut out = Vec::new();
        for word in header {
            out.extend_from_slice(&word.to_le_bytes());
        }
        out.extend_from_slice(&0i32.to_le_bytes());
        out.extend_from_slice(&(name.len() as i32).to_le_bytes());
        for unit in &name {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&0i32.to_le_bytes());
        out.extend_from_slice(&(chunk.len() as i32).to_le_bytes());
        out.extend_from_slice(&chunk);
        out
    }

    fn siglus_dir(scene_override: Option<&[u8]>) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Gameexe.ini"), GAMEEXE).unwrap();
        std::fs::write(dir.path().join("Scene.pck"), scene_pack(b"base")).unwrap();
        if let Some(bytes) = scene_override {
            std::fs::write(dir.path().join("Scene-loc.pck"), bytes).unwrap();
        }
        dir
    }

    #[test]
    fn localized_pairs_keep_language_case_canvas_and_evidence_together() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("SceneEN.pck"), scene_pack(b"en")).unwrap();
        std::fs::write(root.join("GAMEEXEZH.dat"), GAMEEXE).unwrap();
        assert!(detect(root).unwrap_err().to_string().contains("same language"));
        std::fs::write(root.join("GameexeEN.dat"), b"#START_SCENE=\"entry\"\n#SCREEN_SIZE=1280,720\n#MENU_SCENE=\"_menu\"\n").unwrap();
        assert_eq!(detect(root).unwrap().project["canvas"], json!([1280,720]));
        std::fs::write(root.join("sceneZH.PCK"), scene_pack(b"zh")).unwrap();
        std::fs::write(root.join("Scene-loc.pck"), b"unrelated").unwrap();
        let zh = detect(root).unwrap();
        assert_eq!(zh.project["clients"][0]["config"]["scene"], "sceneZH.PCK");
        assert_eq!(zh.project["clients"][0]["config"]["gameexe"], "GAMEEXEZH.dat");
        assert_eq!(zh.project["canvas"], json!([640,360]));
        assert!(!zh.evidence.iter().any(|e| e.path == "Scene-loc.pck"));
        let mut project: crysirror_runtime::Project = serde_json::from_value(zh.project).unwrap();
        let state = tempfile::tempdir().unwrap();
        crate::integrated_roots::bind(&mut project, root, state.path(), None).unwrap();
        if let Some(font) = system_font_for_locale(Some("zh-CN")) {
            assert_eq!(project.clients[0].config["font_file"], json!(font.canonicalize().unwrap()));
        }
        for entry in ["SceneEN.pck", "GameexeEN.dat"] {
            let en = detect_source_with_entry(&SourcePath::local(root), Some(entry)).unwrap();
            assert_eq!(en.project["clients"][0]["config"]["scene"], "SceneEN.pck");
            assert_eq!(en.project["clients"][0]["config"]["gameexe"], "GameexeEN.dat");
            assert_eq!(en.project["canvas"], json!([1280,720]));
        }
        std::fs::write(root.join("SceneEN.pck"), b"broken").unwrap();
        assert!(detect_source_with_entry(&SourcePath::local(root), Some("SceneEN.pck"))
            .unwrap_err().to_string().contains("invalid Siglus scene index"));
    }

    #[test]
    fn localized_protected_pair_fails_before_script_loading() {
        let mut scene = scene_pack(b"entry");
        scene[21 * 4] = 1;
        let dir = patch_share(&[
            ("SceneZH.pck", &scene),
            ("GameexeZH.dat", GAMEEXE),
            ("SceneEN.pck", &scene_pack(b"entry")),
            ("GameexeEN.dat", &[0, 0, 0, 0, 1, 0, 0, 0]),
        ]);
        for entry in ["SceneZH.pck", "SceneEN.pck"] {
            let err = detect_source_with_entry(&dir, Some(entry)).unwrap_err().to_string();
            assert!(err.contains(entry) && err.contains("key.toml"), "{err}");
        }
    }

    #[test]
    #[ignore = "requires an offscreen Siglus GPU device"]
    fn localized_pair_reaches_integrated_session() -> Result<()> {
        use crysirror_core::service::{InputFrame, buttons};
        use std::time::{Duration, Instant};

        fn command(code: &mut Vec<u8>, elements: &[u32], args: &[u32], result: u32) {
            code.push(0x08); // ELM_POINT
            for &value in elements.iter().chain(args) {
                code.push(0x02); // PUSH int
                code.extend(10u32.to_le_bytes());
                code.extend(value.to_le_bytes());
            }
            code.push(0x30); // COMMAND
            code.extend(0u32.to_le_bytes());
            code.extend((args.len() as u32).to_le_bytes());
            for _ in args {
                code.extend(10u32.to_le_bytes());
            }
            code.extend(0u32.to_le_bytes()); // no named arguments
            code.extend(result.to_le_bytes());
        }

        let game = tempfile::tempdir()?;
        let state = tempfile::tempdir()?;
        let mut code = Vec::new();
        command(&mut code, &[36], &[], 10); // SAVEPOINT
        code.push(0x03); // discard normal or restored return value
        code.extend(10u32.to_le_bytes());
        code.push(0x01); // NL marks the continuation
        code.extend(88u32.to_le_bytes());
        command(&mut code, &[55], &[60_000], 10); // TIMEWAIT_KEY
        code.push(0x03);
        code.extend(10u32.to_le_bytes());
        command(&mut code, &[63, 242], &[], 0); // SYSCOM.END_GAME
        code.push(0x16);
        let load_pc = code.len() as u32;
        command(&mut code, &[63, 269], &[], 0); // SYSCOM.END_LOAD
        code.push(0x16);

        let mut header = [0u32; 33];
        header[0] = 132;
        for i in (1..33).step_by(2) {
            header[i] = 132;
        }
        header[2] = code.len() as u32;
        header[9] = 132 + header[2];
        header[10] = 2;
        let mut scene: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).collect();
        scene.extend(code);
        scene.extend(0u32.to_le_bytes());
        scene.extend(load_pc.to_le_bytes());
        // The unselected language must not supply the canvas or script.
        std::fs::write(game.path().join("GameexeEN.dat"),
            b"#START_SCENE=entry,9\n#SCREEN_SIZE=800,600\n#MENU_SCENE=_menu\n")?;
        std::fs::write(game.path().join("SceneEN.pck"), b"unused")?;
        let saves = state.path().join("siglus/local-installed/save");

        // Try the same save against an incompatible edition, then make
        // sure the original game can still resume it.
        for (name, entry, corrupt_read) in [
            ("entry", 0, false), ("other", 1, false),
            ("entry", 1, false), ("entry", 0, true),
        ] {
            std::fs::write(game.path().join("SceneZH.pck"), named_scene_pack(name, &scene))?;
            if corrupt_read {
                std::fs::write(saves.join("read.sav"), b"truncated")?;
            }
            std::fs::write(game.path().join("GameexeZH.dat"),
                format!("#START_SCENE=\"{name}\",{entry}\n#SCREEN_SIZE=640,360\n#MENU_SCENE=_menu\n"))?;
            let plan = detect(game.path())?;
            let mut project: crysirror_runtime::Project = serde_json::from_value(plan.project)?;
            crate::integrated_roots::bind(&mut project, game.path(), state.path(), None)?;
            let mut registry = crysirror_runtime::AdapterRegistry::default();
            crysirror_siglus_integrated::register(&mut registry)?;
            let mut runtime = crysirror_runtime::Runtime::with_asset_root(
                project, game.path(), state.path(), registry,
            )?;
            if name == "other" {
                let slot = saves.join("0013.sav");
                let original = std::fs::read(&slot)?;
                let deadline = Instant::now() + Duration::from_secs(10);
                let result = (|| -> Result<()> {
                    crate::core::settle_vm_preparations(&mut runtime)?;
                    while !runtime.vm_sessions_halted() {
                        ensure!(Instant::now() < deadline, "mismatched save timed out");
                        runtime.tick_control(16, InputFrame::default())?;
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Ok(())
                })();
                let error = result.unwrap_err();
                ensure!(format!("{error:#}").contains("scene not found: entry"), "{error:#}");
                drop(runtime);
                assert_eq!(std::fs::read(slot)?, original);
                continue;
            }
            if corrupt_read {
                let error = crate::core::settle_vm_preparations(&mut runtime).unwrap_err();
                ensure!(format!("{error:#}").contains("read.sav"), "{error:#}");
                drop(runtime);
                assert_eq!(std::fs::read(saves.join("read.sav"))?, b"truncated");
                continue;
            }
            crate::core::settle_vm_preparations(&mut runtime)?;
            assert_eq!(runtime.project.canvas, [640, 360]);
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut reached = false;
            let mut released = false;
            while !runtime.vm_sessions_halted() {
                let status = runtime.inspect()["sessions"][0]["native"]["native"].clone();
                ensure!(Instant::now() < deadline, "Siglus entry {entry} did not halt: {status}");
                let mut input = InputFrame::default();
                if !reached && status.as_str().is_some_and(|s| s.contains("line=88 ")) {
                    reached = true;
                    input.buttons_down = buttons::ENTER;
                    input.buttons_pressed = buttons::ENTER;
                } else if reached {
                    released = true;
                }
                runtime.tick_control(16, input)?;
                std::thread::sleep(Duration::from_millis(2));
            }
            ensure!(reached && released, "entry {entry} bypassed TIMEWAIT_KEY");
            // Default native slot counts are ten regular and three quick slots.
            for name in ["config.sav", "global.sav", "read.sav", "0013.sav"] {
                let bytes = std::fs::read(saves.join(name)).with_context(|| format!("missing {name}"))?;
                crysirror_siglus_integrated::validate_native_save(name, &bytes)?;
            }
            assert!(!game.path().join("savedata").exists());
            assert!(!game.path().join("savedata_zh").exists());
        }
        Ok(())
    }

    #[test]
    fn siglus_detection_prefers_valid_scene_loc_override() {
        let dir = siglus_dir(Some(&scene_pack(b"translated")));
        let plan = detect(dir.path()).unwrap();
        assert_eq!(plan.engine, "Siglus");
        assert!(plan.evidence.iter().any(|e| e.path == "Scene-loc.pck"));
        assert_eq!(plan.project["clients"][0]["config"]["scene"], "Scene.pck");
        assert_eq!(plan.project["canvas"], json!([640, 360]));

        let base_dir = siglus_dir(None);
        let plan = detect(base_dir.path()).unwrap();
        assert_eq!(plan.engine, "Siglus");
        assert_eq!(plan.project["clients"][0]["config"]["scene"], "Scene.pck");
        assert_eq!(plan.project["canvas"], json!([640, 360]));
    }

    #[test]
    fn siglus_detection_reports_corrupt_scene_loc_override() {
        let dir = siglus_dir(Some(b"truncated"));
        let error = detect(dir.path()).unwrap_err().to_string();
        assert!(error.contains("Scene-loc.pck"), "{error}");

        let valid = scene_pack(b"translated");
        let dir = siglus_dir(Some(&valid[..valid.len() - 3]));
        let error = detect(dir.path()).unwrap_err().to_string();
        assert!(error.contains("Scene-loc.pck"), "{error}");

        // Scene-loc.pck without the base Scene.pck is refused by name.
        let orphan = tempfile::tempdir().unwrap();
        std::fs::write(orphan.path().join("Gameexe.ini"), GAMEEXE).unwrap();
        std::fs::write(orphan.path().join("Scene-loc.pck"), &valid).unwrap();
        let error = detect(orphan.path()).unwrap_err().to_string();
        assert!(error.contains("Scene-loc.pck"), "{error}");
    }

    #[test]
    fn siglus_detects_legacy_data_pair_without_rewriting_the_base_name() {
        let dir = siglus_dir(Some(&scene_pack(b"translated")));
        let root = dir.path();
        std::fs::create_dir(root.join("Data")).unwrap();
        for file in ["Scene.pck", "Scene-loc.pck"] {
            std::fs::rename(root.join(file), root.join("Data").join(file)).unwrap();
        }
        let plan = detect(root).unwrap();
        assert_eq!(
            plan.project["clients"][0]["config"]["scene"],
            "Data/Scene.pck"
        );
        assert!(plan.evidence.iter().any(|e| e.path == "Data/Scene-loc.pck"));
        std::fs::write(root.join("Data/Scene-loc.pck"), b"truncated").unwrap();
        assert!(
            detect(root)
                .unwrap_err()
                .to_string()
                .contains("Scene-loc.pck")
        );
    }

    #[test]
    fn remote_detection_preserves_provider_spelling_and_validates_patch() {
        let game = |patch: &[u8]| {
            patch_share(&[
                ("Gameexe.ini", GAMEEXE),
                ("scene.PCK", &scene_pack(b"base")),
                ("SCENE-LOC.PCK", patch),
            ])
        };
        let plan = detect_source(&game(&scene_pack(b"translated"))).unwrap();
        assert_eq!(plan.project["clients"][0]["config"]["scene"], "scene.PCK");
        assert!(plan.evidence.iter().any(|e| e.path == "SCENE-LOC.PCK"));
        assert!(
            detect_source(&game(b"truncated"))
                .unwrap_err()
                .to_string()
                .contains("Scene-loc.pck")
        );
    }
}
