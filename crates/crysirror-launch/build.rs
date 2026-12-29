// SPDX-License-Identifier: MPL-2.0
// The console player runs the same build script. Omit factories at compile
// time so even a non-LTO link cannot retain them through indirect calls.
fn main() {
    println!("cargo:rerun-if-env-changed=CRYSIRROR_CONSOLE_IMAGE");
    println!("cargo:rustc-check-cfg=cfg(console_engine, values(any()))");
    println!("cargo:rustc-check-cfg=cfg(console_launcher)");
    println!("cargo:rustc-check-cfg=cfg(console_runner)");
    let target = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    let image = std::env::var("CRYSIRROR_CONSOLE_IMAGE").unwrap_or_default();
    if !matches!(target.as_str(), "vita" | "horizon") || image.is_empty() {
        println!("cargo:rustc-cfg=console_engine=\"all\"");
    } else if image == "launcher" {
        println!("cargo:rustc-cfg=console_launcher");
    } else {
        println!("cargo:rustc-cfg=console_runner");
        for id in image.split('+') {
            assert!(
                !id.is_empty()
                    && id != "all"
                    && id != "launcher"
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
                "invalid console engine ID {id:?}"
            );
            println!("cargo:rustc-cfg=console_engine=\"{id}\"");
        }
    }
}
