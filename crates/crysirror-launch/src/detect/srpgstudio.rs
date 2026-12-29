// SPDX-License-Identifier: MPL-2.0
//! SRPG Studio: `data.dts` (`SDTS`, version 1) holds the named record stores
//! and `runtime.rts` (`SRTS`, version 10) the unnamed media pool. Recognition is
//! those two container headers and nothing else — not the executable's name and
//! not its size — and no original binary is read or run.
use super::*;
use crate::source_path::SourceFile;
use std::io::Read;

/// The game area the launch plan asks the host to present.
///
/// The project's own size record sits inside the `data.dts` bulk and is not
/// decoded yet, so the plan carries a placeholder.
/// The adapter answers `root.getGameAreaWidth`/`root.getGameAreaHeight` with the
/// same value, which is why it travels in the client config as well.
const GAME_AREA: [u32; 2] = [640, 480];

/// Magic and version word of one container.
fn header(dir: &SourcePath, name: &str) -> Result<[u8; 8]> {
    let mut bytes = [0u8; 8];
    SourceFile::open(dir.join(name))?
        .read_exact(&mut bytes)
        .with_context(|| format!("SRPG Studio {name} is shorter than its header"))?;
    Ok(bytes)
}

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let (Some(data), Some(runtime)) = (find(names, "data.dts"), find(names, "runtime.rts")) else {
        return Ok(None);
    };
    ensure!(
        header(dir, data)? == *b"SDTS\x01\0\0\0",
        "SRPG Studio data.dts is not an SDTS version 1 container"
    );
    ensure!(
        header(dir, runtime)? == *b"SRTS\x0A\0\0\0",
        "SRPG Studio runtime.rts is not an SRTS version 10 media pool"
    );
    // The containers are opened by their own reader, so the client needs the
    // copy's directory, and that directory has to be a local one.
    let Some(root) = dir.canonicalize()?.local_path().map(Path::to_path_buf) else {
        bail!(
            "SRPG Studio: the port opens {}/data.dts through a local read-only handle, and \
             this copy is served from a remote provider",
            dir
        );
    };
    Ok(Some(Plan {
        engine: "SRPG Studio",
        project: project(
            name,
            GAME_AREA,
            "srpgstudio",
            json!({"game_dir": root, "screen": GAME_AREA}),
        ),
        profiles: std::collections::BTreeMap::new(),
        mounts: Vec::new(),
        evidence: vec![
            FileEvidence {
                path: data.clone(),
                identity: None,
            },
            FileEvidence {
                path: runtime.clone(),
                identity: None,
            },
        ],
    }))
}
