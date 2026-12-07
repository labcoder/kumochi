//! Compiles the macOS key-paste shim, the tree's one native shim: it catches an `AppKit` exception
//! before it can reach a Rust frame, where the release profile's `panic = "abort"` would end the
//! process. Nothing is built for any other target.

fn main() {
    println!("cargo::rerun-if-changed=src/platform/macos/clipboard.m");
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/platform/macos/clipboard.m")
            .flag("-fobjc-arc")
            .flag("-fobjc-arc-exceptions")
            .compile("kumochi_key_paste");
        println!("cargo::rustc-link-lib=framework=AppKit");
    }
    #[cfg(not(target_os = "macos"))]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!(
            "cargo::warning=the key-paste shim builds only on a macOS host; linking will fail"
        );
    }
}
