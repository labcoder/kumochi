//! Remove local source roots from packaged programs, not from the private debugger data.

use std::env;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use kumochi_protocol::constants::DOCUMENTS;

fn home() -> Result<PathBuf> {
    env::home_dir()
        .filter(|path| path.is_absolute() && path.parent().is_some())
        .context("cannot determine the build user's home folder")
}

pub(crate) fn config(root: &Path) -> Result<String> {
    let home = home()?;
    let cargo = env::var_os("CARGO_HOME").map_or_else(|| home.join(".cargo"), PathBuf::from);
    let rust = env::var_os("RUSTUP_HOME").map_or_else(|| home.join(".rustup"), PathBuf::from);
    let mut flags = vec!["--remap-path-scope=macro".to_owned()];
    for (from, to) in [
        (home.as_path(), "/build"),
        (root, "/work"),
        (&rust, "/rust"),
        (&cargo, "/cargo"),
    ] {
        let path = std::path::absolute(from)?;
        let path = path.to_str().context("build path is not UTF-8")?;
        flags.push(format!("--remap-path-prefix={path}={to}"));
    }
    // Add to target flags instead of replacing them: Windows needs its static CRT.
    Ok(format!(
        "target.'cfg(all())'.rustflags={}",
        serde_json::to_string(&flags)?
    ))
}

pub(crate) fn check(
    programs: impl IntoIterator<Item = impl AsRef<Path>>,
    documents: &Path,
    build_args: &[&str],
) -> Result<u64> {
    let mut installed = 0;
    for program in programs {
        installed += check_file(program.as_ref())?;
    }
    for (_, name) in DOCUMENTS {
        installed += check_file(&documents.join(name))?;
    }
    checked_core_bytes(installed, build_args)
}

fn checked_core_bytes(bytes: u64, build_args: &[&str]) -> Result<u64> {
    const LIMIT: u64 = 50_000_000;
    // Keep the core's headroom: with speech, Windows grew about 13.55 MB over the 47,375,560-byte dry run.
    const WINDOWS_SPEECH_BYTES: u64 = 14_000_000;
    let limit = if build_args.contains(&crate::notices::WINDOWS_SPEECH) {
        LIMIT + WINDOWS_SPEECH_BYTES
    } else {
        LIMIT
    };
    ensure!(
        bytes < limit,
        "installed core is {bytes} bytes; it must be under {limit} bytes"
    );
    Ok(bytes)
}

pub(crate) fn check_file(file: &Path) -> Result<u64> {
    let home = home()?;
    let home = home.to_str().context("home path is not UTF-8")?;
    let name = file.file_name().context("missing shipped file name")?;
    let data = std::fs::read(file).with_context(|| format!("checking {}", name.display()))?;
    let count = occurrences(&data, home);
    ensure!(count == 0, "{}: home path matches: {count}", name.display());
    Ok(u64::try_from(data.len())?)
}

fn occurrences(data: &[u8], home: &str) -> usize {
    let folder = home.trim_end_matches(['/', '\\']).replace('\\', "/");
    let wide: Vec<_> = folder.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let matches = |needle: &[u8]| {
        data.windows(needle.len())
            .enumerate()
            .filter(|(at, bytes)| {
                matches!(data.get(at + needle.len()), None | Some(b'/' | b'\\' | 0))
                    && bytes
                        .iter()
                        .zip(needle)
                        .all(|(a, b)| a.eq_ignore_ascii_case(b) || (*a == b'\\' && *b == b'/'))
            })
            .count()
    };
    matches(folder.as_bytes()) + matches(&wide)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installed_core_must_be_under_50_million_bytes() {
        assert_eq!(
            super::checked_core_bytes(49_999_999, &[]).unwrap(),
            49_999_999
        );
        for bytes in [50_000_000, 50_000_001] {
            let error = super::checked_core_bytes(bytes, &[]).unwrap_err();
            assert!(error.to_string().contains(&bytes.to_string()));
        }
    }

    #[test]
    fn only_windows_speech_gets_room_for_the_linked_engine() {
        let mac = ["--features", crate::notices::MAC_BETA_FEATURE];
        let speech = ["--features", crate::notices::WINDOWS_SPEECH];
        assert!(checked_core_bytes(50_000_000, &mac).is_err());
        assert_eq!(checked_core_bytes(63_999_999, &speech).unwrap(), 63_999_999);
        assert!(checked_core_bytes(64_000_000, &speech).is_err());
    }

    #[test]
    fn only_complete_home_paths_count_in_narrow_and_wide_data() {
        let mut bytes =
            b"\xffC:/Users/Example/project\0example c:\\users\\example2\\lib\0".to_vec();
        bytes.extend(
            r"c:\users\example\source"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        assert_eq!(occurrences(&bytes, r"C:\Users\Example"), 2);
        assert_eq!(
            occurrences(
                b"/Users/dev\\src /Users/developer/src dev /Users/dev\0",
                "/Users/dev"
            ),
            2
        );
    }

    #[test]
    fn a_notice_blocks_packaging_without_printing_the_matched_path() {
        let root = crate::scratch::dir("release-paths");
        let exe = root.join("program");
        std::fs::write(&exe, b"program").unwrap();
        for (_, name) in DOCUMENTS {
            std::fs::write(root.join(name), b"notice").unwrap();
        }
        assert_eq!(
            check([&exe, &exe], root.path(), &[]).unwrap(),
            14 + 6 * u64::try_from(DOCUMENTS.len()).unwrap()
        );
        let helper = root.join("helper");
        let programs = [&exe, &exe, &helper];
        assert!(check(programs, root.path(), &[]).is_err());
        std::fs::write(&helper, b"helper").unwrap();
        assert_eq!(
            check(programs, root.path(), &[]).unwrap(),
            20 + 6 * u64::try_from(DOCUMENTS.len()).unwrap()
        );
        let doc = DOCUMENTS[0].1;
        let path = home().unwrap().join("private-marker");
        std::fs::write(root.join(doc), path.as_os_str().as_encoded_bytes()).unwrap();
        let error = check([&exe, &exe], root.path(), &[]).unwrap_err();
        assert_eq!(error.to_string(), format!("{doc}: home path matches: 1"));
    }
}
