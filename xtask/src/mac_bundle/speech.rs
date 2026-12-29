use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use kumochi_protocol::voice::NativeFile;
use kumochi_protocol::voice::mac_arm64::{ORT, RECORD_BYTES, SHERPA, SignedFile, SignedLibraries};

use super::{Args, BRAIN_EXE, Mode, command, description, hardened, identifier, pipe};

mod imports;
#[cfg(test)]
mod tests;

const CODESIGN: &str = "/usr/bin/codesign";
const RECORD: &str = "Contents/Resources/speech-libraries.bin";

/// The modes of a speech library and of the record. One installed beta serves every login of a
/// Mac, so each of them reads its files and none writes them; a Dev bundle is its builder's alone.
const fn modes(mode: Mode) -> (u32, u32) {
    match mode {
        Mode::Dev => (0o500, 0o400),
        Mode::Beta => (0o555, 0o444),
    }
}

pub(super) fn stage(source: &Path, brain: &Path, args: &Args, team: &str) -> Result<PathBuf> {
    let (library, record_mode) = modes(args.mode);
    let folder = brain.join("Contents/Frameworks");
    fs::create_dir(&folder)?;
    let ort = folder.join(ORT.name);
    let sherpa = folder.join(SHERPA.name);
    copy(source, &ort, &ORT)?;
    copy(source, &sherpa, &SHERPA)?;
    imports::check(brain)?;
    for path in [&ort, &sherpa] {
        command(
            CODESIGN,
            &[
                "--force",
                args.mode.timestamp(),
                "--options",
                "runtime",
                "--sign",
                &args.identity,
            ],
            path,
        )?;
        fs::set_permissions(path, fs::Permissions::from_mode(library))?;
    }
    let (pins, hashes) = signed_pair(brain, &args.identity, team, args.mode)?;
    fs::create_dir(brain.join("Contents/Resources"))?;
    let record = brain.join(RECORD);
    File::create_new(&record)?.write_all(&pins.encode())?;
    fs::set_permissions(&record, fs::Permissions::from_mode(record_mode))?;
    let constraint = args.out.join("speech-library-constraint.plist");
    write_constraint(&constraint, team, &hashes)?;
    Ok(constraint)
}

pub(super) fn verify(brain: &Path, identity: &str, team: &str, mode: Mode) -> Result<u64> {
    imports::check(brain)?;
    let (pins, hashes) = signed_pair(brain, identity, team, mode)?;
    check_record(&brain.join(RECORD), pins, mode)?;
    check_constraint(brain, team, &hashes)?;
    Ok(pins.ort.bytes.get() + pins.sherpa.bytes.get())
}

/// One plain file with exactly `mode`, as [`stage`] left it.
fn sealed(file: &Path, mode: u32) -> Result<fs::Metadata> {
    let meta = file.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o777 == mode,
        "expected one sealed speech file with its edition's mode"
    );
    Ok(meta)
}

fn check_record(record: &Path, pins: SignedLibraries, mode: Mode) -> Result<()> {
    sealed(record, modes(mode).1)?;
    let mut bytes = Vec::new();
    File::open(record)?
        .take(u64::try_from(RECORD_BYTES + 1)?)
        .read_to_end(&mut bytes)?;
    ensure!(
        SignedLibraries::decode(&bytes) == Some(pins),
        "the sealed speech record doesn't match both signed libraries"
    );
    Ok(())
}

fn copy(source: &Path, dest: &Path, pin: &NativeFile) -> Result<()> {
    let path = source.join(pin.name);
    let meta = path
        .symlink_metadata()
        .context("reading a local speech input")?;
    ensure!(
        meta.is_file() && meta.len() == pin.bytes,
        "wrong speech input type or size"
    );
    let mut input = File::open(path)?.take(pin.bytes + 1);
    let count = io::copy(&mut input, &mut File::create_new(dest)?)?;
    ensure!(
        count == pin.bytes && digest(dest)? == hex::<32>(pin.sha256)?,
        "the speech input doesn't match its upstream pin"
    );
    Ok(())
}

fn digest(file: &Path) -> Result<[u8; 32]> {
    let output = command("/usr/bin/shasum", &["-a", "256", "--"], file)?;
    hex(std::str::from_utf8(&output)?
        .split_once(' ')
        .context("missing SHA-256")?
        .0)
}

fn hex<const N: usize>(text: &str) -> Result<[u8; N]> {
    ensure!(
        text.len() == 2 * N && text.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid digest"
    );
    let mut bytes = [0; N];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16)?;
    }
    Ok(bytes)
}

