//! `cargo xtask update-answer`: makes and checks the signed file a copy fetches to learn of a
//! newer version (`docs/development/updates.md`). Until the release keys exist it signs only
//! rehearsal answers, with a published test key that Dev and Gate builds alone trust.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{Read as _, Write as _};
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use kumochi_protocol::constants::ProductIdentity;
use kumochi_protocol::update::{self, Answer, MAX_BYTES, Refusal, Signature, Version};
use ring::digest::{Context, SHA256};
use ring::signature::{ED25519, Ed25519KeyPair, UnparsedPublicKey};

pub(crate) const USAGE: &str =
    "  update-answer make --rehearsal <new-file> <version> <serial> <notes-url>
                         [--models <file>] [<system>=<file>=<url>]...
                    write a signed update answer naming that version, each system's file
                    with its size and SHA-256, and the reviewed Claude models, one ID a line;
                    --rehearsal signs for Kumochi Gate with a published test key, the only
                    signing there is until the release keys exist
  update-answer check [--rehearsal] <answer> <running-version> [<system>=<file>]...
                    say who an answer is for and whether a copy of that version would take
                    it; fail unless a key of Kumochi (or of Kumochi Gate) signed it and each
                    file given is the one it names";

/// The secret key of RFC 8032's first Ed25519 test vector, which anyone can read there. Its
/// public half is the first of the stand-in keys that only Dev and Gate builds trust.
const REHEARSAL_SEED: &[u8] = b"9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";

pub(crate) fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let task = args.next();
    let args: Vec<String> = args.collect();
    match task.as_deref() {
        Some("make") => make(&args).map(drop),
        Some("check") => check(&args),
        _ => bail!("expected update-answer make or check\n\n{USAGE}"),
    }
}

pub(crate) fn make(args: &[String]) -> Result<Answer> {
    let [flag, out, version, serial, notes, rest @ ..] = args else {
        bail!("update-answer make needs more\n\n{USAGE}");
    };
    ensure!(
        flag == "--rehearsal",
        "only a rehearsal answer can be signed until the release keys exist\n\n{USAGE}"
    );
    let identity = ProductIdentity::GATE;
    let mut answer = Answer {
        product: identity.display_name.to_owned(),
        serial: serial.parse().context("the serial is a whole number")?,
        version: Version::parse(version).context("the version is SemVer, such as 1.0.0-beta.1")?,
        notes: https(notes)?.to_owned(),
        files: std::collections::BTreeMap::new(),
        claude_models: Vec::new(),
    };
    let mut rest = rest.iter();
    while let Some(arg) = rest.next() {
        if arg == "--models" {
            let list = rest.next().context("--models needs a file")?;
            let list = fs::read_to_string(list).with_context(|| format!("reading {list}"))?;
            answer.claude_models = list.split_whitespace().map(str::to_owned).collect();
            continue;
        }
        let mut parts = arg.splitn(3, '=');
        let (Some(system), Some(file), Some(url)) = (parts.next(), parts.next(), parts.next())
        else {
            bail!("expected <system>=<file>=<url>, not {arg:?}");
        };
        let (size, sha256) = measure(Path::new(file))?;
        let file = update::File {
            url: https(url)?.to_owned(),
            size,
            sha256,
        };
        ensure!(
            answer.files.insert(system.to_owned(), file).is_none(),
            "{system} is listed twice"
        );
    }
    let mut body = serde_json::to_vec_pretty(&answer)?;
    body.push(b'\n');
    let sealed = update::seal(&sign(REHEARSAL_SEED, &update::signed(&body))?, &body);
    ensure!(
        sealed.len() <= MAX_BYTES,
        "the answer is {} bytes; a copy reads at most {MAX_BYTES}",
        sealed.len()
    );
    ensure!(
        open(&sealed, &identity).as_ref() == Ok(&answer),
        "the answer doesn't read back as written"
    );
    File::create_new(out)
        .and_then(|mut file| file.write_all(&sealed))
        .with_context(|| format!("writing {out}, which must be a new file"))?;
    println!(
        "{out}: {} {} serial {}",
        answer.product, answer.version, answer.serial
    );
    Ok(answer)
}

