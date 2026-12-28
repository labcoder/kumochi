//! The check packaging runs before it builds what it ships.

use std::path::Path;

use anyhow::{Result, ensure};

use super::tree;

/// The crates whose `test-support` feature compiles test hooks no shipped build may carry: storage's
/// stall and re-anchor writes, nsh-engine's remove a Direct3D 12 device or fail a visual's waits,
/// and nsh-platform-windows's turns nsh-engine's on.
const HOOKED: [&str; 3] = ["kumochi-storage", "nsh-engine", "nsh-platform-windows"];

/// Cargo's selectors of test, bench and example targets: their dev-dependencies turn those hooks on
/// for the binaries built beside them, which a tree of normal edges doesn't show.
const DEV_TARGETS: [&str; 7] = [
    "--all-targets",
    "--tests",
    "--test",
    "--benches",
    "--bench",
    "--examples",
    "--example",
];

/// A packaging build's Cargo arguments, once the graph they select was checked free of test hooks.
/// Packaging gets its arguments only from [`Shipped::check`], so it can't skip it.
pub(crate) struct Shipped(Vec<&'static str>);

impl Shipped {
    /// Checks what `args` builds: the packages and features they select, on their `--target`.
    pub(crate) fn check(root: &Path, args: Vec<&'static str>) -> Result<Self> {
        ensure!(
            !args.iter().any(|arg| selects_dev_targets(arg)),
            "a packaging build selects only binaries: test, bench and example targets turn test \
             hooks on for them"
        );
        let (target, selection) = tree_selection(&args);
        refuse_test_hooks(root, target, &selection)?;
        Ok(Self(args))
    }

    pub(crate) fn args(&self) -> &[&'static str] {
        &self.0
    }
}

/// The target (`all` when `args` name none) and the `cargo tree` selection of a build's `args`.
fn tree_selection<'a>(args: &[&'a str]) -> (&'a str, Vec<&'a str>) {
    let mut target = "all";
    let mut selection = Vec::new();
    for (at, arg) in args.iter().enumerate() {
        let value = args.get(at + 1).copied();
        match (*arg, value) {
            ("-p" | "--package" | "-F" | "--features", Some(value)) => {
                selection.extend([*arg, value]);
            }
            ("--target", Some(value)) => target = value,
            ("--offline", _) => selection.push(arg),
            _ => {}
        }
    }
    (target, selection)
}

/// Whether `arg` selects test, bench or example targets, alone or as `--test=<name>`.
fn selects_dev_targets(arg: &str) -> bool {
    DEV_TARGETS.iter().any(|selector| {
        arg.strip_prefix(selector)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
    })
}

/// Fails when building `selection` for `target` with no test targets, as packaging does, would
/// compile a [`HOOKED`] crate's test hooks into what it ships. Their own guards key on debug
/// assertions, which a profile override can turn back on; this keys on the resolved features. A
/// tree without storage in it fails too, so a change in `cargo tree`'s output can't pass unread.
fn refuse_test_hooks(root: &Path, target: &str, selection: &[&str]) -> Result<()> {
    let mut args = vec!["--edges", "features,normal,build"];
    args.extend(selection);
    let shipped = tree(root, target, &args)?;
    ensure!(
        shipped
            .lines()
            .any(|line| line.starts_with("kumochi-storage v")),
        "cargo tree listed no kumochi-storage for this build, so its features can't be checked"
    );
    if let Some(line) = shipped.lines().find(|line| carries_test_hooks(line)) {
        anyhow::bail!("{line} would ship in this build: only a dev-dependency may turn it on");
    }
    Ok(())
}

