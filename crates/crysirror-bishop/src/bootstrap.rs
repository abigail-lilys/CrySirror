// SPDX-License-Identifier: MIT
//! Bishop start-up surface: the install signature, the script-container
//! signature and the bounded boot-volume probe.
//!
//! ## What identifies an install
//!
//! The engine image is packed (`bishop-packed` in `docs/native-api/bishop.md`),
//! so no executable name or digest is a stable signature. The three files the
//! 2022 and later engines cannot boot without are:
//!
//! | Path | Why it is a signature |
//! | --- | --- |
//! | `bsxx.ini` | the UTF-16LE title identity (`INGK2DL@BISHOP` plus the title strings) beside the engine image |
//! | `data/embed.bsa` | the one-entry boot volume holding `boot.lua` |
//! | `data/bsxx.dat` | the compiled `BSXScript` scenario container, header-checked |
//!
//! Programs from 2014 to 2020 have no Lua at all, so their installs carry no
//! `embed.bsa`; for them the title file and the container are the signature.
//!
//! [`BISHOP_SIGNATURES`] is that triple and [`SCRIPT_SIGNATURE`] is the
//! container header, so the launch detector and the packaging tooling share one
//! definition instead of three string copies.
//!
//! ## Boot order (`docs/native-api/bishop.md` §Execution)
//!
//! 1. The 15 `data/*.bsa` volumes are mounted; the boot volume is `embed.bsa`.
//! 2. `boot.lua` runs on the shared Lua VM and asks for six `LoadExScript`
//!    units.
//! 3. `data/bsxx.dat` supplies the scenario flow.
//!
//! This module owns step 0: decide from bounded reads, without mounting
//! anything, whether a byte source is the boot volume. The probe reads the
//! 16-byte header, the entry array and the name area — never the payload — and
//! stops as soon as the caller's [`Cancellation`] fires.

use crate::archive::{FORMAT_ID, register_formats};
use crate::vm::BOOT_SCRIPT;
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::AssetReader,
    state::ClientId,
};
use crysirror_resource::{DecodeContext, FormatRegistry};
use crysirror_tasks::Cancellation;
use std::sync::Arc;

/// The install-signature triple, asset-root relative in the order the engine
/// reads it: the title file at the root, then the `data/` pair.
pub const BISHOP_SIGNATURES: [&str; 3] = ["bsxx.ini", "data/embed.bsa", "data/bsxx.dat"];
/// Config and scenario pack names at the root of flat-layout Bishop installs
/// (no `bsxx.ini` and no `data/` subdirectory).
pub const ROOT_CONFIG_FILE: &str = "bsxx.cfg";
pub const ROOT_SCRIPT_PACK: &str = "bsxx.dat";

/// `BSXScript 3.3` container header: the magic, the version text and the NUL
/// that ends it (14 bytes; the container pads the field to 0x10).
///
/// This is the detector's 16-byte prefix test, not a parser:
/// [`crate::script::open_script_pack`] reads the same header plus the tables
/// behind it.
pub const SCRIPT_SIGNATURE: &[u8] = b"BSXScript 3.3\0";

/// What a boot volume contains, as far as a bounded index read can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Probe {
    /// File entries in the volume; directory markers are already resolved away.
    pub entries: usize,
    /// Whether the volume carries the boot script `boot.lua`.
    pub has_boot_lua: bool,
}

/// Whether a bounded file prefix opens with the header of a supported
/// `BSXScript` version ([`crate::script::SUPPORTED_PROFILES`]).
pub fn has_script_signature(prefix: &[u8]) -> bool {
    let Some(version) = prefix.strip_prefix(b"BSXScript ") else {
        return false;
    };
    crate::script::SUPPORTED_PROFILES
        .iter()
        .any(|(supported, _)| {
            version
                .strip_prefix(supported.as_bytes())
                .is_some_and(|rest| rest.first() == Some(&0))
        })
}

/// The boot volume as an asset path, for callers that hold a host rather than a
/// reader.
pub fn boot_volume_path() -> Result<VfsPath> {
    Ok(VfsPath::new(Mount::Asset, crate::vm::BOOT_ARCHIVE)?)
}

/// Probes one byte source as the Bishop boot volume.
///
/// `Ok(None)` means the source is not a `BSArc` version 1–3 volume at all.
/// `Ok(Some(probe))` means the index opened and reports what it holds; a volume
/// that opens but lacks `boot.lua` is reported, not rejected, so the caller can
/// name the missing entry.
///
/// Only the shared [`FormatRegistry`] reads the index: this probe adds no second
/// BSA reader, and the whole call is bounded by [`crate::archive::NAMES_LIMIT`]
/// and the caller's [`Cancellation`].
pub fn probe_archive(
    client: ClientId,
    source: Arc<dyn AssetReader>,
    cancel: &Cancellation,
) -> Result<Option<Probe>> {
    ensure!(client.0 != 0, "Bishop archive probe client identity");
    cancel.check()?;
    let mut formats = FormatRegistry::default();
    register_formats(&mut formats)?;
    let context = DecodeContext::new(client).with_cancellation(cancel.clone());
    // The shared probe reads the header only; a foreign volume stops here.
    let matches = formats.probe(source.clone(), &context)?;
    cancel.check()?;
    if !matches.iter().any(|(id, _)| *id == FORMAT_ID) {
        return Ok(None);
    }
    let (format, archive) = formats
        .open(source, Some(FORMAT_ID), &context)
        .with_context(|| format!("open Bishop boot volume as {FORMAT_ID}"))?;
    ensure!(
        format == FORMAT_ID,
        "Bishop boot volume opened as {format}, not {FORMAT_ID}"
    );
    cancel.check()?;
    // `boot.lua` is looked up the way the native engine looks names up on
    // Win32: without case. `Archive::resolve` is exact, this scan is not.
    let has_boot_lua = archive
        .entries()
        .iter()
        .any(|entry| entry.path.eq_ignore_ascii_case(BOOT_SCRIPT));
    let entries = archive.entries().len();
    cancel.check()?;
    Ok(Some(Probe {
        entries,
        has_boot_lua,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_constants_are_the_install_triple() {
        assert_eq!(BISHOP_SIGNATURES[1], crate::vm::BOOT_ARCHIVE);
        assert_eq!(BISHOP_SIGNATURES[2], crate::vm::SCRIPT_PACK);
        assert!(BISHOP_SIGNATURES[0].ends_with(".ini"));
    }

    #[test]
    fn script_signature_covers_the_supported_versions() {
        assert_eq!(SCRIPT_SIGNATURE.len(), 14);
        assert!(has_script_signature(b"BSXScript 3.3\0\0\0"));
        assert!(has_script_signature(b"BSXScript 3.2\0\0\0"));
        assert!(has_script_signature(b"BSXScript 3.1\0"));
        assert!(!has_script_signature(b"BSXScript 3.0\0\0\0"));
        assert!(!has_script_signature(b"BSXScript 2.0\0\0\0"));
        assert!(!has_script_signature(b"BSXScript 3.11\0"));
        assert!(!has_script_signature(b"BSXScript 3."));
        assert!(!has_script_signature(b""));
    }
}
