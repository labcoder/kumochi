use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::notices::{SHIPPED_PACKAGES, WINDOWS_SPEECH};
use anyhow::{Context as _, Result, bail, ensure};
use kumochi_protocol::constants::{
    BRAIN_EXE, CHECK_ARG, CHECK_OK, COPYRIGHT, DISPLAY_NAME, DOCUMENTS, FORGET_CONTAINERS_ARG,
    GATE_EDITION, NSH_SHELL_EXE, ProductIdentity, SETUP_UPDATE_FLAG, SHELL_AFTER_UPDATE, SHELL_EXE,
    UNINSTALL_ARG, UNINSTALL_DELETE, UNINSTALL_DONE, UNINSTALL_KEEP, UNINSTALL_OPEN,
    UNINSTALL_OTHERS, UNINSTALL_OWED, UPDATE_INSTALL_ARG,
};
use kumochi_protocol::voice::VoicePart;

const TARGET: &str = "x86_64-pc-windows-msvc";
const NSIS_VERSION: &[u8] = b"v3.13";

/// Each image's name as built and the name it's staged under: the brain admits only a shell named
/// `SHELL_EXE`.
const IMAGES: [(&str, &str); 2] = [(NSH_SHELL_EXE, SHELL_EXE), (BRAIN_EXE, BRAIN_EXE)];

pub(crate) fn run(args: impl Iterator<Item = String>) -> Result<()> {
    let output = parse(args)?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .context("xtask lives inside the workspace")?;
    crate::voice_engine::run(std::iter::once("verify".to_owned())).context(
        "run cargo xtask voice-engine build in the x64 developer prompt before packaging",
    )?;
    let version = Command::new("makensis.exe")
        .arg("/VERSION")
        .output()
        .context("put the standalone NSIS 3.13 compiler on PATH")?;
    ensure!(
        version.status.success() && version.stdout == NSIS_VERSION,
        "package-windows requires NSIS 3.13"
    );
    fs::create_dir(&output)
        .with_context(|| format!("creating new directory {}", output.display()))?;
    let sizes = package(root, &output).with_context(|| {
        format!(
            "{} was left incomplete; use a new output directory to retry",
            output.display()
        )
    })?;
    println!("{}:", output.display());
    println!("  Setup download     {:>11} bytes", sizes.setup);
    println!("  installed core     {:>11} bytes", sizes.installed);
    println!("  voice-input model  {:>11} bytes", sizes.voice_models);
    Ok(())
}

/// What a package costs a user, in bytes: the Setup they download, the files it copies, and the
/// pinned speech input model, which Setup doesn't carry.
struct Sizes {
    setup: u64,
    installed: u64,
    voice_models: u64,
}

/// `<new-output-dir>`.
fn parse(args: impl Iterator<Item = String>) -> Result<PathBuf> {
    match args.collect::<Vec<_>>().as_slice() {
        [output] if !output.starts_with("--") => Ok(output.into()),
        _ => bail!("package-windows takes one new output directory"),
    }
}

