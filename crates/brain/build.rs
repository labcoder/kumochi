//! Selects the native speech worker sources and the offline fixtures for this target.

#[path = "../windows_resource.rs"]
mod windows_resource;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(draw_replay)");
    println!("cargo::rustc-check-cfg=cfg(has_speech_worker)");
    println!("cargo::rustc-check-cfg=cfg(speech_leaf_fixture)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if os == "windows" && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        windows_resource::link(kumochi_protocol::constants::BRAIN_EXE, &[]);
    }
    if matches!(os.as_str(), "windows" | "macos") {
        println!("cargo::rustc-cfg=has_speech_worker");
    }
    #[cfg(feature = "windows-speech")]
    if os == "windows" {
        link_speech();
    }
    let debug = std::env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some();
    let feature = |name: &str| std::env::var_os(format!("CARGO_FEATURE_{name}")).is_some();
    let replay = match os.as_str() {
        "windows" => debug || feature("GATE_DRAW_REPLAY"),
        "macos" => debug && feature("FIRST_LIGHT"),
        _ => false,
    };
    if replay {
        println!("cargo::rustc-cfg=draw_replay");
    }
    if os == "macos"
        && debug
        && feature("SPEECH_LEAF_FIXTURE")
        && !feature("FIRST_LIGHT")
        && !feature("GATE_FIXTURE")
    {
        println!("cargo::rustc-cfg=speech_leaf_fixture");
    }
}

#[cfg(feature = "windows-speech")]
fn link_speech() {
    use std::path::Path;

    assert_eq!(
        std::env::var("TARGET").as_deref(),
        Ok("x86_64-pc-windows-msvc"),
        "Windows speech requires x64 MSVC"
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let lock = root.join("xtask/src/voice_engine/engine.lock");
    let kit = root.join("target/voice-engine/kit");
    println!("cargo::rerun-if-changed={}", lock.display());
    println!("cargo::rerun-if-changed={}", kit.display());
    let recipe: toml::Table = std::fs::read_to_string(lock)
        .expect("speech source lock")
        .parse()
        .expect("speech recipe");
    assert!(
        kit.join("SHA256SUMS").is_file(),
        "missing Windows speech kit; run cargo xtask voice-engine build"
    );
    println!("cargo::rustc-link-search=native={}", kit.display());
    for group in recipe["libraries"].as_table().expect("libraries").values() {
        for name in group
            .as_str()
            .expect("library names")
            .split_ascii_whitespace()
        {
            assert!(
                kit.join(format!("{name}.lib")).is_file(),
                "missing {name}.lib; rebuild the speech kit"
            );
            println!("cargo::rustc-link-lib=static:-bundle={name}");
        }
    }
    for name in recipe["system"]
        .as_str()
        .expect("system libraries")
        .split_ascii_whitespace()
    {
        let name = name.strip_suffix(".lib").expect("MSVC library");
        println!("cargo::rustc-link-lib={name}");
    }
}
