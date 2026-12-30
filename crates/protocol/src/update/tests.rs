use super::*;

const KEYS: [PublicKey; 2] = [[1; 32], [2; 32]];
const EDITION: ProductIdentity = ProductIdentity {
    update_keys: &KEYS,
    ..ProductIdentity::GATE
};
const UNKEYED: ProductIdentity = ProductIdentity {
    update_keys: &[],
    ..ProductIdentity::GATE
};
const HASH: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

fn body(product: &str, serial: u64, version: &str, hash: &str) -> String {
    format!(
        r#"{{"product":"{product}","serial":{serial},"version":"{version}","notes":"https://example.test/notes",
"files":{{"windows-x86_64":{{"url":"https://example.test/Setup.exe","size":20727539,"sha256":"{hash}"}}}},
"claude_models":["claude-one","claude-two"],"added_later":true}}"#
    )
}

fn gate(serial: u64, version: &str) -> String {
    body("Kumochi Gate", serial, version, HASH)
}

fn file(body: &str) -> Vec<u8> {
    format!("{}\n{body}", "ab".repeat(64)).into_bytes()
}

fn any_key(_: &PublicKey, _: &[u8], _: &Signature) -> bool {
    true
}

fn open(body: &str) -> Result<Answer, Refusal> {
    Answer::open(&file(body), &EDITION, 0, any_key)
}

#[test]
fn a_signed_answer_reads_as_written_and_ignores_a_later_field() {
    let answer = open(&gate(3, "1.0.0-beta.2")).expect("a signed answer");
    assert_eq!(answer.product, "Kumochi Gate");
    assert_eq!(answer.serial, 3);
    assert_eq!(
        answer.version,
        Version::parse("1.0.0-beta.2").expect("version")
    );
    assert_eq!(answer.notes, "https://example.test/notes");
    assert_eq!(
        answer.files,
        BTreeMap::from([(
            "windows-x86_64".to_owned(),
            File {
                url: "https://example.test/Setup.exe".to_owned(),
                size: 20_727_539,
                sha256: HASH.to_owned(),
            }
        )])
    );
    assert_eq!(answer.claude_models, ["claude-one", "claude-two"]);
}

#[test]
fn nothing_is_read_until_one_of_the_editions_keys_has_signed() {
    let good = gate(1, "1.0.0");
    let second_only = |key: &PublicKey, message: &[u8], signature: &Signature| {
        assert_eq!(
            message,
            [b"kumochi-update-1\0".as_slice(), good.as_bytes()].concat(),
            "the key signs the prefix and the body, without the signature line"
        );
        assert_eq!(signature, &[0xab; 64]);
        *key == KEYS[1]
    };
    assert!(
        Answer::open(&file(&good), &EDITION, 0, second_only).is_ok(),
        "the spare key signs as well as the first"
    );
    // A body that is no answer at all is still refused for its signature, not for its content.
    assert_eq!(
        Answer::open(&file("not json"), &EDITION, 0, |_, _, _| false),
        Err(Refusal::Signature)
    );
    assert_eq!(
        Answer::open(&file(&good), &UNKEYED, 0, any_key),
        Err(Refusal::Signature),
        "an edition without keys has no answer"
    );
}

