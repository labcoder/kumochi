//! Stamps `KUMOCHI_COMMIT` for the build id, so a brain and a shell built from different commits
//! refuse each other.

use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    output.status.success().then(|| text.trim().to_owned())
}

fn main() {
    // Read at run time: the build script executable is shared across checkouts, so `env!`
    // would bake in whichever checkout compiled it.
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR")
        .expect("Cargo sets the package root for its build scripts");
    let manifest = Path::new(&manifest);
    // Cargo keys a build script's output by package and target dir, not by checkout, so a shared
    // target dir can hand this script another worktree's cached stamp (OSC-1810). The checkout
    // path from `.cargo/config.toml` reruns it whenever the checkout being built changes.
    println!("cargo::rerun-if-env-changed=KUMOCHI_CHECKOUT");
    // Without a commit, builds from different sources would share an id and accept each other.
    let commit = git(manifest, &["rev-parse", "--short=12", "HEAD"])
        .expect("the build id needs git: build from a git checkout with git on PATH");
    // HEAD's reflog changes on every commit and checkout, so the id follows them.
    if let Some(reflog) = git(manifest, &["rev-parse", "--git-path", "logs/HEAD"]) {
        println!("cargo::rerun-if-changed={reflog}");
    }
    println!("cargo::rustc-env=KUMOCHI_COMMIT={commit}");
}
