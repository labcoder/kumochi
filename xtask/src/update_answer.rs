//! `cargo xtask update-answer`: makes and checks the signed file a copy fetches to learn of a
//! newer version (`docs/development/updates.md`). A release answer is signed with the secret
//! key it is given and a rehearsal answer with a published test key that Dev and Gate builds
//! alone trust.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{BufRead, IsTerminal as _, Write as _};
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use kumochi_protocol::Secret;
use kumochi_protocol::constants::ProductIdentity;
use kumochi_protocol::update::{
    self, Answer, Ed25519Signature, MAX_BYTES, Refusal, SlhDsaSignature, Version,
};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};
use slh_dsa::signature::rand_core::UnwrapErr;
use slh_dsa::signature::{Keypair as _, Signer as _, Verifier as _};
use slh_dsa::{Sha2_128f, SigningKey, VerifyingKey};

use crate::file_digest::measure;

pub(crate) const USAGE: &str = "  update-answer make <new-file> <version> <serial> <notes-url>
                         (--after <published-answer> | --first) --models <file>
                         [<system>=<file>=<url>]...
                    write a signed update answer for Kumochi with each system's file,
                    its size and SHA-256, and the reviewed Claude models, one ID a line;
                    use this checkout's version, except when taking an offer back:
                    give --after, the published version and no files; the serial is one above
                    the published answer's, or 1 for the first; the secret key is
                    KUMOCHI_UPDATE_KEY or, without it, the first line of piped input, as
                    192 lowercase hex digits. Build first, without the key (cargo build
                    --locked -p xtask), and give it only to the built xtask program:
                    cargo xtask with the key set would hand it to every build script
  update-answer models <new-file> <published-answer> <file>
                    the published answer with the next serial and the models in <file>, signed
                    with the same key; fail when it offers no file or lists those models already
  update-answer make --rehearsal <new-file> <version> <serial> <notes-url>
                         [--after <published-answer>] [--models <file>]
                         [<system>=<file>=<url>]...
                    the same for Kumochi Gate, signed with a published test key
  update-answer check [--rehearsal] <answer> <running-version> [<system>=<file>]...
                    say who an answer is for and whether a copy of that version would take
                    it; fail unless a key of Kumochi (or of Kumochi Gate) signed it and each
                    file given is the one it names
  update-answer public
                    print the two public halves of that secret key, given the same way:
                    the Ed25519 one, then the SLH-DSA one
  update-answer new-half
                    write a new SLH-DSA secret key, 128 lowercase hex digits, for a pipe or
                    a shell variable to catch: the second part of a secret key";

/// Names the release's secret key in the environment: 192 lowercase hex digits, the Ed25519
/// seed and then the SLH-DSA-SHA2-128f secret key as FIPS 205 writes one. It is never an
/// argument, which other programs can read, and nothing prints it.
const KEY: &str = "KUMOCHI_UPDATE_KEY";

/// What [`pair`] signs to try a key it loaded.
const TRIAL: &[u8] = b"kumochi-update-key-trial";

/// The systems a release answer may name.
const SYSTEMS: [&str; 2] = ["windows-x86_64", "macos-aarch64"];

/// A secret key anyone can read: the secret key of RFC 8032's first Ed25519 test vector, then
/// the first key of NIST's SLH-DSA-SHA2-128f signature generation tests. Its public halves are
/// the first of the stand-in keys that only Dev and Gate builds trust.
const REHEARSAL_SECRET: &str = concat!(
    "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
    "bf03fc60a08610f78a54f5ca9e05823df3c498d3e5191a45df574a14e72b5624",
    "61e2cfb46230e632892fe6c715a4d041d71a383d9f0a1ed7fcbd28bd0934f4b0",
);

pub(crate) fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let task = args.next();
    let args: Vec<String> = args.collect();
    match task.as_deref() {
        Some("make") => make(&args).map(drop),
        Some("models") => models_for(&args, &ProductIdentity::RELEASE, given),
        Some("check") => check(&args),
        Some("public") if args.is_empty() => {
            println!("{}", public(&given()?)?);
            Ok(())
        }
        Some("new-half") if args.is_empty() => {
            let output = std::io::stdout();
            new_half((!output.is_terminal()).then(|| output.lock()))
        }
        _ => bail!("expected update-answer make, models, check, public or new-half\n\n{USAGE}"),
    }
}

