//! The engine on the host side of System 3.5.

use std::rc::Rc;

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_system35::Running;
use crysirror_system35::adapter::{self, Launch, Loose, Vm};
use crysirror_system35::io::Encoding;
use crysirror_system35::services::{Saves, Shared};
use serde::{Deserialize, Serialize};

use crate::services::Assets;
use crate::title::Title;
use crate::{ENGINE_ID, Engine, Files};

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
    /// Font aliases. The second one is not used by these engines.
    #[serde(default = "fonts")]
    pub fonts: [String; 2],
    /// Encoding of the text: `sjis`, `gbk` or `utf8`.
    #[serde(default = "sjis")]
    pub encoding: String,
    /// Name of the title, for a changed copy whose files do not tell it.
    #[serde(default)]
    pub title: Option<String>,
    /// Show text letter by letter.
    #[serde(default)]
    pub typing: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            root: String::new(),
            fonts: fonts(),
            encoding: sjis(),
            title: None,
            typing: false,
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        if !self.root.is_empty() {
            VfsPath::new(Mount::Asset, &self.root).context("System 3 game folder")?;
        }
        ensure!(
            self.fonts.iter().all(|f| !f.is_empty() && f.len() <= 256),
            "System 3 font alias"
        );
        self.text()?;
        self.known_title()?;
        Ok(())
    }
    pub fn text(&self) -> Result<Encoding> {
        Ok(match self.encoding.as_str() {
            "sjis" => Encoding::Sjis,
            "gbk" => Encoding::Gbk,
            "utf8" => Encoding::Utf8,
            other => bail!("System 3 text encoding {other}"),
        })
    }
    pub fn known_title(&self) -> Result<Option<&'static Title>> {
        self.title
            .as_deref()
            .map(|id| Title::by_id(id).with_context(|| format!("System 3 title {id}")))
            .transpose()
    }
}

pub type System3Vm = Vm<Config>;

impl adapter::Title for Config {
    const ID: &'static str = ENGINE_ID;
    const LABEL: &'static str = "System 3";
    fn validate(&self) -> Result<()> {
        self.validate()
    }
    fn fonts(&self) -> &[String; 2] {
        &self.fonts
    }
    fn start(&self, launch: Launch) -> Result<(Running, Loose)> {
        let files = Rc::new(Assets::open(launch.storage.clone(), &self.root)?);
        let encoding = self.text()?;
        let title = match self.known_title()? {
            Some(title) => title,
            None => files.identify(encoding)?.title,
        };
        let mut options = files.options(title, encoding, launch.seed);
        options.typing = self.typing;
        let saves = Saves {
            folder: ENGINE_ID,
            storage: launch.storage,
            client: launch.client,
            zone: launch.zone,
        };
        let engine = Engine::new(
            launch.io,
            files.clone(),
            Rc::new(saves),
            Rc::new(Shared),
            options,
        );
        Ok((engine.start(), Rc::new(move |name| files.loose(name))))
    }
}

pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    adapter::register_title::<Config>(registry)
}
