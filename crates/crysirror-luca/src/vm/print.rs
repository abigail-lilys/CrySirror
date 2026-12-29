// SPDX-License-Identifier: MPL-2.0
//! PRINTF reads an uncounted UTF-16 format followed by one expression per
//! decimal, unsigned or hexadecimal conversion. Never use a host format string.
use super::*;
use std::fmt::Write;

pub(super) fn format(
    mut data: &[u8],
    strings: &strings::Strings,
    mut lookup: impl FnMut(u16) -> Result<i32>,
) -> Result<String> {
    let _channel = word(&mut data)?;
    let format = strings::terminated(&mut data)?;
    let mut rest = format.as_str();
    let mut out = String::new();
    while let Some((prefix, suffix)) = rest.split_once('%') {
        out.push_str(prefix);
        let n = suffix.bytes().take_while(u8::is_ascii_digit).count();
        let width = if n == 0 {
            0
        } else {
            suffix[..n].parse::<usize>()?
        };
        ensure!(width <= 128, "LUCA PRINTF field too wide");
        let mode = suffix
            .as_bytes()
            .get(n)
            .context("short LUCA PRINTF")?
            .to_ascii_lowercase();
        ensure!(
            matches!(mode, b'd' | b'u' | b'x'),
            "unsupported LUCA PRINTF conversion"
        );
        rest = &suffix[n + 1..];
        let value = expression::read(&mut data, strings, &mut lookup)?;
        let unsigned = value as u32;
        match (mode, suffix.starts_with('0')) {
            (b'd', true) => write!(&mut out, "{value:0width$}")?,
            (b'd', false) => write!(&mut out, "{value:width$}")?,
            (b'u', true) => write!(&mut out, "{unsigned:0width$}")?,
            (b'u', false) => write!(&mut out, "{unsigned:width$}")?,
            (_, true) => write!(&mut out, "{unsigned:0width$x}")?,
            (_, false) => write!(&mut out, "{unsigned:width$x}")?,
        }
        ensure!(out.len() <= 65536, "LUCA PRINTF length limit");
    }
    ensure!(data.is_empty(), "trailing LUCA PRINTF arguments");
    out.push_str(rest);
    Ok(out)
}
