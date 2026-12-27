use anyhow::{Result, ensure};

pub(crate) fn check(image: &str, listing: &str) -> Result<()> {
    let names: Vec<_> = listing
        .lines()
        .map(|line| line.trim().to_ascii_lowercase())
        .filter(|line| line.ends_with(".dll"))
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
        let imports = "  Section contains the following imports:\r\n    KERNEL32.dll\r\n\
                       \n  Section contains the following delay load imports:\r\n";
        check("app", &format!("{imports}    d3d12.dll\r\n")).expect("system DLLs only");
        for dll in [
            "VCRUNTIME140.dll",
            "msvcp140_1.DLL",
            "api-ms-win-crt-runtime-l1-1-0.dll",
            "ucrtbase.dll",
        ] {
            let error = check("app", &format!("{imports}    {dll}\r\n")).expect_err(dll);
            assert!(
                error.to_string().contains(&dll.to_ascii_lowercase()),
                "the error names the import: {error}"
            );
        }
        assert!(check("app", "Summary\n").is_err(), "no import table");
    }
}
