// SPDX-License-Identifier: MPL-2.0
//! Writes docs/api from the live registry and declarations.
fn main() -> std::io::Result<()> {
    let docs = crysirror_api_reference::generate();
    let dir = crysirror_api_reference::root().join("docs/api");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("api.json"), &docs.json)?;
    std::fs::write(dir.join("crysirror.d.ts"), &docs.typescript)?;
    Ok(())
}