fn package(root: &Path, output: &Path) -> Result<Sizes> {
    let symbols = crate::symbols::create(output)?;
    let mut args = vec!["build", "--locked", "--release", "--target", TARGET];
    args.extend(
        SHIPPED_PACKAGES
            .into_iter()
            .flat_map(|name| ["--package", name]),
    );
    args.extend(["--bins", "--features", WINDOWS_SPEECH]);
    let shipped = crate::check_core::shipped::Shipped::check(root, args)?;
    let cache = root.join("target/package-windows-build");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(cargo)
        .current_dir(root)
        .args(shipped.args())
        .args(crate::symbols::PROFILE)
        .arg("--config")
        .arg(crate::release_paths::config(root)?)
        .arg("--target-dir")
        .arg(&cache)
        .status()
        .context("running the Windows release build")?;
    ensure!(status.success(), "Windows release build failed: {status}");
    let images = cache.join(TARGET).join("release");
    let staged = stage(&images, root, output, shipped.args())?;
    let dumpbin = dumpbin()?;
    for (_, name) in IMAGES {
        let listing = Command::new(&dumpbin)
            .args(["/nologo", "/imports"])
            .arg(output.join(name))
            .output()
            .with_context(|| format!("reading {name}'s imports with dumpbin"))?;
        ensure!(listing.status.success(), "dumpbin failed for {name}");
        crate::windows_imports::check(name, &String::from_utf8_lossy(&listing.stdout))?;
    }
    let pairs = IMAGES.map(|(built, name)| (images.join(built), output.join(name)));
    crate::symbols::archive(&symbols, pairs)?;
    println!("keep the .symbols folder beside the output on this machine");

    let icon = cache.join("setup.ico");
    fs::write(&icon, setup_icon(root)?).context("writing Setup's icon")?;
    let installer = format!("{DISPLAY_NAME}-Setup.exe");
    let status = Command::new("makensis.exe")
        .current_dir(output)
        .args(["/NOCONFIG", "/NOCD", "/WX", "/V2"])
        .arg(format!("/DPRODUCT_NAME={DISPLAY_NAME}"))
        .arg(format!("/DSETUP_EXE={installer}"))
        .arg(format!("/DSHELL_EXE={SHELL_EXE}"))
        .arg(format!("/DBRAIN_EXE={BRAIN_EXE}"))
        .arg(format!("/DFORGET_CONTAINERS_ARG={FORGET_CONTAINERS_ARG}"))
        .arg(format!("/DUNINSTALL_ARG={UNINSTALL_ARG}"))
        .arg(format!("/DUNINSTALL_KEEP={UNINSTALL_KEEP}"))
        .arg(format!("/DUNINSTALL_DELETE={UNINSTALL_DELETE}"))
        .arg(format!("/DUNINSTALL_OPEN={UNINSTALL_OPEN}"))
        .arg(format!("/DUNINSTALL_OTHERS={UNINSTALL_OTHERS}"))
        .arg(format!("/DUNINSTALL_OWED={UNINSTALL_OWED}"))
        .arg(format!("/DUNINSTALL_DONE={UNINSTALL_DONE}"))
        .arg(format!("/DSETUP_UPDATE_FLAG={SETUP_UPDATE_FLAG}"))
        .arg(format!("/DSHELL_AFTER_UPDATE={SHELL_AFTER_UPDATE}"))
        .arg(format!("/DCHECK_ARG={CHECK_ARG}"))
        .arg(format!("/DCHECK_OK={CHECK_OK}"))
        .arg(format!("/DUPDATE_INSTALL_ARG={UPDATE_INSTALL_ARG}"))
        .arg(format!("/DPAYLOAD_BYTES={staged}"))
        .arg(format!("/DCOPYRIGHT={COPYRIGHT}"))
        .arg(format!("/DVERSION={}", env!("CARGO_PKG_VERSION")))
        .arg(format!(
            "/DFILE_VERSION={}.{}.{}.0",
            env!("CARGO_PKG_VERSION_MAJOR"),
            env!("CARGO_PKG_VERSION_MINOR"),
            env!("CARGO_PKG_VERSION_PATCH"),
        ))
        .arg(format!(
            "/DAPP_ID={}",
            ProductIdentity::RELEASE.shell_app_id
        ))
        .arg(format!("/DICON={}", icon.display()))
        .arg(format!(
            "/DPICTURES={}",
            root.join("assets").join("setup").display()
        ))
        .arg(root.join("xtask/windows/installer.nsi"))
        .status()
        .context("running the NSIS compiler")?;
    ensure!(status.success(), "NSIS compiler failed: {status}");
    crate::release_paths::check_file(&output.join(&installer))?;
    Ok(Sizes {
        setup: fs::metadata(output.join(installer))?.len(),
        installed: staged,
        voice_models: VoicePart::SpeechInput.files().map(|file| file.bytes).sum(),
    })
}

pub(crate) fn copy_symbols(built: &Path, exe: &Path) -> Result<(String, String)> {
    use crate::platform::symbol_index;

    let image = symbol_index(exe)?;
    let end = image
        .pdbfile
        .iter()
        .position(|&c| c == 0)
        .context("unterminated PDB name")?;
    let name = String::from_utf16(&image.pdbfile[..end])?;
    let expected = built
        .with_extension("pdb")
        .file_name()
        .context("missing PDB name")?
        .to_string_lossy()
        .replace('-', "_");
    ensure!(
        name == expected,
        "expected only Cargo's PDB basename in the executable"
    );
    let saved = exe.with_file_name(&name);
    fs::copy(built.with_file_name(name), &saved).context("saving Cargo's PDB")?;
    let pdb = symbol_index(&saved)?;
    ensure!(
        image.guid.to_u128() != 0 && image.age != 0,
        "missing CodeView identity"
    );
    Ok([image, pdb]
        .map(|index| format!("{:032X}-{} ({TARGET})", index.guid.to_u128(), index.age))
        .into())
}

