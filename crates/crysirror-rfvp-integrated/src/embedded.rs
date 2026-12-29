//! The upstream host-session VM owns its clock, globals and software raster.
use super::{Config, Nls};
use anyhow::{Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
};
use rfvp::{self, RfvpBootConfig, RfvpCore, host_api::*, script::parser::Parser};
use std::sync::Arc;
#[path = "audio.rs"]
mod audio;
#[path = "session.rs"]
pub(crate) mod session;
use session::NativeHost;
const NAME: &str = "rfvp/host-session";
type State = ();
const EXTENSIONS: Option<session::Extensions> = None;

// Choose before boot so we never execute a script or update its saves twice.
// The no_std movie manager has no decoder and there is no host cursor sink.
// Inspect the syscall table, not filenames, titles or strings in script data.
pub(super) fn requires_extensions(
    config: &Config,
    storage: &Arc<dyn ClientStorage>,
) -> Result<bool> {
    let nls = match config.nls {
        Nls::Sjis => rfvp::script::parser::Nls::ShiftJIS,
        Nls::Gbk => rfvp::script::parser::Nls::GBK,
        Nls::Utf8 => rfvp::script::parser::Nls::UTF8,
    };
    for name in storage.list(Mount::Asset, &config.root)? {
        if name.to_ascii_lowercase().ends_with(".ani") {
            return Ok(true);
        }
        if !name.to_ascii_lowercase().ends_with(".hcb") {
            continue;
        }
        let rel = if config.root.is_empty() {
            name
        } else {
            format!("{}/{name}", config.root)
        };
        let path = VfsPath::new(Mount::Asset, &rel)?;
        ensure!(
            storage.open_asset(&path)?.len()? <= RfvpBootConfig::default().max_hcb_bytes as u64,
            "RFVP script exceeds host budget"
        );
        let parser = Parser::from_bytes(storage.read(&path)?, nls)?;
        if parser.get_all_syscalls().values().any(|call| {
            matches!(
                call.name.as_str(),
                "Movie"
                    | "MoviePlay"
                    | "CursorMove"
                    | "CursorShow"
                    | "CursorChange"
                    | "AudioState"
                    | "SoundState"
            )
        }) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn shutdown(core: &mut RfvpCore, host: &mut NativeHost) {
    if let Err(e) = core.shutdown(host) {
        eprintln!("RFVP global save failed: {e:?}");
    }
}
// The upstream byte stream only exposes read_at. Bound the search by the
// same 64 MiB limit as encoded audio, without buffering an entire music file.
fn stream_len(stream: &AudioByteStream) -> RfvpResult<u64> {
    const MAX: u64 = 64 * 1024 * 1024;
    let (mut low, mut high) = (0, MAX + 1);
    while low < high {
        let mid = low + (high - low) / 2;
        if stream.read_at(mid, &mut [0])? == 0 {
            high = mid
        } else {
            low = mid + 1
        }
    }
    if low > MAX {
        return Err(RfvpError::CapacityExceeded);
    }
    Ok(low)
}
