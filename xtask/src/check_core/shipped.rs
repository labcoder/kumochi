//! The check packaging runs before it builds what it ships.

use std::path::Path;

use anyhow::{Result, ensure};

use super::tree;

/// A packaging build's Cargo arguments, once the graph they select was checked free of storage's
/// test hooks. Packaging gets its arguments only from [`Shipped::check`], so it can't skip it.
pub(crate) struct Shipped(Vec<&'static str>);

impl Shipped {
    /// Checks what `args` builds: the packages and features they select, on their `--target`.
    pub(crate) fn check(root: &Path, args: Vec<&'static str>) -> Result<Self> {
        let (target, selection) = tree_selection(&args);
        refuse_storage_hooks(root, target, &selection)?;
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

/// Fails when building `selection` for `target` with no test targets, as packaging does, would
/// compile storage's test hooks into what it ships. Storage's own guard keys on debug assertions,
/// which a profile override can turn back on; this keys on the resolved features. A tree without
/// storage in it fails too, so a change in `cargo tree`'s output can't pass unread.
fn refuse_storage_hooks(root: &Path, target: &str, selection: &[&str]) -> Result<()> {
    let mut args = vec!["--edges", "features,normal,build"];
    args.extend(selection);
    let shipped = tree(root, target, &args)?;
    ensure!(
        shipped
            .lines()
            .any(|line| line.starts_with("kumochi-storage v")),
        "cargo tree listed no kumochi-storage for this build, so its features can't be checked"
    );
    ensure!(
        !shipped.lines().any(carries_storage_hooks),
        "kumochi-storage's test-support would ship in this build: only a dev-dependency may turn \
         it on"
    );
    Ok(())
}

fn carries_storage_hooks(line: &str) -> bool {
    line.starts_with("kumochi-storage feature \"test-support\"")
}

#[cfg(test)]
mod tests {
    /// Offline, so it reads only the host's packages, which this test build already fetched.
    #[test]
    fn packaging_passes_the_shipped_graph_and_would_catch_the_tests_one() {
        use super::super::{MAC, WINDOWS, tree};
        use super::{Shipped, carries_storage_hooks};

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask lives inside the workspace");
        let target = if cfg!(windows) { WINDOWS } else { MAC };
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
        assert!(
            Shipped::check(root, unread).is_err(),
            "a tree without storage can't be read, so it fails"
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
        assert!(tests.lines().any(carries_storage_hooks));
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
                "kumochi-shell",
                "--package",
                "kumochi-brain",
                "--bins",
            ]),
            (
                "x86_64-pc-windows-msvc",
                vec!["--package", "kumochi-shell", "--package", "kumochi-brain"]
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