fn dumpbin() -> Result<PathBuf> {
    let programs = std::env::var_os("ProgramFiles(x86)").context("missing ProgramFiles(x86)")?;
    let vswhere = Path::new(&programs).join(r"Microsoft Visual Studio\Installer\vswhere.exe");
    let tools = Command::new(vswhere)
        .args([
            "-utf8",
            "-latest",
            "-products",
            "*",
            "-requires",
            "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            "-find",
            r"VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe",
        ])
        .output()
        .context("locating MSVC with vswhere")?;
    ensure!(tools.status.success(), "vswhere failed");
    let path = std::str::from_utf8(&tools.stdout)?
        .lines()
        .next()
        .context("no x64 dumpbin in the Visual C++ build tools")?;
    Ok(PathBuf::from(path))
}

/// Stages what Setup installs into `output` and returns its bytes.
fn stage(images: &Path, root: &Path, output: &Path, build_args: &[&str]) -> Result<u64> {
    for (built, name) in IMAGES {
        let bytes = fs::read(images.join(built)).with_context(|| format!("reading {built}"))?;
        ensure!(
            is_release(&bytes),
            "{built} is not a release-identity image"
        );
        fs::write(output.join(name), bytes).with_context(|| format!("staging {built}"))?;
    }
    for (source, shipped) in DOCUMENTS {
        fs::copy(root.join(source), output.join(shipped))
            .with_context(|| format!("staging {source}"))?;
    }
    crate::release_paths::check(
        IMAGES.map(|(_, name)| output.join(name)),
        output,
        build_args,
    )
}

/// The app's icon as the `.ico` NSIS takes: a directory of sizes, then each PNG as it is.
fn setup_icon(root: &Path) -> Result<Vec<u8>> {
    const SIZES: [u16; 8] = [16, 20, 24, 32, 40, 48, 64, 256];
    let mut directory = [0, 1, 8].map(u16::to_le_bytes).concat();
    let mut images = Vec::new();
    for size in SIZES {
        let name = format!("assets/icon/app-{size}.png");
        let png = fs::read(root.join(&name)).with_context(|| format!("reading {name}"))?;
        // A 256 px image's width and height are written as 0.
        let side = u8::try_from(size).unwrap_or(0);
        directory.extend([side, side, 0, 0]);
        directory.extend([1u16, 32].map(u16::to_le_bytes).concat());
        directory.extend(u32::try_from(png.len())?.to_le_bytes());
        let offset = 6 + 16 * SIZES.len() + images.len();
        directory.extend(u32::try_from(offset)?.to_le_bytes());
        images.extend(png);
    }
    directory.extend(images);
    Ok(directory)
}