fn check(args: &[String]) -> Result<()> {
    let (identity, args) = match args {
        [flag, rest @ ..] if flag == "--rehearsal" => (ProductIdentity::GATE, rest),
        _ => (ProductIdentity::RELEASE, args),
    };
    let [path, running, files @ ..] = args else {
        bail!("update-answer check needs an answer and a running version\n\n{USAGE}");
    };
    let running = Version::parse(running).context("the running version is SemVer")?;
    let file = fs::read(path).with_context(|| format!("reading {path}"))?;
    let answer =
        open(&file, &identity).with_context(|| format!("{path} for {}", identity.display_name))?;
    println!(
        "{} {} serial {}, {} reviewed Claude models",
        answer.product,
        answer.version,
        answer.serial,
        answer.claude_models.len()
    );
    for (system, file) in &answer.files {
        let offered = if answer.newer(&running, system).is_some() {
            "offered to"
        } else {
            "not offered to"
        };
        println!("  {system}: {} bytes, {offered} {running}", file.size);
    }
    for arg in files {
        let (system, file) = arg
            .split_once('=')
            .with_context(|| format!("expected <system>=<file>, not {arg:?}"))?;
        let named = answer
            .files
            .get(system)
            .with_context(|| format!("the answer lists no {system}"))?;
        let (size, sha256) = measure(Path::new(file))?;
        ensure!(
            size == named.size && sha256 == named.sha256,
            "{file} is not the file the answer names for {system}"
        );
    }
    Ok(())
}

/// Reads an answer as a new profile of `identity` would, with ring checking the signature.
fn open(file: &[u8], identity: &ProductIdentity) -> Result<Answer, Refusal> {
    Answer::open(file, identity, 0, |key, message, signature| {
        UnparsedPublicKey::new(&ED25519, key)
            .verify(message, signature)
            .is_ok()
    })
}

fn sign(seed: &[u8], message: &[u8]) -> Result<Signature> {
    let seed = update::unhex::<32>(seed).context("a signing key is 64 lowercase hex digits")?;
    let key = Ed25519KeyPair::from_seed_unchecked(&seed)
        .map_err(|rejected| anyhow::anyhow!("the signing key was refused: {rejected}"))?;
    Ok(key.sign(message).as_ref().try_into()?)
}

/// An `https://` address that names a host. Which hosts a copy accepts is the fetch's to check.
fn https(url: &str) -> Result<&str> {
    let host = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?', '#', ':', '@']).next());
    ensure!(
        host.is_some_and(|host| !host.is_empty()),
        "{url:?} is not an https:// address with a host"
    );
    Ok(url)
}

