use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use anyhow::{Context as _, Result, ensure};
use serde_json::Value;

use super::SHIPPED_PACKAGES;

const WINDOWS: &str = "x86_64-pc-windows-msvc";

pub(super) fn packages(root: &Path) -> Result<Vec<Value>> {
    let metadata = cargo(
        root,
        [
            "metadata",
            "--locked",
            "--format-version",
            "1",
            "--filter-platform",
            WINDOWS,
        ],
    )?;
    let metadata: Value = serde_json::from_str(&metadata)?;
    let tree = |edges| {
        cargo(
            root,
            ["tree", "--locked", "--target", WINDOWS]
                .into_iter()
                .chain(SHIPPED_PACKAGES.into_iter().flat_map(|name| ["-p", name]))
                .chain(["--edges", edges, "--prefix", "none", "--format", "{p}"]),
        )
    };
    select(&metadata, &tree("normal")?, &tree("normal,no-proc-macro")?)
}

fn cargo<'a>(root: &Path, args: impl IntoIterator<Item = &'a str>) -> Result<String> {
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(args)
        .env_remove("CARGO_MANIFEST_DIR")
        .current_dir(root)
        .output()
        .context("running Cargo for the shipped dependency closure")?;
    ensure!(
        output.status.success(),
        "Cargo dependency inspection failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim_end()
    );
    Ok(String::from_utf8(output.stdout)?)
}

fn select(metadata: &Value, tree: &str, target_only: &str) -> Result<Vec<Value>> {
    let packages = metadata["packages"]
        .as_array()
        .context("missing packages")?;
    let members = metadata["workspace_members"]
        .as_array()
        .context("missing workspace members")?;
    let mut indexed: BTreeMap<(&str, &str), Vec<&Value>> = BTreeMap::new();
    for package in packages {
        indexed
            .entry((
                package["name"].as_str().context("package name missing")?,
                package["version"].as_str().context("version missing")?,
            ))
            .or_default()
            .push(package);
    }
    let mut ids = BTreeSet::new();
    let mut selected = Vec::new();
    for line in rows(tree) {
        let (name, version) = line?;
        let matches = indexed
            .get(&(name, version))
            .context("unknown dependency")?;
        ensure!(
            matches.len() == 1,
            "ambiguous package source for {name} {version}"
        );
        let package = matches[0];
        if !members.contains(&package["id"]) && ids.insert(package["id"].as_str().context("id")?) {
            selected.push(package.clone());
        }
    }
    let target_only = rows(target_only).collect::<Result<BTreeSet<_>>>()?;
    let mut host = BTreeSet::new();
    for package in packages {
        let id = package["id"].as_str().context("package id missing")?;
        let name = package["name"].as_str().context("package name missing")?;
        let version = package["version"].as_str().context("version missing")?;
        if ids.contains(id) && !target_only.contains(&(name, version)) {
            host.insert(id);
        }
    }
    let extra = host_side(metadata, &ids, host)?;
    for package in packages {
        if package["id"].as_str().is_some_and(|id| extra.contains(id)) {
            selected.push(package.clone());
        }
    }
    ensure!(!selected.is_empty(), "empty shipped dependency closure");
    selected.sort_by_key(|package| {
        (
            package["name"].as_str().unwrap_or_default().to_owned(),
            package["version"].as_str().unwrap_or_default().to_owned(),
        )
    });
    Ok(selected)
}

fn rows(tree: &str) -> impl Iterator<Item = Result<(&str, &str)>> {
    tree.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let mut fields = line.split_whitespace();
            let name = fields.next().context("empty dependency row")?;
            let version = fields
                .next()
                .and_then(|value| value.strip_prefix('v'))
                .context("invalid dependency version")?;
            Ok((name, version))
        })
}

