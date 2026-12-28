use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use anyhow::{Context as _, Result, ensure};
use serde_json::Value;

use super::{
    MAC_BETA_FEATURE, MAC_BETA_SPEECH, MAC_PICTURE_FEATURE, SHIPPED_PACKAGES, SPEECH_LIBRARIES,
    WINDOWS_SPEECH,
};
use crate::check_core::{MAC, WINDOWS};

pub(super) fn packages(root: &Path) -> Result<Vec<Value>> {
    let mut beta = format!("{MAC_BETA_FEATURE},{MAC_PICTURE_FEATURE}");
    if MAC_BETA_SPEECH {
        beta.push(',');
        beta.push_str(SPEECH_LIBRARIES);
    }
    let targets = [(WINDOWS, WINDOWS_SPEECH), (MAC, beta.as_str())];
    let [windows, mac] = targets.map(|(target, feature)| metadata(root, target, feature));
    let (windows, mac) = (windows?, mac?);
    let mut union: BTreeMap<_, Value> = BTreeMap::new();
    for ((target, feature), (metadata, host_metadata)) in targets
        .into_iter()
        .zip([(&windows, &mac), (&mac, &windows)])
    {
        for package in target_packages(root, target, feature, metadata, host_metadata)
            .with_context(|| format!("selecting packages for {target}"))?
        {
            let (name, version) = identity(&package)?;
            let entry = union.entry((name.to_owned(), version.to_owned()));
            if let std::collections::btree_map::Entry::Occupied(prior) = &entry {
                ensure!(
                    prior.get()["id"] == package["id"],
                    "ambiguous package source for {name} {version}"
                );
            }
            entry.or_insert(package);
        }
    }
    Ok(union.into_values().collect())
}

fn metadata(root: &Path, target: &str, feature: &str) -> Result<Value> {
    let metadata = cargo(
        root,
        [
            "metadata",
            "--locked",
            "--format-version",
            "1",
            "--filter-platform",
            target,
            "--features",
            feature,
        ],
    )?;
    serde_json::from_str(&metadata).with_context(|| format!("reading metadata for {target}"))
}

fn target_packages(
    root: &Path,
    target: &str,
    feature: &str,
    metadata: &Value,
    host_metadata: &Value,
) -> Result<Vec<Value>> {
    let tree = |edges| {
        cargo(
            root,
            ["tree", "--locked", "--target", target]
                .into_iter()
                .chain(SHIPPED_PACKAGES.into_iter().flat_map(|name| ["-p", name]))
                .chain(["--features", feature])
                .chain(["--edges", edges, "--prefix", "none", "--format", "{p}"]),
        )
    };
    select(
        metadata,
        host_metadata,
        &tree("normal")?,
        &tree("normal,no-proc-macro")?,
    )
}

fn cargo<'a>(root: &Path, args: impl IntoIterator<Item = &'a str>) -> Result<String> {
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(args)
        .args(cfg!(test).then_some("--offline"))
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

fn identity(package: &Value) -> Result<(&str, &str)> {
    Ok((
        package["name"].as_str().context("package name missing")?,
        package["version"].as_str().context("version missing")?,
    ))
}

fn select(
    metadata: &Value,
    host_metadata: &Value,
    tree: &str,
    target_only: &str,
) -> Result<Vec<Value>> {
    let packages = metadata["packages"]
        .as_array()
        .context("missing packages")?;
    let members = metadata["workspace_members"]
        .as_array()
        .context("missing workspace members")?;
    let host_packages = host_metadata["packages"]
        .as_array()
        .context("missing packages for the other build host")?;
    let mut indexed: BTreeMap<_, BTreeMap<_, _>> = BTreeMap::new();
    for package in packages.iter().chain(host_packages) {
        indexed.entry(identity(package)?).or_default().insert(
            package["id"].as_str().context("package id missing")?,
            package,
        );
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
        let (&id, &package) = matches.first_key_value().context("unknown dependency")?;
        if !members.contains(&package["id"]) && ids.insert(id) {
            selected.push(package.clone());
        }
    }
    let target_only = rows(target_only).collect::<Result<BTreeSet<_>>>()?;
    let mut host = BTreeSet::new();
    for package in packages {
        let id = package["id"].as_str().context("package id missing")?;
        if ids.contains(id) && !target_only.contains(&identity(package)?) {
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

/// `cargo tree` resolves proc-macro dependencies for the current host. The target-filtered
/// metadata supplies the cfg-gated edges for the shipping host instead. Follow those edges from
/// the host-only packages and every edge from what they reach. Following ungated edges from
/// the initial set would admit unrelated workspace features unified by `cargo metadata`.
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
    #[ignore = "needs both targets' Cargo sources cached; run cargo test -p xtask shipped_graph_covers_both_release_targets -- --ignored"]
    fn shipped_graph_covers_both_release_targets() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let selected = packages(root).unwrap();
        for name in ["nsh-platform-windows", "nsh-platform-macos", "objc2"] {
            assert!(
                selected.iter().any(|package| package["name"] == name),
                "{name}"
            );
        }
    }

    #[test]
    fn tree_selection_excludes_members_deduplicates_and_rejects_invalid_rows() {
        let metadata = json!({"workspace_members":["own"], "packages":[
            {"id":"own","name":"kumochi-shell-nsh","version":"1.0.0"},
            {"id":"normal","name":"normal","version":"1.0.0"},
            {"id":"dev","name":"dev","version":"1.0.0"},
            {"id":"build","name":"build","version":"1.0.0"},
            {"id":"optional","name":"proptest","version":"1.0.0"}
        ], "resolve":{"nodes":[]}});
        let select = |tree| select(&metadata, &metadata, tree, tree);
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
        let error = super::select(&ambiguous, &metadata, "normal v1.0.0\n", "")
            .expect_err("ambiguous origin");
        let diagnostic = error.to_string();
        assert!(
            diagnostic.contains("normal") && diagnostic.contains("1.0.0"),
            "{diagnostic}"
        );
    }

    #[test]
    fn a_mac_tree_on_windows_can_name_dependencies_only_the_host_metadata_knows() {
        let mac = json!({"workspace_members": [], "packages": [
            {"id":"macro","name":"macro","version":"1.0.0"}
        ], "resolve":{"nodes":[]}});
        let windows = json!({"packages":[
            {"id":"win-util","name":"win-util","version":"1.0.0"},
            {"id":"unrelated","name":"unrelated","version":"1.0.0"}
        ]});
        let names: Vec<_> = select(
            &mac,
            &windows,
            "macro v1.0.0 (proc-macro)\nwin-util v1.0.0\n",
            "",
        )
        .unwrap()
        .into_iter()
        .map(|package| package["name"].as_str().unwrap().to_owned())
        .collect();
        assert_eq!(names, ["macro", "win-util"]);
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
        let names: Vec<_> = select(
            &metadata,
            &metadata,
            tree,
            "kumochi-shell-nsh v1.0.0\nnormal v1.0.0\n",
        )
        .unwrap()
        .iter()
        .map(|package| package["name"].as_str().unwrap().to_owned())
        .collect();
        assert_eq!(names, ["host-leaf", "host-only", "macro", "normal"]);
    }
}