/// A file's size and its SHA-256 in lowercase hex.
fn measure(path: &Path) -> Result<(u64, String)> {
    let mut file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut hash = Context::new(&SHA256);
    let mut size = 0;
    let mut chunk = [0; 8 * 1024];
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        hash.update(&chunk[..read]);
        size += u64::try_from(read)?;
    }
    let mut sha256 = String::new();
    for byte in hash.finish().as_ref() {
        write!(sha256, "{byte:02x}")?;
    }
    Ok((size, sha256))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch;

    /// RFC 8032's second test vector, whose public half is the spare stand-in key.
    const SPARE_SEED: &[u8] = b"4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb";
    const BODY: &[u8] = br#"{"product":"Kumochi Gate","serial":1,"version":"1.0.0","notes":"https://example.test/n","files":{},"claude_models":[]}"#;

    fn sealed(seed: &[u8], message: &[u8]) -> Vec<u8> {
        update::seal(&sign(seed, message).expect("signed"), BODY)
    }

    fn run_with(args: &[&str]) -> Result<()> {
        run(args.iter().map(|&arg| arg.to_owned()))
    }

    #[test]
    fn the_rehearsal_seeds_are_the_stand_in_keys_secret_halves() {
        for (seed, key) in [REHEARSAL_SEED, SPARE_SEED]
            .into_iter()
            .zip(ProductIdentity::GATE.update_keys)
        {
            let seed = update::unhex::<32>(seed).expect("seed");
            let pair = Ed25519KeyPair::from_seed_unchecked(&seed).expect("pair");
            assert_eq!(ring::signature::KeyPair::public_key(&pair).as_ref(), key);
        }
        assert_eq!(ProductIdentity::GATE.update_keys.len(), 2);
    }

    #[test]
    fn only_a_stand_in_keys_signature_over_the_prefixed_body_opens_a_gate_answer() {
        let gate = ProductIdentity::GATE;
        let message = update::signed(BODY);
        let good = sealed(REHEARSAL_SEED, &message);
        assert_eq!(open(&good, &gate).map(|answer| answer.serial), Ok(1));
        assert_eq!(
            open(&sealed(SPARE_SEED, &message), &gate).map(|answer| answer.serial),
            Ok(1),
            "the spare key signs too"
        );

        let mut body_changed = good.clone();
        *body_changed.last_mut().expect("body") = b' ';
        let mut signature_changed = good.clone();
        signature_changed[0] = if good[0] == b'0' { b'1' } else { b'0' };
        let unknown_key = sealed(&[b'7'; 64], &message);
        let no_prefix = sealed(REHEARSAL_SEED, BODY);
        for (what, file) in [
            ("a changed body", body_changed),
            ("a changed signature", signature_changed),
            ("an unknown key", unknown_key),
            ("a signature over the body alone", no_prefix),
        ] {
            assert_eq!(open(&file, &gate), Err(Refusal::Signature), "{what}");
        }
        assert_eq!(
            open(&good, &ProductIdentity::RELEASE),
            Err(Refusal::Signature),
            "a rehearsal answer is never Kumochi's"
        );
    }

    #[test]
    fn a_made_answer_names_the_file_and_checks_only_against_that_file() {
        let dir = scratch::dir("update-answer");
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let (setup, models, answer) = (path("Setup.exe"), path("models.txt"), path("answer"));
        fs::write(&setup, b"hello").expect("setup");
        fs::write(&models, "claude-one\nclaude-two\n").expect("models");
        let file = format!("windows-x86_64={setup}=https://example.test/Setup.exe");
        let make = |out: &str, notes: &str| {
            run_with(&[
                "make",
                "--rehearsal",
                out,
                "1.0.0-beta.2",
                "4",
                notes,
                "--models",
                &models,
                &file,
            ])
        };
        make(&answer, "https://example.test/notes").expect("made");

        let written = fs::read(&answer).expect("answer");
        let read = open(&written, &ProductIdentity::GATE).expect("opens");
        assert_eq!(read.serial, 4);
        assert_eq!(read.claude_models, ["claude-one", "claude-two"]);
        let named = &read.files["windows-x86_64"];
        assert_eq!(named.size, 5);
        assert_eq!(
            named.sha256,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert_eq!(named.url, "https://example.test/Setup.exe");

        let on_file = format!("windows-x86_64={setup}");
        run_with(&["check", "--rehearsal", &answer, "1.0.0-beta.1", &on_file]).expect("checks");
        assert!(
            run_with(&["check", &answer, "1.0.0-beta.1"]).is_err(),
            "Kumochi has no key yet, so nothing checks as a release"
        );
        assert!(
            make(&answer, "https://example.test/notes").is_err(),
            "an existing file stays"
        );
        assert_eq!(fs::read(&answer).expect("answer"), written);
        for notes in ["http://example.test/notes", "https://", "https:///notes"] {
            assert!(make(&path("plain"), notes).is_err(), "{notes}");
            assert!(!dir.join("plain").exists());
        }
        assert!(
            run_with(&[
                "make",
                &path("release"),
                "1.0.0",
                "5",
                "https://example.test/n"
            ])
            .is_err(),
            "nothing signs a release answer yet"
        );

        fs::write(&setup, b"hullo").expect("another file of the same size");
        assert!(run_with(&["check", "--rehearsal", &answer, "1.0.0-beta.1", &on_file]).is_err());
        let other = format!("macos-aarch64={setup}");
        assert!(run_with(&["check", "--rehearsal", &answer, "1.0.0-beta.1", &other]).is_err());
    }
}