/// The secret key this run was given.
fn given() -> Result<Secret<String>> {
    let input = std::io::stdin();
    let piped = (!input.is_terminal()).then(|| input.lock());
    secret(std::env::var_os(KEY), piped)
}

/// The secret key: `named`, which is [`KEY`]'s value, or without it the first line of `piped`,
/// the input when it isn't a terminal. A terminal would show a key typed there, so nothing is
/// read from one.
fn secret(named: Option<OsString>, piped: Option<impl BufRead>) -> Result<Secret<String>> {
    const HOW: &str = "set it for this program alone or pipe the key in; typed here it would show";
    let mut key = String::new();
    if let Some(named) = named {
        let text = named.into_string().ok();
        key = text.context("the signing key isn't text")?;
    } else {
        let mut piped = piped.with_context(|| format!("no {KEY}: {HOW}"))?;
        let read = piped.read_line(&mut key);
        read.context("reading the signing key")?;
    }
    Ok(Secret::new(key.trim_end_matches(['\r', '\n']).to_owned()))
}

pub(crate) fn make(args: &[String]) -> Result<Answer> {
    make_for(args, &ProductIdentity::RELEASE, given)
}

/// [`make`] with `release` as the edition a release answer is for, signed with `key`'s secret.
fn make_for(
    args: &[String],
    release: &ProductIdentity,
    key: impl FnOnce() -> Result<Secret<String>>,
) -> Result<Answer> {
    let (rehearsal, args) = match args {
        [flag, rest @ ..] if flag == "--rehearsal" => (true, rest),
        _ => (false, args),
    };
    let identity = if rehearsal {
        &ProductIdentity::GATE
    } else {
        release
    };
    let [out, version, serial, notes, rest @ ..] = args else {
        bail!("update-answer make needs more\n\n{USAGE}");
    };
    let mut answer = Answer {
        product: identity.display_name.to_owned(),
        serial: serial.parse().context("the serial is a whole number")?,
        version: Version::parse(version).context("the version is SemVer, such as 1.0.0-beta.1")?,
        notes: https(notes)?.to_owned(),
        files: std::collections::BTreeMap::new(),
        claude_models: Vec::new(),
    };
    // The serial each `--after` and `--first` gives this answer, and whether the models
    // were listed.
    let (mut follows, mut listed) = (Vec::new(), false);
    let mut published = None;
    let mut rest = rest.iter();
    while let Some(arg) = rest.next() {
        if arg == "--models" {
            answer.claude_models = listed_in(rest.next().context("--models needs a file")?)?;
            listed = true;
            continue;
        }
        if arg == "--after" {
            let path = rest.next().context("--after needs the published answer")?;
            let prior = read(path, identity)?;
            follows.push(prior.serial.checked_add(1));
            published = Some(prior.version);
            continue;
        }
        if arg == "--first" {
            follows.push(Some(1));
            continue;
        }
        let mut parts = arg.splitn(3, '=');
        let (Some(system), Some(file), Some(url)) = (parts.next(), parts.next(), parts.next())
        else {
            // Not repeated: whatever was put here by mistake may be a secret.
            bail!("expected <system>=<file>=<url>");
        };
        ensure!(
            rehearsal || SYSTEMS.contains(&system),
            "{system} isn't one of {SYSTEMS:?}"
        );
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
    // A mistyped serial can't be taken back, so it is never chosen: only checked.
    let next = match follows.as_slice() {
        [] if rehearsal => answer.serial,
        [next] => next.context("no serial is left after the published answer's")?,
        _ => bail!(
            "an answer follows the published one, --after <published-answer>, or is the --first"
        ),
    };
    ensure!(
        answer.serial == next,
        "this answer's serial is {next}: one above the published answer's, or 1 for the first"
    );
    ensure!(
        rehearsal || listed,
        "a release answer needs --models <file>"
    );
    ensure!(
        rehearsal || answer.files.is_empty() || answer.files.len() == SYSTEMS.len(),
        "a release answer names a file for each of {SYSTEMS:?}, or none to take a version back"
    );
    if !rehearsal {
        let expected = match published {
            Some(prior) if answer.files.is_empty() => prior,
            _ => Version::parse(env!("CARGO_PKG_VERSION"))?,
        };
        ensure!(
            answer.version == expected,
            "expected version {expected} for this answer"
        );
    }
    let secret = if rehearsal {
        Secret::new(REHEARSAL_SECRET.to_owned())
    } else {
        key()?
    };
    write(out, &answer, identity, &secret)?;
    Ok(answer)
}

/// The published answer with only the next serial and another model list. Its version, page and
/// files come from the signed answer itself, so changing the models can't change the offer.
fn models_for(
    args: &[String],
    identity: &ProductIdentity,
    key: impl FnOnce() -> Result<Secret<String>>,
) -> Result<()> {
    let [out, published, list] = args else {
        bail!("update-answer models needs three files\n\n{USAGE}");
    };
    let mut answer = read(published, identity)?;
    ensure!(
        !answer.files.is_empty(),
        "the published answer offers no file: its models change with the next release"
    );
    let models = listed_in(list)?;
    ensure!(
        !models.is_empty(),
        "the list is empty, which would bring every built-in model back"
    );
    ensure!(
        BTreeSet::from_iter(&models) != BTreeSet::from_iter(&answer.claude_models),
        "the published answer already lists exactly these models"
    );
    answer.claude_models = models;
    answer.serial = answer
        .serial
        .checked_add(1)
        .context("no serial is left after the published answer's")?;
    write(out, &answer, identity, &key()?)
}

/// The model IDs in the file at `path`, one a line.
fn listed_in(path: &str) -> Result<Vec<String>> {
    let list = fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
    Ok(list.split_whitespace().map(str::to_owned).collect())
}

/// Signs `answer` with `secret` and writes it as the new file `out`, once it reads back as a
/// copy of `identity` would read it.
fn write(
    out: &str,
    answer: &Answer,
    identity: &ProductIdentity,
    secret: &Secret<String>,
) -> Result<()> {
    let mut body = serde_json::to_vec_pretty(answer)?;
    body.push(b'\n');
    let (ed25519, slh_dsa) = signatures(secret, &update::signed(&body))?;
    let sealed = update::seal(&ed25519, &slh_dsa, &body);
    ensure!(
        sealed.len() <= MAX_BYTES,
        "the answer is {} bytes; a copy reads at most {MAX_BYTES}",
        sealed.len()
    );
    let read = open(&sealed, identity).with_context(|| {
        let name = identity.display_name;
        format!("a copy of {name} wouldn't take this answer; is the key one of its update keys?")
    })?;
    ensure!(read == *answer, "the answer doesn't read back as written");
    File::create_new(out)
        .and_then(|mut file| file.write_all(&sealed))
        .with_context(|| format!("writing {out}, which must be a new file"))?;
    println!(
        "{out}: {} {} serial {}",
        answer.product, answer.version, answer.serial
    );
    Ok(())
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
    let answer = read(path, &identity)?;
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

/// The answer in the file at `path`, which a key of `identity` signed.
fn read(path: &str, identity: &ProductIdentity) -> Result<Answer> {
    let file = fs::read(path).with_context(|| format!("reading {path}"))?;
    open(&file, identity).with_context(|| format!("{path} for {}", identity.display_name))
}

/// Reads an answer as a new profile of `identity` would, with ring checking the Ed25519
/// signature and `slh-dsa` the other.
fn open(file: &[u8], identity: &ProductIdentity) -> Result<Answer, Refusal> {
    Answer::open(
        file,
        identity,
        0,
        |key, message, signature| {
            UnparsedPublicKey::new(&ED25519, key)
                .verify(message, signature)
                .is_ok()
        },
        |key, message, signature| {
            let key = VerifyingKey::<Sha2_128f>::try_from(key.as_slice());
            let signature = slh_dsa::Signature::try_from(signature.as_slice());
            let (Ok(key), Ok(signature)) = (key, signature) else {
                return false;
            };
            key.verify(message, &signature).is_ok()
        },
    )
}

/// The two key pairs of a secret key. No failure says anything of the secret.
fn pair(secret: &Secret<String>) -> Result<(Ed25519KeyPair, SigningKey<Sha2_128f>)> {
    const PARTS: &str = "a signing key is 192 lowercase hex digits: the Ed25519 seed's 64, then \
                         the SLH-DSA secret key's 128";
    let (seed, rest) = secret.expose().split_at_checked(64).context(PARTS)?;
    let seed = update::unhex::<32>(seed.as_bytes()).context(PARTS)?;
    let rest = update::unhex::<64>(rest.as_bytes()).context(PARTS)?;
    let ed25519 = Ed25519KeyPair::from_seed_unchecked(&seed)
        .map_err(|rejected| anyhow::anyhow!("the signing key was refused: {rejected}"))?;
    let slh_dsa = SigningKey::<Sha2_128f>::try_from(rest.as_slice())
        .ok()
        .context("the signing key's SLH-DSA part was refused")?;
    // An SLH-DSA secret key carries its public half, and loading it recomputes nothing. One
    // whose seed changed since it was made would name the right half and sign what no copy
    // takes. A change in its second 16 bytes passes: they only vary a signature.
    let tried = slh_dsa.verifying_key().verify(TRIAL, &slh_dsa.sign(TRIAL));
    ensure!(
        tried.is_ok(),
        "the signing key is damaged: its SLH-DSA part doesn't sign for its own public half"
    );
    Ok((ed25519, slh_dsa))
}

/// Both signatures of a secret key over `message`. SLH-DSA signs as FIPS 205 does with no
/// context and no fresh randomness, so the same answer signed again is the same file.
fn signatures(
    secret: &Secret<String>,
    message: &[u8],
) -> Result<(Ed25519Signature, SlhDsaSignature)> {
    let (ed25519, slh_dsa) = pair(secret)?;
    Ok((
        ed25519.sign(message).as_ref().try_into()?,
        slh_dsa.sign(message).to_bytes().as_slice().try_into()?,
    ))
}

/// The public halves of a secret key, a line each, as `constants.rs` writes an update key.
fn public(secret: &Secret<String>) -> Result<String> {
    let (ed25519, slh_dsa) = pair(secret)?;
    let (ed25519, slh_dsa) = (ed25519.public_key(), slh_dsa.verifying_key().to_bytes());
    Ok(format!("{}\n{}", hex(ed25519.as_ref()), hex(&slh_dsa)))
}

/// Writes a new SLH-DSA-SHA2-128f secret key from the system's random numbers, what a secret
/// key holds after its Ed25519 seed, as a line to `caught`: the output when it isn't a terminal,
/// which would show it. The key is written nowhere else.
fn new_half(caught: Option<impl std::io::Write>) -> Result<()> {
    let mut caught = caught.context(
        "a new half is a secret: catch it in a pipe or a shell variable; printed here it would show",
    )?;
    let made = SigningKey::<Sha2_128f>::new(&mut UnwrapErr(getrandom::SysRng));
    writeln!(caught, "{}", hex(&made.to_bytes())).context("writing the new half")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, byte| {
        write!(hex, "{byte:02x}").expect("writing to a string");
        hex
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch;

    /// RFC 8032's second test vector, then the second key of NIST's tests: the spare stand-in
    /// key's secret.
    const SPARE_SECRET: &str = concat!(
        "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
        "78a3b9a30a64b22481be7ce83356751ac6228eac665bff7cf19a0b43e29869b8",
        "e60c9307fe28b2658c02691ed88c4eacbc5f78469e7dc99bef209373ea480a8f",
    );
    const BODY: &[u8] = br#"{"product":"Kumochi Gate","serial":1,"version":"1.0.0","notes":"https://example.test/n","files":{},"claude_models":[]}"#;

    /// Two secret keys whose public halves stand in for Kumochi's, since the secret halves of
    /// its own are never here: a made-up Ed25519 seed, then the third and the fourth key of
    /// NIST's tests, since an SLH-DSA secret key can't be made up.
    const MADE_UP: [&str; 2] = [
        concat!(
            "5555555555555555555555555555555555555555555555555555555555555555",
            "b5631a295c5501ea08ba10124dd110cf1b3b2825580d30622f25850fd62fe21c",
            "03c01c9cafd042ff3c1c1aea71c5ea6ae4775f8c591b277ab9fab18c2b887bba",
        ),
        concat!(
            "6666666666666666666666666666666666666666666666666666666666666666",
            "752364b11c55174659b4f7fb2ddc81df0365d75a7cc3291a18481e1acf6435c6",
            "cd5fe6e49fc41d8235a6afec23aa4ef68ff25fd2b175c845d1c119e4a114927d",
        ),
    ];
    const NOTES: &str = "https://example.test/notes";

    fn key(secret: &str) -> Secret<String> {
        Secret::new(secret.to_owned())
    }

    /// The Ed25519 seed of `first` with the SLH-DSA secret key of `second`.
    fn mixed(first: &str, second: &str) -> String {
        format!("{}{}", &first[..64], &second[64..])
    }

    fn sealed(secret: &str, message: &[u8]) -> Vec<u8> {
        let (ed25519, slh_dsa) = signatures(&key(secret), message).expect("signatures");
        update::seal(&ed25519, &slh_dsa, BODY)
    }

    /// The key `constants.rs` lists for `secret`: what `public` prints, read back.
    fn listed(secret: &str) -> update::PublicKey {
        let public = public(&key(secret)).expect("public");
        let (ed25519, slh_dsa) = public.split_once('\n').expect("a line for each half");
        update::PublicKey {
            ed25519: update::unhex(ed25519.as_bytes()).expect("the Ed25519 half"),
            slh_dsa: update::unhex(slh_dsa.as_bytes()).expect("the SLH-DSA half"),
        }
    }

    /// Whether `error` says any of `secret`'s parts.
    fn repeats(error: &anyhow::Error, secret: &str) -> bool {
        let said = format!("{error:#} {error:?}");
        let mut parts = secret.as_bytes().chunks(64).map(String::from_utf8_lossy);
        parts.any(|part| said.contains(&*part))
    }

    fn and<'a>(full: &[&'a str], more: &[&'a str]) -> Vec<&'a str> {
        [full, more].concat()
    }

    /// Kumochi with made-up keys, since the secret halves of its own are never here.
    fn kumochi() -> ProductIdentity {
        ProductIdentity {
            update_keys: Vec::leak(MADE_UP.map(listed).to_vec()),
            ..ProductIdentity::RELEASE
        }
    }

    fn run_with(args: &[&str]) -> Result<()> {
        run(args.iter().map(|&arg| arg.to_owned()))
    }

    #[test]
    fn the_rehearsal_seeds_are_the_stand_in_keys_secret_halves() {
        for (secret, trusted) in [REHEARSAL_SECRET, SPARE_SECRET]
            .into_iter()
            .zip(ProductIdentity::GATE.update_keys)
        {
            assert_eq!(listed(secret), *trusted);
        }
        assert_eq!(ProductIdentity::GATE.update_keys.len(), 2);
    }

    /// A new half completes a secret key, and `public` prints the public half that key names.
    /// A key with one digit of its SLH-DSA seed changed still names that half, so only signing
    /// with it shows the damage: `public` says so instead of printing a half the key can't
    /// sign for. Neither a terminal nor a failure shows anything of a secret.
    #[test]
    fn a_new_half_completes_a_key_and_a_damaged_key_is_not_one() {
        let shown = new_half(None::<Vec<u8>>).expect_err("a terminal would show it");
        assert!(shown.to_string().contains("pipe"), "{shown}");
        let mut caught = Vec::new();
        new_half(Some(&mut caught)).expect("caught");
        let half = std::str::from_utf8(&caught).expect("text");
        let half = half.strip_suffix('\n').expect("a line");
        assert_eq!(half.len(), 128);
        let secret = format!("{}{half}", &MADE_UP[0][..64]);
        assert_eq!(
            listed(&secret).slh_dsa,
            update::unhex(&half.as_bytes()[64..]).expect("its public half")
        );

        let other = if secret.as_bytes()[64] == b'0' {
            "1"
        } else {
            "0"
        };
        let damaged = format!("{}{other}{}", &secret[..64], &secret[65..]);
        let refused = public(&key(&damaged)).expect_err("a damaged key");
        assert!(refused.to_string().contains("damaged"), "{refused}");
        assert!(!repeats(&refused, &damaged), "the failure repeats the key");
    }

    /// The key comes from the environment when it is named there, also when that is empty, as
    /// a secret GitHub doesn't have is: then nothing signs, and the input isn't asked.
    #[test]
    fn the_secret_key_is_the_named_one_or_else_the_first_line_of_the_input() {
        let read = |named: Option<&str>| {
            let piped = Some("first\r\nsecond\n".as_bytes());
            let secret = secret(named.map(OsString::from), piped);
            secret.expect("read").expose().clone()
        };
        assert_eq!(read(Some("named")), "named");
        assert_eq!(read(Some("")), "");
        assert_eq!(read(None), "first");
    }

    /// A key typed at a terminal would show on the screen and stay in its scrollback. So
    /// without the variable an input that isn't piped is never read: the run stops and says
    /// how a key is given. With the variable the terminal isn't asked either.
    #[test]
    fn no_key_is_read_from_a_terminal() {
        let terminal = None::<&[u8]>;
        let stopped = secret(None, terminal).expect_err("nothing was piped");
        let said = format!("{stopped:#}");
        assert!(said.contains(KEY) && said.contains("pipe"), "{said}");
        let named = secret(Some("named".into()), terminal).expect("named");
        assert_eq!(named.expose(), "named");
    }

    /// A release answer is made only with everything publishing needs: this checkout's
    /// version, the serial after the published answer's, which a key of Kumochi signed, or 1
    /// with `--first`, the model list, a file for both of Kumochi's systems or for none, and
    /// a key of Kumochi. A refusal writes nothing and never repeats the key.
    #[test]
    fn a_release_answer_needs_what_publishing_needs_and_a_key_of_kumochi() {
        let dir = scratch::dir("update-answer-release");
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let (setup, none, many) = (path("Setup.exe"), path("none.txt"), path("many.txt"));
        fs::write(&setup, b"hello").expect("setup");
        fs::write(&none, "").expect("no models");
        fs::write(&many, "claude-some-model\n".repeat(4096)).expect("many models");
        let kumochi = kumochi();
        let make = |secret: &str, identity: &ProductIdentity, args: &[&str]| {
            let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
            make_for(&args, identity, || Ok(key(secret)))
        };
        let version = env!("CARGO_PKG_VERSION");
        let windows = format!("windows-x86_64={setup}=https://example.test/Setup.exe");
        let mac = format!("macos-aarch64={setup}=https://example.test/Kumochi.zip");
        let linux = format!("linux-x86_64={setup}=https://example.test/Kumochi");
        let plain = format!("windows-x86_64={setup}=http://example.test/Setup.exe");
        let (first, second, gate) = (path("first"), path("second"), path("gate"));
        let models = ["--models", none.as_str()];
        let begun = [[&first, version, "1", NOTES].as_slice(), &models].concat();
        let begun = [begun.as_slice(), &["--first", &windows, &mac]].concat();
        make(MADE_UP[0], &kumochi, &begun).expect("the first answer");
        let next = [
            &second, version, "2", NOTES, "--after", &first, &mac, &windows,
        ];
        let next = [next.as_slice(), &models].concat();
        make(MADE_UP[1], &kumochi, &next).expect("the spare key signs the next");
        let taken = read(&second, &kumochi).expect("opens");
        assert_eq!((taken.product.as_str(), taken.serial), ("Kumochi", 2));
        assert!(taken.claude_models.is_empty() && taken.files.len() == 2);
        let rehearsed = ["--rehearsal", &gate, "1.0.0", "2", NOTES];
        make(MADE_UP[0], &kumochi, &rehearsed).expect("a rehearsal needs none of it");

        let third = path("third");
        let refused = |why: &str, secret: &str, identity, head: [&str; 3], tail: &[&str]| {
            let args = [head.as_slice(), &[NOTES], tail].concat();
            let error = make(secret, identity, &args).expect_err(why);
            assert!(!repeats(&error, secret), "{why} repeats the key");
            assert!(!dir.join("third").exists(), "{why} wrote an answer");
        };
        let new = [third.as_str(), version, "3"];
        let after = ["--after", second.as_str()];
        let full = [after.as_slice(), &models].concat();
        let with = |more| and(&full, more);
        let unkeyed = [["--first"].as_slice(), &models].concat();
        for (why, head, tail) in [
            ("another version", [&third, "9.9.9", "3"], with(&[])),
            ("the same serial", [&third, version, "2"], with(&[])),
            ("a serial too far", [&third, version, "4"], with(&[])),
            ("a first answer that isn't 1", new, unkeyed.clone()),
            ("a file for one system only", new, with(&[&windows])),
            ("an answer that exists", [&first, version, "3"], with(&[])),
            ("both --after and --first", new, with(&["--first"])),
            ("a system Kumochi doesn't have", new, with(&[&linux])),
            ("a system twice", new, with(&[&mac, &mac])),
            ("a file that isn't on https", new, with(&[&plain])),
            ("neither --after nor --first", new, models.to_vec()),
            ("no model list", new, after.to_vec()),
            (
                "a published answer that isn't Kumochi's",
                new,
                [["--after", &gate].as_slice(), &models].concat(),
            ),
            (
                "more than a copy reads",
                new,
                [after.as_slice(), &["--models", &many]].concat(),
            ),
        ] {
            refused(why, MADE_UP[0], &kumochi, head, &tail);
        }
        let (release, one) = (&ProductIdentity::RELEASE, [&third, version, "1"]);
        refused(
            "a key that isn't Kumochi's",
            MADE_UP[0],
            release,
            one,
            &unkeyed,
        );
        let kept = read(&first, &kumochi).expect("opens");
        assert_eq!(kept.serial, 1, "unchanged");
        let good = [new.as_slice(), &[NOTES], &full].concat();
        make(MADE_UP[0], &kumochi, &good).expect("the third, which takes a version back");
        assert!(read(&third, &kumochi).expect("opens").files.is_empty());
    }

    /// Only a whole key of Kumochi signs its answer: not a seed no key has, not one key's
    /// Ed25519 seed with the other's SLH-DSA key, not a damaged key, and not the Ed25519 seed
    /// alone that the first format took, which is told what a key holds now.
    #[test]
    fn only_a_whole_key_of_kumochi_signs_its_answer() {
        let dir = scratch::dir("update-answer-keys");
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let (out, models) = (path("answer"), path("models"));
        fs::write(&models, "").expect("no models");
        let kumochi = kumochi();
        let version = env!("CARGO_PKG_VERSION");
        let args = [&out, version, "1", NOTES, "--first", "--models", &models].map(str::to_owned);
        let make = |secret: &str| make_for(&args, &kumochi, || Ok(key(secret)));
        let unknown = mixed(&"7".repeat(64), MADE_UP[0]);
        let halves = mixed(MADE_UP[0], MADE_UP[1]);
        let damaged = MADE_UP[0].replacen("b563", "b564", 1);
        // With each, whether the refusal says what a key holds.
        for (why, secret, told) in [
            ("an unknown Ed25519 seed", unknown.as_str(), false),
            ("the halves of two keys", &halves, false),
            ("a damaged key", &damaged, false),
            ("a key that isn't one", &"Z".repeat(192), true),
            ("an Ed25519 seed alone", &MADE_UP[0][..64], true),
        ] {
            let error = make(secret).expect_err(why);
            assert!(!repeats(&error, secret), "{why} repeats the key");
            assert!(!dir.join("answer").exists(), "{why} wrote an answer");
            let said = error.to_string();
            let parts = said.contains("Ed25519") && said.contains("SLH-DSA");
            assert_eq!(parts, told, "{why}: {said}");
        }
        make(MADE_UP[1]).expect("either key alone signs");
    }

    /// A published answer for a version older than this checkout's.
    fn older_offer(identity: &ProductIdentity) -> Answer {
        Answer {
            product: identity.display_name.to_owned(),
            version: Version::parse("0.0.1-beta.2").expect("older version"),
            serial: 1,
            notes: NOTES.to_owned(),
            files: SYSTEMS
                .map(|system| {
                    (
                        system.to_owned(),
                        update::File {
                            url: NOTES.to_owned(),
                            size: 1,
                            sha256: "a".repeat(64),
                        },
                    )
                })
                .into(),
            claude_models: Vec::new(),
        }
    }

    /// Changing the models never changes what is offered, also when main is ahead of the
    /// published version. Without an offer, without models, or with the same models in another
    /// order, nothing is signed.
    #[test]
    fn new_models_keep_the_published_offer() {
        let dir = scratch::dir("update-answer-models");
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let (old, list) = (path("old"), path("models"));
        let identity = kumochi();
        let mut prior = older_offer(&identity);
        prior.claude_models = ["claude-one", "claude-two"].map(str::to_owned).into();
        write(&old, &prior, &identity, &key(MADE_UP[0])).expect("published answer");
        let models = |out: &str, published: &str, ids: &str| {
            fs::write(&list, ids).expect("models");
            let args = [path(out), published.to_owned(), list.clone()];
            models_for(&args, &identity, || Ok(key(MADE_UP[1])))
        };

        models("new", &old, "claude-two\nclaude-three\n").expect("new models");
        let expected = Answer {
            serial: 2,
            claude_models: ["claude-two", "claude-three"].map(str::to_owned).into(),
            ..prior.clone()
        };
        assert_eq!(read(&path("new"), &identity).expect("opens"), expected);

        models("same", &old, "claude-two\nclaude-one\n").expect_err("the same models");
        models("empty", &old, "\n").expect_err("no models");
        let withdrawn = path("withdrawn");
        prior.files.clear();
        write(&withdrawn, &prior, &identity, &key(MADE_UP[0])).expect("withdrawn");
        models("unoffered", &withdrawn, "claude-two\n").expect_err("nothing is offered");
        for refused in ["same", "empty", "unoffered"] {
            assert!(!dir.join(refused).exists(), "{refused}");
        }
    }

    #[test]
    fn only_a_withdrawal_uses_the_published_version_when_main_is_ahead() {
        let dir = scratch::dir("withdraw");
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let (old, out, models) = (path("old"), path("new"), path("models"));
        fs::write(&models, "").expect("no models");
        let identity = kumochi();
        let prior = older_offer(&identity);
        write(&old, &prior, &identity, &key(MADE_UP[0])).expect("published answer");
        let make = |version: &str, options: &[&str]| {
            let args = [
                &out, version, "2", NOTES, "--after", &old, "--models", &models,
            ];
            let args = and(&args, options)
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            make_for(&args, &identity, || Ok(key(MADE_UP[1])))
        };
        let version = prior.version.to_string();
        let files = SYSTEMS.map(|system| format!("{system}={old}={NOTES}"));
        let first = [
            &out,
            version.as_str(),
            "1",
            NOTES,
            "--first",
            "--models",
            &models,
        ]
        .map(str::to_owned);
        assert!(make_for(&first, &identity, || Ok(key(MADE_UP[1]))).is_err());
        assert!(make(&version, &[&files[0], &files[1]]).is_err());
        assert!(make("0.0.1-beta.3", &[]).is_err());
        assert!(make(env!("CARGO_PKG_VERSION"), &[]).is_err());
        let withdrawn = make(&version, &[]).expect("withdraw the old release");
        assert_eq!(withdrawn.version, prior.version);
        assert!(withdrawn.files.is_empty());
    }

    #[test]
    fn only_a_stand_in_keys_signature_over_the_prefixed_body_opens_a_gate_answer() {
        let gate = ProductIdentity::GATE;
        let message = update::signed(BODY);
        let good = sealed(REHEARSAL_SECRET, &message);
        assert_eq!(open(&good, &gate).map(|answer| answer.serial), Ok(1));
        assert_eq!(
            open(&sealed(SPARE_SECRET, &message), &gate).map(|answer| answer.serial),
            Ok(1),
            "the spare key signs too"
        );

        let mut body_changed = good.clone();
        *body_changed.last_mut().expect("body") = b' ';
        // The first digit of each signature: the line is the Ed25519 one's 128, then the other.
        let changed = |at: usize| {
            let mut changed = good.clone();
            changed[at] = if good[at] == b'0' { b'1' } else { b'0' };
            changed
        };
        let halves = mixed(REHEARSAL_SECRET, SPARE_SECRET);
        let unknown_key = sealed(&mixed(&"7".repeat(64), REHEARSAL_SECRET), &message);
        let no_prefix = sealed(REHEARSAL_SECRET, BODY);
        for (what, file) in [
            ("a changed body", body_changed),
            ("a changed Ed25519 signature", changed(0)),
            ("a changed SLH-DSA signature", changed(128)),
            ("an unknown Ed25519 key", unknown_key),
            (
                "the halves of both stand-in keys",
                sealed(&halves, &message),
            ),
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
            "a rehearsal answer never checks as a release"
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
        let after = ["--after", answer.as_str()];
        let follows = |serial: &str| {
            let name = path(&format!("after-{serial}"));
            let rehearsal = ["make", "--rehearsal", &name, "1.0.0", serial, NOTES];
            run_with(&[rehearsal.as_slice(), after.as_slice()].concat())
        };
        follows("5").expect("a rehearsal may follow a rehearsal answer");
        assert!(
            follows("4").is_err() && follows("6").is_err(),
            "only as the next serial"
        );

        fs::write(&setup, b"hullo").expect("another file of the same size");
        assert!(run_with(&["check", "--rehearsal", &answer, "1.0.0-beta.1", &on_file]).is_err());
        let other = format!("macos-aarch64={setup}");
        assert!(run_with(&["check", "--rehearsal", &answer, "1.0.0-beta.1", &other]).is_err());
    }
}
