//! Extension modules that later titles call through their symbol file.

mod anime;
mod demos;
mod gpx;
mod numbers;
mod sact;
mod sprites;
mod stage;
mod tools;

use crate::ain::Ain;
use crate::engine::{Boxed, Engine};
use crate::io::Report;

#[derive(Default)]
pub(crate) struct Modules {
    /// The next shadow copy leaves the picture slightly transparent.
    pub shadow_hack: bool,
    sact: Option<Box<sprites::Sact>>,
    sheets: gpx::Sheets,
    numbers: numbers::Numbers,
    tools: tools::Tools,
    anime: Box<anime::Anime>,
    ouji: anime::Ouji,
    stage: stage::Stage,
}

/// Extension modules with an implementation, in lower case. The opening films
/// that are only skipped are left out.
const KNOWN: [&str; 17] = [
    "sact",
    "gpx",
    "sharray",
    "shcalc",
    "math",
    "randmt",
    "shgraph",
    "shstring",
    "shsound",
    "shport",
    "s3xmusic",
    "msgskip",
    "oujimisc",
    "confirm",
    "ddemo",
    "nightdemondemo",
    "tdemo",
];

/// Extension modules that a symbol file declares: name, number of functions
/// and whether this engine has the module.
pub fn declared(symbols: &[u8]) -> Result<Vec<(String, usize, bool)>, String> {
    let known = |name: &str| KNOWN.contains(&name.to_ascii_lowercase().as_str());
    Ok(Ain::parse(symbols)?
        .modules
        .into_iter()
        .map(|m| (m.name.clone(), m.functions.len(), known(&m.name)))
        .collect())
}

impl Engine {
    pub(crate) fn bind_modules(&mut self) {
        let names: Vec<String> = self.ain.modules.iter().map(|m| m.name.clone()).collect();
        let mut io = self.io.borrow_mut();
        for name in names {
            Report::note(&mut io.report.modules, &name);
        }
    }
    /// Extension call: module and function numbers of the symbol file.
    pub(crate) fn call_module(&mut self, dll: usize, no: usize) -> Boxed<'_> {
        Box::pin(async move {
            let Some((module, name, args)) = self.ain.modules.get(dll).and_then(|m| {
                let f = m.functions.get(no)?;
                Some((m.name.to_ascii_lowercase(), f.name.clone(), f.args.clone()))
            }) else {
                return self.fault(format!("module call {dll},{no} is not in the symbol file"));
            };
            let known = match module.as_str() {
                "sact" => self.call_sact(dll, &name).await?,
                "gpx" => self.call_gpx(&name).await?,
                "sharray" => self.call_arrays(&name)?,
                "shcalc" => self.call_calc(&name)?,
                "math" | "randmt" => self.call_random(&name)?,
                "shgraph" => self.call_graph(&name).await?,
                "shstring" => self.call_strings(&name)?,
                "shsound" => self.call_sounds(&name)?,
                "shport" => self.call_port(&name).await?,
                "s3xmusic" => self.call_music(&name).await?,
                "msgskip" => self.call_skip(&name)?,
                "oujimisc" => self.call_ouji(&name)?,
                "confirm" => self.call_confirm(&name)?,
                "ddemo" => self.call_stage(&name).await?,
                "nightdemondemo" | "tdemo" | "ndemo" | "ndemoe" | "odemo" | "edemo" | "eedemo"
                | "alicelogo" => self.call_demo(&module, &name).await?,
                _ => false,
            };
            if !known {
                self.skip_call(&module, &name, &args)?;
            }
            Ok(())
        })
    }

    /// Read the arguments of a function that is not here, by the types the
    /// symbol file gives, and leave its results at zero.
    fn skip_call(&mut self, module: &str, name: &str, args: &[u32]) -> crate::engine::R {
        const VARIABLE: u32 = 0;
        const TEXT: u32 = 18;
        for &kind in args {
            match kind {
                VARIABLE => {
                    let to = self.var()?;
                    self.put(to, 0);
                }
                TEXT => {
                    self.const_string()?;
                }
                _ => {
                    self.value()?;
                }
            }
        }
        self.missing_function(&format!("{module}.{name}"));
        Ok(())
    }
    fn missing_function(&self, full: &str) {
        let mut io = self.io.borrow_mut();
        if Report::note(&mut io.report.missing_functions, full) {
            io.log
                .push(format!("{full} is not implemented ({})", self.place()));
        }
    }
}
