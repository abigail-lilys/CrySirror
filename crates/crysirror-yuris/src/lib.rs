// SPDX-License-Identifier: MPL-2.0
//! Bounded ERIS loose-source adapter using the native CrySirror host.
#![forbid(unsafe_code)]
mod design;
mod emote;
mod legacy;
mod source;
mod vm;
mod ybn;
mod ybn_tables;
mod ys119;
mod yst;
mod yst_input;
mod yst_pointer;
mod yst_raster;
mod yst_syntax;
mod yssd;
mod yst_ui;

use anyhow::{Result, ensure};
use crysirror_core::{state::ClientId, vm::VmAdapter};
use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub use source::{bootstrap_profile, is_eris_bootstrap, project_folder};
/// Screen size of a compiled project from its `ysbin/yscfg.ybn`.
pub fn compiled_canvas(yscfg: &[u8]) -> Result<[u32; 2]> {
    Ok(ybn::project_config(yscfg)?.canvas)
}
/// Whether `ysbin/yst_list.ybn` is a readable compiled script index.
pub fn is_compiled_list(yst_list: &[u8]) -> bool {
    ybn::script_list(yst_list).is_ok_and(|l| !l.is_empty())
}
pub use ys119::{YS119_ENGINE_ID, Ys119Config, ys119_project};
pub use yst::{YST_ENGINE_ID, YST_PROJECT_CONFIG, YST_SYSTEM_SOURCE, YstConfig, yst_project_settings};
pub const ENGINE_ID: &str = "yuris";
pub const CANVAS: [u32; 2] = [800, 600];

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    #[default]
    Eris4,
    Eris092,
}
impl Profile {
    fn is_default(profile: &Self) -> bool {
        *profile == Self::Eris4
    }
    pub fn title_definition(self) -> &'static str {
        match self {
            Self::Eris4 => "script/UserDesign/タイトル画面設計.txt",
            Self::Eris092 => "script/UserDefine/タイトル設計.txt",
        }
    }
    pub fn choice_definition(self) -> &'static str {
        match self {
            Self::Eris4 => "script/UserDefine/選択肢定義.txt",
            Self::Eris092 => "script/UserDefine/選択肢設計.txt",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub root: String,
    pub scripts: Vec<String>,
    pub font: String,
    #[serde(default, skip_serializing_if = "Profile::is_default")]
    pub profile: Profile,
}
impl Config {
    pub fn validate(&self) -> Result<()> {
        source::relative(&self.root)?;
        ensure!(
            !self.scripts.is_empty() && self.scripts.len() <= 128,
            "ERIS scenario count"
        );
        let prefix = format!("{}/script/UserScript/", self.root);
        let mut seen = std::collections::BTreeSet::new();
        for p in &self.scripts {
            source::relative(p)?;
            ensure!(
                p.strip_prefix(&prefix)
                    .is_some_and(|name| name.split('/').count() <= 8
                        && name.to_ascii_lowercase().ends_with(".txt"))
                    && seen.insert(p.to_ascii_lowercase()),
                "unsupported or duplicate ERIS loose scenario path"
            );
        }
        ensure!(
            !self.font.is_empty()
                && self.font.len() <= 128
                && !self.font.chars().any(char::is_control),
            "ERIS font alias"
        );
        Ok(())
    }
}
struct Factory;
impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "ERIS requires original scenario source"
        );
        Ok(Box::new(vm::Runtime::new(
            client,
            serde_json::from_value(spec.config.clone())?,
        )?))
    }
}
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))?;
    registry.register(YST_ENGINE_ID, Arc::new(yst::Factory))?;
    registry.register(YS119_ENGINE_ID, Arc::new(ys119::Factory))
}
