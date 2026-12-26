use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use kumochi_protocol::voice::NativeFile;
use kumochi_protocol::voice::mac_arm64::{ORT, RECORD_BYTES, SHERPA, SignedFile, SignedLibraries};

use super::{BRAIN_EXE, command, description, hardened, identifier, pipe};

mod imports;
#[cfg(test)]
mod tests;

const CODESIGN: &str = "/usr/bin/codesign";
const RECORD: &str = "Contents/Resources/speech-libraries.bin";

pub(super) struct Package {
    pub(super) constraint: PathBuf,
    pins: SignedLibraries,
    hashes: [String; 2],
}

pub(super) fn private_output(out: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .mode(0o700)
        .create(out)
        .context("creating the private speech output folder, which must not exist")?;
    ensure!(
        out.canonicalize()? == out
            && out.metadata()?.mode() & 0o777 == 0o700
            && command("/bin/ls", &["-lde"], out)?
                .split_inclusive(|&b| b == b'\n')
                .count()
                == 1,
        "speech output needs a physical absolute path, mode 0700 and no ACL"
    );
    Ok(())
}

pub(super) fn stage(
    source: &Path,
    brain: &Path,
    out: &Path,
    identity: &str,
    team: &str,
) -> Result<Package> {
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
                "--timestamp=none",
                "--options",
                "runtime",
                "--sign",
                identity,
            ],
            path,
        )?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o500))?;
    }
    let (pins, hashes) = signed_pair(brain, identity, team)?;
    fs::create_dir(brain.join("Contents/Resources"))?;
    let record = brain.join(RECORD);
    File::create_new(&record)?.write_all(&pins.encode())?;
    fs::set_permissions(&record, fs::Permissions::from_mode(0o400))?;
    let constraint = out.join("speech-library-constraint.plist");
    write_constraint(&constraint, team, &hashes)?;
    Ok(Package {
        constraint,
        pins,
        hashes,
    })
}

impl Package {
    pub(super) fn verify(&self, brain: &Path, identity: &str, team: &str) -> Result<()> {
        imports::check(brain)?;
        let (pins, hashes) = signed_pair(brain, identity, team)?;
        ensure!(
            pins == self.pins && hashes == self.hashes,
            "the signed speech pair changed"
        );
        let record = brain.join(RECORD);
        check_record(&record, pins)?;
        check_constraint(brain, team, &hashes)
    }
}

fn check_record(record: &Path, pins: SignedLibraries) -> Result<()> {
    let meta = record.symlink_metadata()?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.mode() & 0o777 == 0o400
            && usize::try_from(meta.len())? == RECORD_BYTES
            && SignedLibraries::decode(&fs::read(record)?) == Some(pins),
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

fn signed_pair(brain: &Path, identity: &str, team: &str) -> Result<(SignedLibraries, [String; 2])> {
    let folder = brain.join("Contents/Frameworks");
    check_folder(&folder)?;
    let inspect = |name: &str| -> Result<(SignedFile, String)> {
        let path = folder.join(name);
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o777 == 0o500,
            "expected a private signed speech library"
        );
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
        let hash = code_hash(&description(&path)?, team)?;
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
    ensure!(
        first != second,
        "the speech libraries have the same code hash"
    );
    Ok((SignedLibraries { ort, sherpa }, [first, second]))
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
    command(CODESIGN, &["--validate-constraint"], path)?;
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
