//! Selects the native speech worker sources and the offline fixtures for this target.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(draw_replay)");
    println!("cargo::rustc-check-cfg=cfg(has_speech_worker)");
    println!("cargo::rustc-check-cfg=cfg(speech_leaf_fixture)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if matches!(os.as_str(), "windows" | "macos") {
        println!("cargo::rustc-cfg=has_speech_worker");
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