fn carries_test_hooks(line: &str) -> bool {
    HOOKED.iter().any(|name| {
        line.strip_prefix(name)
            .is_some_and(|rest| rest.starts_with(" feature \"test-support\""))
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// The tests' `cargo tree` runs offline, so a cold cache fails here, naming the fix, and not
    /// later as a refusal that looks like the check working.
    fn fetched(root: &Path, target: &str, package: &str) {
        if let Err(err) = super::super::tree(root, target, &["--offline", "--package", package]) {
            panic!("run `cargo fetch --locked` first: {package}'s graph isn't cached ({err:#})");
        }
    }

    /// Offline, so it reads only the host's packages, which `fetched` checks are cached.
    #[test]
    fn packaging_passes_the_shipped_graph_and_would_catch_the_tests_one() {
        use super::super::{MAC, WINDOWS, tree};
        use super::{Shipped, carries_test_hooks};

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask lives inside the workspace");
        let target = if cfg!(windows) { WINDOWS } else { MAC };
        fetched(root, target, "kumochi-brain");
        let build = vec![
            "build",
            "--offline",
            "--target",
            target,
            "-p",
            "kumochi-brain",
        ];
        let shipped = Shipped::check(root, build.clone()).expect("no hooks in the shipped graph");
        assert_eq!(shipped.args(), build);
        let unread = vec![
            "build",
            "--offline",
            "--target",
            target,
            "-p",
            "kumochi-protocol",
        ];
        let unread = Shipped::check(root, unread)
            .err()
            .expect("a tree without storage can't be read, so it fails");
        assert!(
            unread.to_string().contains("listed no kumochi-storage"),
            "{unread:#}"
        );
        // The brain's tests turn the hooks on through a dev-dependency, so the check isn't vacuous.
        let tests = tree(
            root,
            target,
            &[
                "--offline",
                "--edges",
                "features,normal,build,dev",
                "--package",
                "kumochi-brain",
            ],
        )
        .expect("cargo tree");
        assert!(tests.lines().any(carries_test_hooks));
    }

    /// `NativeShell`'s Windows packaging: its bins pass, test targets beside them don't, and
    /// the platform's test hooks are read as hooks.
    #[cfg(windows)]
    #[test]
    fn packaging_refuses_nativeshells_test_hooks_and_test_targets() {
        use super::super::{WINDOWS, tree};
        use super::{Shipped, carries_test_hooks};

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask lives inside the workspace");
        fetched(root, WINDOWS, "kumochi-shell-nsh");
        fetched(root, WINDOWS, "kumochi-brain");
        let bins = vec![
            "build",
            "--offline",
            "--release",
            "--target",
            WINDOWS,
            "--package",
            "kumochi-shell-nsh",
            "--package",
            "kumochi-brain",
            "--bins",
            "--features",
            crate::notices::WINDOWS_SPEECH,
        ];
        Shipped::check(root, bins.clone()).expect("NativeShell's bins pass");
        for selector in ["--all-targets", "--tests", "--test=hosting", "--examples"] {
            let mut mixed = bins.clone();
            mixed.push(selector);
            let refused = Shipped::check(root, mixed)
                .err()
                .unwrap_or_else(|| panic!("{selector} is refused"));
            assert!(
                refused.to_string().contains("selects only binaries"),
                "{refused:#}"
            );
        }
        let mut named = bins;
        named.push("--testing");
        Shipped::check(root, named).expect("only a test-target selector is refused");
        // shell-nsh's tests turn the platform's hooks on through a dev-dependency, and the check
        // would refuse them on a shipped edge.
        let tests = tree(
            root,
            WINDOWS,
            &[
                "--offline",
                "--edges",
                "features,normal,build,dev",
                "--package",
                "kumochi-shell-nsh",
            ],
        )
        .expect("cargo tree");
        for name in ["nsh-engine", "nsh-platform-windows"] {
            assert!(
                tests
                    .lines()
                    .any(|line| carries_test_hooks(line)
                        && line.starts_with(&format!("{name} feature"))),
                "{name}'s hooks are reachable, so the check isn't vacuous"
            );
        }
    }

    #[test]
    fn the_tree_selects_what_each_packaging_build_builds() {
        use super::tree_selection;

        assert_eq!(
            tree_selection(&[
                "build",
                "--locked",
                "--release",
                "--target",
                "x86_64-pc-windows-msvc",
                "--package",
                "kumochi-shell-nsh",
                "--package",
                "kumochi-brain",
                "--bins",
            ]),
            (
                "x86_64-pc-windows-msvc",
                vec![
                    "--package",
                    "kumochi-shell-nsh",
                    "--package",
                    "kumochi-brain"
                ]
            )
        );
        assert_eq!(
            tree_selection(&[
                "build",
                "--locked",
                "--message-format=json-render-diagnostics",
                "-p",
                "kumochi-shell-nsh",
                "-p",
                "kumochi-brain",
                "--features",
                "kumochi-brain/first-light",
            ]),
            (
                "all",
                vec![
                    "-p",
                    "kumochi-shell-nsh",
                    "-p",
                    "kumochi-brain",
                    "--features",
                    "kumochi-brain/first-light"
                ]
            )
        );
        assert_eq!(tree_selection(&["build", "--target"]), ("all", vec![]));
    }
}
