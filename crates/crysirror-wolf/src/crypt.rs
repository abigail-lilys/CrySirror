// SPDX-License-Identifier: MPL-2.0
//! Encrypted text files of 122 operations 0xC00 (read, decrypt) and 0xD00
//! (write, encrypt). The cipher is not yet recovered from `Game.exe`
//! (the 3.739 handler `0xA15850` dispatches these outside the decompiled
//! branches), so both fail visibly instead of guessing.

pub fn decrypt_text(_bytes: &[u8]) -> Option<Vec<u8>> {
    log::error!("WOLF: encrypted text files are not supported yet (122 operation 0xC00)");
    None
}

pub fn encrypt_text(_bytes: &[u8]) -> Option<Vec<u8>> {
    log::error!("WOLF: encrypted text files are not supported yet (122 operation 0xD00)");
    None
}