/// Dependencies of the selected packages that exist only on the Windows build host. `cargo tree`
/// resolves the host-side edges of proc-macro crates for the machine it runs on, so a Mac or
/// Linux host drops dependencies gated on `cfg(windows)`. Cargo's Windows-filtered resolve
/// evaluates every edge for Windows whatever the host: follow its cfg-gated edges from the
/// selected packages, and every edge from what they reach. That resolve unifies features across
/// the whole workspace, so the caller keeps only what the shipped roots reach on some platform.
fn host_side<'a>(
    metadata: &'a Value,
    selected: &BTreeSet<&'a str>,
    host: BTreeSet<&'a str>,
) -> Result<BTreeSet<&'a str>> {
    let mut edges = BTreeMap::new();
    for node in metadata["resolve"]["nodes"]
        .as_array()
        .context("missing resolve nodes")?
    {
        edges.insert(
            node["id"].as_str().context("missing node id")?,
            node["deps"].as_array().context("missing node deps")?,
        );
    }
    let mut found = BTreeSet::new();
    let mut pending: Vec<(&str, bool)> = host.into_iter().map(|id| (id, false)).collect();
    while let Some((id, all_edges)) = pending.pop() {
        for dep in edges.get(id).into_iter().flat_map(|deps| deps.iter()) {
            let normal: Vec<_> = dep["dep_kinds"]
                .as_array()
                .context("missing dependency kinds")?
                .iter()
                .filter(|kind| kind["kind"].is_null())
                .collect();
            let gated = normal.iter().all(|kind| !kind["target"].is_null());
            let pkg = dep["pkg"].as_str().context("missing dependency id")?;
            if !normal.is_empty()
                && (all_edges || gated)
                && !selected.contains(pkg)
                && found.insert(pkg)
            {
                pending.push((pkg, true));
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tree_selection_excludes_members_deduplicates_and_rejects_invalid_rows() {
        let metadata = json!({"workspace_members":["own"], "packages":[
            {"id":"own","name":"kumochi-shell-nsh","version":"1.0.0"},
            {"id":"normal","name":"normal","version":"1.0.0"},
            {"id":"dev","name":"dev","version":"1.0.0"},
            {"id":"build","name":"build","version":"1.0.0"},
            {"id":"optional","name":"proptest","version":"1.0.0"}
        ], "resolve":{"nodes":[]}});
        let select = |tree| select(&metadata, tree, tree);
        assert_eq!(
            select("kumochi-shell-nsh v1.0.0\nnormal v1.0.0\nnormal v1.0.0 (*)\n").unwrap(),
            vec![json!({"id":"normal","name":"normal","version":"1.0.0"})]
        );
        assert!(select("unknown v1.0.0\n").is_err());
        assert!(select("normal\n").is_err());
        assert!(select("").is_err());
        let mut ambiguous = metadata.clone();
        ambiguous["packages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"another-source","name":"normal","version":"1.0.0"}));
        let error = super::select(&ambiguous, "normal v1.0.0\n", "").expect_err("ambiguous origin");
        let diagnostic = error.to_string();
        assert!(
            diagnostic.contains("normal") && diagnostic.contains("1.0.0"),
            "{diagnostic}"
        );
    }

    #[test]
    fn a_host_resolved_tree_gains_the_windows_gated_dependencies_of_proc_macros() {
        let edge = |pkg, target: Value| json!({"pkg": pkg, "dep_kinds": [{"kind": null, "target": target}]});
        let plain = Value::Null;
        let windows = json!("cfg(windows)");
        let metadata = json!({"workspace_members":["own"], "packages":[
            {"id":"own","name":"kumochi-shell-nsh","version":"1.0.0"},
            {"id":"normal","name":"normal","version":"1.0.0"},
            {"id":"macro","name":"macro","version":"1.0.0"},
            {"id":"host-only","name":"host-only","version":"1.0.0"},
            {"id":"host-leaf","name":"host-leaf","version":"1.0.0"},
            {"id":"feature-only","name":"feature-only","version":"1.0.0"},
            {"id":"build-only","name":"build-only","version":"1.0.0"},
            {"id":"dev-only","name":"dev-only","version":"1.0.0"},
            {"id":"target-extra","name":"target-extra","version":"1.0.0"}
        ], "resolve":{"nodes":[
            {"id":"own","deps":[edge("normal", plain.clone()), edge("macro", plain.clone())]},
            {"id":"normal","deps":[edge("target-extra", windows.clone())]},
            {"id":"macro","deps":[
                edge("host-only", windows),
                edge("feature-only", plain.clone()),
                {"pkg":"build-only","dep_kinds":[{"kind":"build","target":"cfg(windows)"}]},
                {"pkg":"dev-only","dep_kinds":[{"kind":"dev","target":"cfg(windows)"}]}
            ]},
            {"id":"host-only","deps":[edge("host-leaf", plain)]}
        ]}});
        let tree = "kumochi-shell-nsh v1.0.0\nnormal v1.0.0\nmacro v1.0.0 (proc-macro)\n";
        let names: Vec<_> = select(&metadata, tree, "kumochi-shell-nsh v1.0.0\nnormal v1.0.0\n")
            .unwrap()
            .iter()
            .map(|package| package["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["host-leaf", "host-only", "macro", "normal"]);
    }
}