fn check_folder(folder: &Path) -> Result<()> {
    ensure!(
        folder.symlink_metadata()?.is_dir(),
        "missing speech library folder"
    );
    let mut names = fs::read_dir(folder)?
        .map(|entry| entry.map(|e| e.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    names.sort();
    ensure!(
        names == [ORT.name, SHERPA.name],
        "expected only the two speech libraries"
    );
    Ok(())
}

fn signed_pair(
    brain: &Path,
    identity: &str,
    team: &str,
    mode: Mode,
) -> Result<(SignedLibraries, [String; 2])> {
    let folder = brain.join("Contents/Frameworks");
    check_folder(&folder)?;
    let inspect = |name: &str| -> Result<(SignedFile, String)> {
        let path = folder.join(name);
        let meta = sealed(&path, modes(mode).0)?;
        command(
            CODESIGN,
            &[
                "--verify",
                "--strict",
                &format!("-R=certificate leaf = H\"{identity}\""),
            ],
            &path,
        )?;
        ensure!(
            command(CODESIGN, &["-d", "--xml", "--entitlements", "-"], &path)?.is_empty(),
            "a speech library has entitlements"
        );
        let display = description(&path)?;
        if mode == Mode::Beta {
            check_timestamp(&display)?;
        }
        let hash = code_hash(&display, team)?;
        let pin = SignedFile {
            bytes: meta
                .len()
                .try_into()
                .context("empty signed speech library")?,
            sha256: digest(&path)?,
        };
        Ok((pin, hash))
    };
    let (ort, first) = inspect(ORT.name)?;
    let (sherpa, second) = inspect(SHERPA.name)?;
    Ok((SignedLibraries { ort, sherpa }, [first, second]))
}

fn check_timestamp(display: &[u8]) -> Result<()> {
    let mut timestamps = std::str::from_utf8(display)?
        .lines()
        .filter_map(|line| line.strip_prefix("Timestamp="));
    ensure!(
        timestamps.next().is_some_and(|t| !t.trim().is_empty()) && timestamps.next().is_none(),
        "beta speech library needs a secure timestamp"
    );
    Ok(())
}

fn code_hash(display: &[u8], team: &str) -> Result<String> {
    let text = std::str::from_utf8(display)?;
    let field = |name: &str| -> Result<&str> {
        let mut values = text.lines().filter_map(|line| line.strip_prefix(name));
        let value = values.next().context("missing speech signature field")?;
        ensure!(values.next().is_none(), "ambiguous speech signature");
        Ok(value)
    };
    ensure!(
        field("Format=")? == "Mach-O thin (arm64)"
            && field("Hash choices=")? == "sha256"
            && hardened(display)
            && field("TeamIdentifier=")? == team,
        "wrong speech library signature"
    );
    let hash = field("CDHash=")?;
    hex::<20>(hash)?;
    Ok(hash.to_owned())
}

fn write_constraint(path: &Path, team: &str, hashes: &[String; 2]) -> Result<()> {
    ensure!(identifier(team), "invalid team for the speech constraint");
    let data = |hash: &str| -> Result<String> {
        Ok(String::from_utf8(pipe(
            "/usr/bin/base64",
            &[],
            &hex::<20>(hash)?,
        )?)?)
    };
    let xml = format!(
        r#"<plist version="1.0"><dict>
        <key>cdhash</key><dict><key>$in</key><array><data>{}</data><data>{}</data></array></dict>
        <key>team-identifier</key><string>{team}</string></dict></plist>"#,
        data(&hashes[0])?,
        data(&hashes[1])?
    );
    File::create_new(path)?.write_all(xml.as_bytes())?;
    Ok(())
}

fn check_constraint(brain: &Path, team: &str, [ort, sherpa]: &[String; 2]) -> Result<()> {
    let display = description(brain)?;
    ensure!(
        std::str::from_utf8(&display)?
            .lines()
            .any(|s| s.trim() == "Has Library Load Constraints"),
        "the brain has no library constraint"
    );
    let tree = command(CODESIGN, &["-dvvvvv"], brain)?;
    let expected = format!(
        "[Dict] [Key] ccat [Value] [Int] 0 [Key] comp [Value] [Int] 1
         [Key] reqs [Value] [Dict] [Key] cdhash [Value] [Dict] [Key] $in [Value]
         [Array] [Data] {ort} [Data] {sherpa} [Key] team-identifier [Value] [String] {team}
         [Key] vers [Value] [Int] 1"
    );
    ensure!(
        std::str::from_utf8(&tree)?
            .split_whitespace()
            .eq(expected.split_whitespace()),
        "the brain's signed library constraint isn't the speech pair"
    );
    Ok(())
}