#[test]
fn each_refusal_has_its_own_cause() {
    let largest = {
        let mut file = file(&gate(1, "1.0.0"));
        file.resize(MAX_BYTES, b' ');
        file
    };
    assert!(Answer::open(&largest, &EDITION, 0, any_key).is_ok());
    let one_over = [largest.as_slice(), b" "].concat();
    assert_eq!(
        Answer::open(&one_over, &EDITION, 0, any_key),
        Err(Refusal::TooLarge)
    );

    let unsigned: [&[u8]; 5] = [
        b"",
        b"abab",
        &"ab".repeat(64).into_bytes(),
        &format!("{}\n{{}}", "AB".repeat(64)).into_bytes(),
        &format!("{}\n{{}}", "ab".repeat(63)).into_bytes(),
    ];
    for file in unsigned {
        assert_eq!(
            Answer::open(file, &EDITION, 0, any_key),
            Err(Refusal::Unsigned),
            "{} bytes",
            file.len()
        );
    }

    let whole = gate(1, "1.0.0");
    let cases = [
        ("", Refusal::Malformed),
        ("not json", Refusal::Malformed),
        (&whole[..whole.len() - 1], Refusal::Malformed),
        (&whole.replace(r#""serial":1,"#, ""), Refusal::Malformed),
        (&gate(1, "1.0"), Refusal::Malformed),
        (
            &body("Kumochi Gate", 1, "1.0.0", &HASH[1..]),
            Refusal::Malformed,
        ),
        (
            &body("Kumochi Gate", 1, "1.0.0", &HASH.to_uppercase()),
            Refusal::Malformed,
        ),
        (&body("Kumochi", 1, "1.0.0", HASH), Refusal::Product),
        // What is wrong with the answer itself is said before whom it is for.
        (&body("Kumochi", 1, "1.0.0", &HASH[1..]), Refusal::Malformed),
        (
            &whole.replace(
                r#""files":{"#,
                r#""files":{"windows-x86_64":{"url":"https://example.test/a","size":1,"sha256":"HASH"},"#,
            )
            .replace("HASH", HASH),
            Refusal::Malformed,
        ),
    ];
    for (body, refusal) in cases {
        assert_eq!(open(body), Err(refusal), "{body}");
    }
}

#[test]
fn a_lower_serial_is_a_replay_and_the_same_one_is_not() {
    let at = |serial| Answer::open(&file(&gate(serial, "1.0.0")), &EDITION, 7, any_key);
    assert_eq!(at(6), Err(Refusal::Replayed));
    assert_eq!(at(7).map(|answer| answer.serial), Ok(7));
    assert_eq!(at(8).map(|answer| answer.serial), Ok(8));
}

#[test]
fn only_a_higher_version_on_a_listed_system_is_offered() {
    let offered = |answer: &str, running: &str, system: &str| {
        open(&gate(1, answer))
            .expect("answer")
            .newer(&Version::parse(running).expect("running"), system)
            .map(|file| file.size)
    };
    let cases = [
        (
            "1.0.0-beta.2",
            "1.0.0-beta.1",
            "windows-x86_64",
            Some(20_727_539),
        ),
        (
            "1.0.0-beta.10",
            "1.0.0-beta.9",
            "windows-x86_64",
            Some(20_727_539),
        ),
        ("1.0.0", "1.0.0-beta.9", "windows-x86_64", Some(20_727_539)),
        ("1.0.0-beta.2", "1.0.0-beta.2", "windows-x86_64", None),
        ("1.0.0-beta.2", "1.0.0", "windows-x86_64", None),
        ("1.0.0", "1.0.1", "windows-x86_64", None),
        ("1.0.0+build.2", "1.0.0", "windows-x86_64", None),
        ("1.0.0+build.2", "1.0.0+build.1", "windows-x86_64", None),
        (
            "1.0.1+build.1",
            "1.0.0+build.2",
            "windows-x86_64",
            Some(20_727_539),
        ),
        ("1.0.0", "0.9.0", "macos-aarch64", None),
    ];
    for (answer, running, system, file) in cases {
        assert_eq!(
            offered(answer, running, system),
            file,
            "{answer} offered to {running} on {system}"
        );
    }
}

#[test]
fn a_sealed_file_is_the_hex_signature_a_newline_and_the_body() {
    assert_eq!(signed(b"body"), b"kumochi-update-1\0body");
    let mut signature = [0xab; 64];
    signature[0] = 0x0f;
    let sealed = seal(&signature, b"body");
    assert_eq!(sealed, format!("0f{}\nbody", "ab".repeat(63)).into_bytes());
    assert_eq!(unhex::<64>(&sealed[..128]), Some(signature));
}

#[test]
fn hex_is_exactly_twice_the_bytes_in_lowercase() {
    assert_eq!(unhex::<2>(b"00ff"), Some([0, 255]));
    assert_eq!(unhex::<2>(b"09af"), Some([9, 175]));
    for text in [&b""[..], b"00f", b"00ff0", b"00FF", b"00fg", b"0 ff"] {
        assert_eq!(unhex::<2>(text), None, "{text:?}");
    }
}
