//! Emits `cfg(draw_replay)`, the one alias for "the offline drawing replay is compiled in": a
//! Windows debug or `gate-draw-replay` build, or the macOS `first-light` debug build. The crate
//! pins it against the same rule with a const assert, so the two can't drift.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(draw_replay)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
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
}