fn is_release(bytes: &[u8]) -> bool {
    let contains = |needle: &str| {
        bytes
            .windows(needle.len())
            .any(|part| part == needle.as_bytes())
    };
    contains(ProductIdentity::RELEASE.instance_service)
        && !contains(ProductIdentity::DEV.instance_service)
        && !contains(ProductIdentity::GATE.instance_service)
        && !contains(GATE_EDITION)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use kumochi_protocol::message::Category;

    use super::{
        BRAIN_EXE, DOCUMENTS, NSH_SHELL_EXE, SHELL_EXE, is_release, parse, setup_icon, stage,
    };

    const LOOK: &str = include_str!("../windows/look.nsh");

    #[test]
    fn packaging_takes_one_new_output_directory_and_no_shell_choice() {
        let parsed = |args: &[&str]| {
            parse(args.iter().map(ToString::to_string)).map_err(|error| error.to_string())
        };
        assert_eq!(parsed(&["out"]), Ok(PathBuf::from("out")));
        let refusal = "package-windows takes one new output directory";
        for refused in [
            &[][..],
            &["--shell"],
            &["out", "other"],
            &["--shell", "nsh", "out"],
        ] {
            assert_eq!(parsed(refused), Err(refusal.to_owned()), "{refused:?}");
        }
    }

    /// Setup installs and removes each document under the name it's staged and opened by.
    #[test]
    fn the_installer_carries_each_document_by_its_shipped_name() {
        let script = include_str!("../windows/installer.nsi");
        for (_, shipped) in DOCUMENTS {
            let line = format!("!insertmacro ${{operation}} \"{shipped}\"");
            assert!(script.contains(&line), "installer.nsi lacks {shipped}");
        }
    }

    /// makensis stops at a text one language lacks, but not at one left in English or without its
    /// product name.
    #[test]
    fn setup_has_every_text_in_both_languages() {
        fn texts<'a>(file: &'a str, language: &str) -> Vec<(&'a str, &'a str)> {
            file.lines()
                .map(|line| {
                    let text = line.strip_prefix("LangString ").expect("one text a line");
                    let (name, text) = text.split_once(language).expect("its language");
                    let text = text.trim().strip_prefix('"').expect("quoted");
                    (name.trim(), text.strip_suffix('"').expect("quoted"))
                })
                .collect()
        }
        let english = include_str!("../../locales/en/installer.nsh");
        let spanish = include_str!("../../locales/es/installer.nsh");
        let english = texts(english, "${LANG_ENGLISH}");
        let spanish = texts(spanish, "${LANG_SPANISH}");
        assert_eq!(english.len(), spanish.len());
        for ((name, english), (other, spanish)) in english.into_iter().zip(spanish) {
            assert_eq!(name, other);
            assert_ne!(english, spanish, "{name}");
            for token in [
                "${PRODUCT_NAME}",
                "$",
                "&",
                "Kumochi",
                "Claude Code",
                "2 GB",
            ] {
                let count = |text: &str| text.matches(token).count();
                assert_eq!(count(english), count(spanish), "{token} in {name}");
            }
        }
    }

    /// Uninstall removes Open when Windows starts from the key the shell writes it to, once its
    /// files are gone, and only when the entry names this copy's shell.
    #[test]
    fn uninstall_removes_only_its_own_startup_entry() {
        let script = include_str!("../windows/installer.nsi");
        let login = include_str!("../../crates/shell-nsh/src/platform/windows/login.rs");
        let key = r"Software\Microsoft\Windows\CurrentVersion\Run";
        assert!(login.contains(&format!("const RUN: &str = r\"{key}\";")));
        let define = format!("!define RUN_KEY \"{key}\"");
        assert!(script.lines().any(|line| line == define));
        let steps = [
            "!insertmacro PayloadButBrain RemoveFile",
            "ReadRegStr $3 HKCU \"${RUN_KEY}\" \"${PRODUCT_NAME}\"",
            "!insertmacro SamePath '\"$INSTDIR\\${SHELL_EXE}\"' kept",
            "DeleteRegValue HKCU \"${RUN_KEY}\" \"${PRODUCT_NAME}\"",
            "kept:",
        ];
        let found = steps.map(|step| {
            let line = script.lines().position(|line| line.trim() == step);
            line.unwrap_or_else(|| panic!("no {step}"))
        });
        assert!(found.is_sorted(), "{found:?}");
        assert_eq!(script.matches("DeleteRegValue").count(), 1);
    }

    /// Uninstall asks the brain to remove the connections while a failure can still keep the app, and
    /// reads what's left in the order the brain numbers it.
    #[test]
    fn uninstall_removes_connections_before_any_file_and_names_what_is_left() {
        let script = include_str!("../windows/installer.nsi");
        let (_, uninstall) = script
            .split_once("Section \"Uninstall\"")
            .expect("the uninstaller's section");
        let at = |step: &str| uninstall.find(step).unwrap_or_else(|| panic!("no {step}"));
        let ask = at("ExecWait '\"$INSTDIR\\${BRAIN_EXE}\" ${UNINSTALL_ARG} $3' $5");
        assert!(at("RequireClosed \"${BRAIN_EXE}\"") < ask);
        assert!(ask < at("RemoveStaged") && ask < at("RemoveFile") && ask < at("Delete "));
        assert!(ask < at("DeleteFileW"));
        let mut last = ask;
        for (nth, category) in Category::ALL.into_iter().enumerate() {
            let line = at(&format!(
                "!insertmacro Remaining {} \"$(Left{category:?})\"",
                1 << nth
            ));
            assert!(last < line, "{category:?} is out of order");
            last = line;
        }
    }

    /// The lines of `script` that read Setup's arguments, but for the one place that may: `.onInit`
    /// asks only whether Kumochi started Setup to update itself, and the uninstaller has no
    /// `.onInit`.
    fn argument_reads(script: &str) -> Vec<&str> {
        let (before, init) = script.split_once("Function .onInit").expect(".onInit");
        let (init, after) = init.split_once("FunctionEnd").expect("its end");
        let update = [
            "${GetParameters} $0",
            r#"${GetOptions} $0 "${SETUP_UPDATE_FLAG}" $1"#,
        ];
        let reads = |line: &&str| {
            ["GetParameters", "GetOptions", "$CMDLINE"]
                .iter()
                .any(|reads| line.contains(reads))
        };
        let inside = init.lines().map(str::trim).filter(reads);
        let outside = before.lines().chain(after.lines()).map(str::trim);
        inside
            .filter(|line| !update.contains(line))
            .chain(outside.filter(reads))
            .collect()
    }

    /// Only the box itself, as it stands when the person continues, can delete chats and settings.
    #[test]
    fn nothing_but_the_box_asks_to_delete_the_rest() {
        let script = include_str!("../windows/installer.nsi");
        let uses: Vec<_> = script
            .lines()
            .map(str::trim)
            .filter(|line| line.contains("DeleteData") && !line.contains("$(DeleteData)"))
            .collect();
        assert_eq!(
            uses,
            [
                "Var DeleteData",
                "SendMessage $DeleteBox ${BM_GETCHECK} 0 0 $DeleteData",
                "StrCmp $DeleteData ${BST_CHECKED} 0 +2",
            ]
        );
        assert_eq!(argument_reads(script), [""; 0]);
        // Read anywhere in the uninstaller, an argument is found: it could ask to delete the rest.
        for part in ["Function un.ReadBox", "Section \"Uninstall\""] {
            let asked = script.replace(part, &format!("{part}\n  ${{GetParameters}} $0"));
            assert_eq!(argument_reads(&asked), ["${GetParameters} $0"], "{part}");
        }
        let ticks: Vec<_> = script
            .lines()
            .chain(LOOK.lines())
            .map(str::trim)
            .filter(|line| line.contains("BM_SETCHECK") || line.contains("BM_CLICK"))
            .collect();
        assert_eq!(
            ticks,
            ["SendMessage $OpenBox ${BM_SETCHECK} ${BST_CHECKED} 0"]
        );
    }

    /// The button in Installed apps runs Uninstall.exe, which asks the brain what's left, so both go
    /// after it: a second try from there always has them.
    #[test]
    fn uninstall_removes_its_entry_before_the_uninstaller_it_runs() {
        let script = include_str!("../windows/installer.nsi");
        let (_, uninstall) = script
            .split_once("Section \"Uninstall\"")
            .expect("the uninstaller's section");
        let found = [
            "!insertmacro PayloadButBrain RemoveFile",
            "!insertmacro RequireDeletable \"${BRAIN_EXE}\" failed",
            "!insertmacro RequireDeletable \"${UNINSTALL_EXE}\" failed",
            "!insertmacro RequireDeletable \"${INSTALL_RECORD}\" failed",
            "DeleteRegKey HKCU \"${ENTRY_KEY}\"",
            "!insertmacro RemoveFile \"${BRAIN_EXE}\"",
            r#"Delete "$INSTDIR\${UNINSTALL_EXE}""#,
            r#"Delete "$INSTDIR\${INSTALL_RECORD}""#,
        ]
        .map(|step| uninstall.find(step).unwrap_or_else(|| panic!("no {step}")));
        assert!(found.is_sorted(), "{found:?}");
    }

    /// An update that stops partway must not leave an old uninstaller with a new brain: it wouldn't
    /// ask for the connections, or say they're left.
    #[test]
    fn an_update_replaces_the_uninstaller_before_the_program() {
        let script = include_str!("../windows/installer.nsi");
        let found = [
            "!insertmacro ReplaceFile \"${UNINSTALL_EXE}\"",
            "!insertmacro Payload ReplaceFile",
        ]
        .map(|step| script.find(step).unwrap_or_else(|| panic!("no {step}")));
        assert!(found.is_sorted(), "{found:?}");
    }

    /// Setup writes the startup entry as the shell writes it and nothing else but its own entry in
    /// Installed apps. It starts the shell from the done page's box, and nothing else, unless
    /// Kumochi asked it to update: then it asks each staged program whether it runs here and opens
    /// the shell again at the end. An uninstaller it ran would take the user's connections with
    /// it, and any other silent Setup opens nothing.
    #[test]
    fn setup_writes_only_its_two_entries_and_starts_only_the_shell_from_its_box() {
        let script = include_str!("../windows/installer.nsi");
        let entry =
            "WriteRegStr HKCU \"${RUN_KEY}\" \"${PRODUCT_NAME}\" '\"$INSTDIR\\${SHELL_EXE}\"'";
        assert!(script.lines().any(|line| line.trim() == entry));
        assert!(
            script
                .lines()
                .map(str::trim)
                .filter(|line| line.starts_with("WriteReg") || line.starts_with("DeleteRegKey"))
                .all(|line| line == entry || line.contains(" HKCU \"${ENTRY_KEY}\""))
        );
        let (setup, _) = script
            .split_once("Section \"Uninstall\"")
            .expect("the uninstaller's section");
        let lines: Vec<_> = setup.lines().map(str::trim).collect();
        let starts: Vec<_> = (0..lines.len())
            .filter(|&at| lines[at].starts_with("Exec") || lines[at].starts_with("nsExec"))
            .collect();
        let [check, reopen, counted, exec] = starts[..] else {
            panic!("Setup starts {} programs", starts.len());
        };
        // A check has a time limit, and anything but its own answer stops the update.
        assert_eq!(
            lines[check - 1..=check + 2],
            [
                "!macro CheckStaged name",
                r#"nsExec::Exec /TIMEOUT=${CHECK_LIMIT} '"$INSTDIR\${STAGED}\${name}" ${CHECK_ARG}'"#,
                "Pop $0",
                "StrCmp $0 ${CHECK_OK} 0 failed",
            ]
        );
        // Kumochi is opened again only by an update, and only after the wait for the one closing.
        let begins = lines.iter().position(|line| *line == "Function Reopen");
        let begins = begins.expect("Reopen");
        assert_eq!(lines[begins + 1], "StrCmp $Update 1 0 reopened");
        assert_eq!(
            lines[reopen - 1..=reopen + 1],
            [
                "reopen:",
                r#"Exec '"$INSTDIR\${SHELL_EXE}" ${SHELL_AFTER_UPDATE}'"#,
                "reopened:",
            ]
        );
        assert!(begins < reopen && lines[begins..reopen].contains(&"Goto closed"));
        // An update that went through runs the new brain's one-shot before Kumochi opens again,
        // so its file's tries are used up even if the new shell never starts. No other Setup does.
        assert_eq!(
            lines[counted - 2..=counted + 2],
            [
                "Function .onInstSuccess",
                "StrCmp $Update 1 0 counted",
                r#"nsExec::Exec /TIMEOUT=${CHECK_LIMIT} '"$INSTDIR\${BRAIN_EXE}" ${UPDATE_INSTALL_ARG}'"#,
                "Pop $0",
                "counted:",
            ]
        );
        assert_eq!(
            lines[exec - 4..=exec],
            [
                "Call Reopen",
                r#"StrCmp $OpenBox "" silent"#,
                "SendMessage $OpenBox ${BM_GETCHECK} 0 0 $0",
                "StrCmp $0 ${BST_CHECKED} 0 silent",
                r#"Exec '"$INSTDIR\${SHELL_EXE}"'"#,
            ]
        );
        // Both checks come only in an update, once Kumochi has closed and before any file is
        // replaced or kept aside.
        let at = |step: &str| {
            let found = lines.iter().position(|line| *line == step);
            found.unwrap_or_else(|| panic!("no {step}"))
        };
        let order = [
            at(r#"!insertmacro RequireClosed "${BRAIN_EXE}""#),
            at("StrCmp $Update 1 0 replace"),
            at("System::Call 'kernel32::SetErrorMode(i 0x8003)'"),
            at(r#"!insertmacro CheckStaged "${SHELL_EXE}""#),
            at(r#"!insertmacro CheckStaged "${BRAIN_EXE}""#),
            at(r#"!insertmacro KeepFile "${SHELL_EXE}""#),
            at("replace:"),
            at(r#"!insertmacro ReplaceFile "${UNINSTALL_EXE}""#),
        ];
        assert!(order.is_sorted(), "{order:?}");
        // One rename puts every file in its place, the shell an update puts back too, and it is
        // the one that tries again: a second, bare rename would give up at the first refusal.
        assert_eq!(setup.matches("MoveFileExW").count(), 1);
        let put_back = at(r#"Push "${SHELL_EXE}""#);
        assert_eq!(
            lines[put_back + 1..=put_back + 2],
            ["Call PutInPlace", "StrCmp $0 0 0 failed"]
        );
        for acts in ["Exec", "Delete ", "RMDir", "WriteReg", "WriteINI"] {
            assert!(!LOOK.contains(acts), "look.nsh uses {acts}");
        }
    }

    /// Setup picks one of three sizes when it starts, so a missing or wrong one shows only on some
    /// displays. NSIS takes any `.ico`, so its directory is checked here.
    #[test]
    fn setup_carries_each_picture_at_three_sizes_and_the_whole_icon() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask lives inside the workspace");
        let side = |png: &[u8], at: usize| {
            u32::from_be_bytes(png[at..at + 4].try_into().expect("four bytes"))
        };
        for scale in [100, 150, 200] {
            for (name, width, height) in [
                ("sky", 580, 226),
                ("ready", 224, 170),
                ("working", 224, 170),
                ("done", 224, 170),
                ("failed", 224, 170),
            ] {
                let file = format!("{name}-{scale}.png");
                let png = std::fs::read(root.join("assets/setup").join(&file)).expect(&file);
                let found = (side(&png, 16), side(&png, 20));
                assert_eq!(found, (width * scale / 100, height * scale / 100), "{file}");
            }
        }
        let icon = setup_icon(root).expect("the app's icon");
        let mut end = 6 + 16 * usize::from(icon[4]);
        for entry in icon[6..end].chunks(16) {
            let number = |at: usize| {
                usize::from_le_bytes([
                    entry[at],
                    entry[at + 1],
                    entry[at + 2],
                    entry[at + 3],
                    0,
                    0,
                    0,
                    0,
                ])
            };
            assert_eq!(number(12), end);
            assert_eq!(side(&icon[end..], 16) % 256, u32::from(entry[0]));
            end += number(8);
        }
        assert_eq!(end, icon.len());
    }

    /// Installed core counts every staged file once: both images and each document. The shell is
    /// staged under the name the brain admits.
    #[test]
    fn the_installed_count_is_every_staged_file() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask lives inside the workspace");
        let scratch = std::env::temp_dir().join(format!("package-sizes-{}", std::process::id()));
        let (images, output) = (scratch.join("images"), scratch.join("output"));
        std::fs::create_dir_all(&images).expect("the images folder");
        std::fs::create_dir_all(&output).expect("the output folder");
        std::fs::write(images.join(NSH_SHELL_EXE), b"Kumochi instance\0shell").expect("shell");
        std::fs::write(images.join(BRAIN_EXE), b"Kumochi instance").expect("brain");
        let documents: u64 = DOCUMENTS
            .iter()
            .map(|(source, _)| std::fs::metadata(root.join(source)).expect(source).len())
            .sum();
        let installed = stage(
            &images,
            root,
            &output,
            &["--features", super::WINDOWS_SPEECH],
        );
        let staged: u64 = std::fs::read_dir(&output)
            .expect("the output folder")
            .map(|entry| entry.expect("an entry").metadata().expect("its size").len())
            .sum();
        let shell = std::fs::read(output.join(SHELL_EXE)).expect("the staged shell");
        std::fs::remove_dir_all(&scratch).expect("the scratch folder");
        assert_eq!(shell, b"Kumochi instance\0shell");
        assert_eq!(installed.expect("staged"), 22 + 16 + documents);
        assert_eq!(staged, 22 + 16 + documents);
    }

    /// Setup installs each document as checked out: Git's line-ending rules pin them to LF, so the
    /// installed-core count doesn't depend on the checkout.
    #[test]
    fn every_shipped_document_is_checked_out_with_lf_line_endings() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask lives inside the workspace");
        for (source, _) in DOCUMENTS {
            let text = std::fs::read(root.join(source)).expect(source);
            assert!(!text.contains(&b'\r'), "{source} has a carriage return");
        }
    }

    #[test]
    fn requires_the_release_identity_without_dev_or_gate_markers() {
        assert!(is_release(b"\0Kumochi instance\0"));
        for refused in [
            b"".as_slice(),
            b"Kumochi instanc",
            b"Kumochi Dev instance",
            b"Kumochi Gate instance",
            b"Kumochi instance\0Kumochi Dev instance",
            b"Kumochi instance\0Kumochi Gate instance",
            b"Kumochi instance\0kumochi-edition-gate",
        ] {
            assert!(!is_release(refused), "accepted {refused:?}");
        }
    }
}
