//! The engine on the host side of System 3.5.

use std::rc::Rc;

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_system35::Running;
use crysirror_system35::adapter::{self, Launch, Loose, Vm};
use crysirror_system35::io::Encoding;
use crysirror_system35::services::{Saves, Shared};
use serde::{Deserialize, Serialize};

use crate::files::read_all;
use crate::profile::Game;
use crate::services::{self, Assets};
use crate::{ENGINE_ID, Engine, title};

fn fonts() -> [String; 2] {
    ["default".into(), "default".into()]
}
fn sjis() -> String {
    "sjis".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The game folder in the asset mount. Empty for its root.
    #[serde(default)]
    pub root: String,
    /// Font aliases. The second one is not used by this engine.
    #[serde(default = "fonts")]
    pub fonts: [String; 2],
    /// Encoding of the text: `sjis`, `gbk` or `utf8`.
    #[serde(default = "sjis")]
    pub encoding: String,
    /// Short name of the game, for a changed copy whose files do not tell it.
    #[serde(default)]
    pub title: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            root: String::new(),
            fonts: fonts(),
            encoding: sjis(),
            title: None,
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        if !self.root.is_empty() {
            VfsPath::new(Mount::Asset, &self.root).context("AI5WIN game folder")?;
        }
        ensure!(
            self.fonts.iter().all(|f| !f.is_empty() && f.len() <= 256),
            "AI5WIN font alias"
        );
        self.text()?;
        self.game()?;
        Ok(())
    }
    pub fn text(&self) -> Result<Encoding> {
        Ok(match self.encoding.as_str() {
            "sjis" => Encoding::Sjis,
            "gbk" => Encoding::Gbk,
            "utf8" => Encoding::Utf8,
            other => bail!("AI5WIN text encoding {other}"),
        })
    }
    pub fn game(&self) -> Result<Option<Game>> {
        self.title
            .as_deref()
            .map(|id| title::by_id(id).with_context(|| format!("AI5WIN title {id}")))
            .transpose()
    }
}

pub type Ai5Vm = Vm<Config>;

impl adapter::Title for Config {
    const ID: &'static str = ENGINE_ID;
    const LABEL: &'static str = "AI5WIN";
    fn validate(&self) -> Result<()> {
        self.validate()
    }
    fn fonts(&self) -> &[String; 2] {
        &self.fonts
    }
    fn start(&self, launch: Launch) -> Result<(Running, Loose)> {
        let encoding = self.text()?;
        let folder = Assets::open(launch.storage.clone(), &self.root, encoding)?;
        let (found, files) = services::open(folder.clone(), self.game()?)?;
        ensure!(
            self.title.as_deref() != Some("nanpa2")
                || found.program.as_deref() == Some("nanpa2.exe"),
            "nanpa2 requires loose AI5 data"
        );
        let options = title::options(&found, &files, encoding, launch.seed);
        let saves = Saves {
            folder: ENGINE_ID,
            storage: launch.storage,
            client: launch.client,
            zone: launch.zone,
        };
        let engine = Engine::new(launch.io, files, Rc::new(saves), Rc::new(Shared), options);
        let loose: Loose = Rc::new(move |name| read_all(folder.open(name)?.as_ref()));
        Ok((engine.start(), loose))
    }
}

pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    adapter::register_title::<Config>(registry)
}
