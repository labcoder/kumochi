use std::path::Path;

use anyhow::{Result, ensure};

pub(crate) fn check(image: &str, listing: &str) -> Result<()> {
    let names: Vec<_> = listing
        .lines()
        .map(str::trim)
        .filter(|line| {
            Path::new(line)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
        })
        .map(str::to_ascii_lowercase)
        .collect();
    ensure!(
        names.iter().any(|name| name == "kernel32.dll"),
        "could not identify {image}'s DLL imports"
    );
    println!("{image} imports: {}", names.join(", "));
    for name in names {
        ensure!(
            !["vcruntime", "msvcp", "ucrtbase", "api-ms-win-crt-"]
                .iter()
                .any(|prefix| name.starts_with(prefix)),
            "{image} imports {name}; link the C runtime statically"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check;

    #[test]
    fn normal_and_delay_loaded_imports_must_not_need_the_redistributable() {
        let imports = "  Section contains the following imports:\r\n    KERNEL32.dll\r\n";
        let delay = "\r\n  Section contains the following delay load imports:\r\n";
        check("app", &format!("{imports}{delay}    d3d12.dll\r\n")).expect("system DLLs only");
        for dll in [
            "VCRUNTIME140.dll",
            "msvcp140_1.DLL",
            "api-ms-win-crt-runtime-l1-1-0.dll",
            "ucrtbase.dll",
        ] {
            for section in ["", delay] {
                let listing = format!("{imports}{section}    {dll}\r\n");
                let error = check("app", &listing).expect_err(dll);
                assert!(
                    error.to_string().contains(&dll.to_ascii_lowercase()),
                    "the error names the import: {error}"
                );
            }
        }
        assert!(check("app", "Summary\n").is_err(), "no import table");
    }
}
