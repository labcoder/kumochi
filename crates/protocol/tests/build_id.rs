//! OSC-1810: a build id describes the checkout that built it, even when worktrees share a target
//! directory and Cargo would otherwise reuse another checkout's build-script output.

#[path = "../../../tests/support/scratch.rs"]
#[expect(
    clippy::print_stderr,
    reason = "the shared fixture reports cleanup failures during unwind"
)]
mod scratch;

use std::fs;
use std::path::Path;
use std::process::Command;

fn run(command: &mut Command) -> String {
    let output = command.output().expect("the command starts");
    assert!(
        output.status.success(),
        "{command:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("utf-8 output")
        .trim()
        .to_owned()
}

fn git(dir: &Path, config: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        // The developer's own config and any hook's git environment stay out of the fixture.
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", config)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE");
    command
}

fn head(dir: &Path, config: &Path) -> String {
    run(git(dir, config).args(["rev-parse", "--short=12", "HEAD"]))
}

/// Builds the fixture crate in `checkout` into the shared `target`, then returns the stamp its
/// binary reports.
fn build(checkout: &Path, target: &Path) -> String {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    run(Command::new(cargo)
        .args(["build", "--offline", "--quiet"])
        .current_dir(checkout.join("crate"))
        .env("CARGO_TARGET_DIR", target)
        // The fixture's own config supplies this; an outer build's value would hide it.
        .env_remove("KUMOCHI_CHECKOUT")
        .env_remove("CARGO_BUILD_TARGET")
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS"));
    let exe = target
        .join("debug")
        .join(format!("build-id-fixture{}", std::env::consts::EXE_SUFFIX));
    run(&mut Command::new(exe))
}

#[test]
fn a_shared_target_dir_never_reuses_another_checkouts_build_id() {
    let scratch = scratch::dir("protocol-build-id");
    let config = scratch.path().join("gitconfig");
    fs::write(&config, "").expect("an empty git config");
    let repo = scratch.path().join("repo");
    fs::create_dir(&repo).expect("the fixture repo");
    run(git(&repo, &config).args(["init", "--quiet"]));
    run(git(&repo, &config).args(["config", "user.name", "Kumochi Test"]));
    run(git(&repo, &config).args(["config", "user.email", "test@example.com"]));
    // The real build script and cargo config, so this test keeps following them.
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR"));
    let checkout = protocol.join("../..");
    fs::create_dir_all(repo.join(".cargo")).expect("the config folder");
    fs::copy(
        checkout.join(".cargo/config.toml"),
        repo.join(".cargo/config.toml"),
    )
    .expect("the cargo config");
    fs::create_dir_all(repo.join("crate/src")).expect("the fixture crate");
    fs::write(
        repo.join("crate/Cargo.toml"),
        "[package]\nname = \"build-id-fixture\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[workspace]\n",
    )
    .expect("the fixture manifest");
    fs::copy(protocol.join("build.rs"), repo.join("crate/build.rs")).expect("the build script");
    fs::write(
        repo.join("crate/src/main.rs"),
        "fn main() { println!(\"{}\", env!(\"KUMOCHI_COMMIT\")); }\n",
    )
    .expect("the fixture binary");
    run(git(&repo, &config).args(["add", "."]));
    run(git(&repo, &config).args(["commit", "--quiet", "-m", "one"]));
    let first = scratch.path().join("first");
    let second = scratch.path().join("second");
    run(git(&repo, &config)
        .args(["worktree", "add", "--quiet", "-b", "first"])
        .arg(&first));
    run(git(&repo, &config)
        .args(["worktree", "add", "--quiet", "-b", "second"])
        .arg(&second));
    fs::write(second.join("second.txt"), "two").expect("a second commit");
    run(git(&second, &config).args(["add", "."]));
    run(git(&second, &config).args(["commit", "--quiet", "-m", "two"]));
    let target = scratch.path().join("target");

    assert_eq!(build(&first, &target), head(&first, &config));
    assert_eq!(
        build(&second, &target),
        head(&second, &config),
        "the shared target dir reused the first checkout's stamp"
    );
    assert_eq!(
        build(&first, &target),
        head(&first, &config),
        "the shared target dir reused the second checkout's stamp"
    );
}
