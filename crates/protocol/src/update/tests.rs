use super::*;

const KEYS: [PublicKey; 2] = [
    PublicKey {
        ed25519: [1; 32],
        slh_dsa: [2; 32],
    },
    PublicKey {
        ed25519: [3; 32],
        slh_dsa: [4; 32],
    },
];
/// The bytes of both signatures: a line is twice as many hex digits.
const SIGNATURES: usize = 64 + 17_088;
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
    format!("{}\n{body}", "ab".repeat(SIGNATURES)).into_bytes()
}

/// Reads `file` with both checks passing for every key.
fn admit(file: &[u8], identity: &ProductIdentity, accepted: u64) -> Result<Answer, Refusal> {
    Answer::open(file, identity, accepted, |_, _, _| true, |_, _, _| true)
}

fn open(body: &str) -> Result<Answer, Refusal> {
    admit(&file(body), &EDITION, 0)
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
    // An answer whose Ed25519 signature the half `ed25519` made, and whose SLH-DSA one `slh_dsa`.
    let made_by = |body: &str, ed25519: [u8; 32], slh_dsa: [u8; 32]| {
        let signed = [b"kumochi-update-2\0".as_slice(), body.as_bytes()].concat();
        Answer::open(
            &file(body),
            &EDITION,
            0,
            |key, message, signature| {
                assert_eq!(message, signed, "the prefix and the body, without the line");
                assert_eq!(signature, &[0xab; 64]);
                *key == ed25519
            },
            |key, message, signature| {
                assert_eq!(message, signed, "both halves sign the same bytes");
                assert!(signature.iter().all(|&byte| byte == 0xab));
                *key == slh_dsa
            },
        )
    };
    let good = gate(1, "1.0.0");
    let [main, spare] = KEYS;
    assert!(made_by(&good, main.ed25519, main.slh_dsa).is_ok());
    assert!(
        made_by(&good, spare.ed25519, spare.slh_dsa).is_ok(),
        "the spare key signs as well as the first"
    );
    // A body that is no answer at all is still refused for its signatures, not for its content.
    let other = [9; 32];
    for (what, ed25519, slh_dsa) in [
        (
            "main's Ed25519, the spare's SLH-DSA",
            main.ed25519,
            spare.slh_dsa,
        ),
        (
            "the spare's Ed25519, main's SLH-DSA",
            spare.ed25519,
            main.slh_dsa,
        ),
        ("the Ed25519 signature alone", main.ed25519, other),
        ("the SLH-DSA signature alone", other, main.slh_dsa),
        ("neither", other, other),
    ] {
        assert_eq!(
            made_by("not json", ed25519, slh_dsa),
            Err(Refusal::Signature),
            "{what}"
        );
    }
    assert_eq!(
        admit(&file(&good), &UNKEYED, 0),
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
    assert!(admit(&largest, &EDITION, 0).is_ok());
    let one_over = [largest.as_slice(), b" "].concat();
    assert_eq!(admit(&one_over, &EDITION, 0), Err(Refusal::TooLarge));

    let line = "ab".repeat(SIGNATURES);
    let unsigned: [&[u8]; 7] = [
        b"",
        b"abab",
        line.as_bytes(),
        // The Ed25519 signature alone, as the first format had it.
        &format!("{}\n{{}}", "ab".repeat(64)).into_bytes(),
        &format!("A{}\n{{}}", &line[1..]).into_bytes(),
        &format!("{}B\n{{}}", &line[1..]).into_bytes(),
        &format!("{}\n{{}}", &line[1..]).into_bytes(),
    ];
    for file in unsigned {
        assert_eq!(
            admit(file, &EDITION, 0),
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
    let at = |serial| admit(&file(&gate(serial, "1.0.0")), &EDITION, 7);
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
fn a_sealed_file_is_both_signatures_on_one_hex_line_a_newline_and_the_body() {
    assert_eq!(signed(b"body"), b"kumochi-update-2\0body");
    let mut ed25519 = [0xab; 64];
    ed25519[0] = 0x0f;
    let second = "cd".repeat(17_088);
    let slh_dsa: SlhDsaSignature = unhex(second.as_bytes()).expect("hex");
    let sealed = seal(&ed25519, &slh_dsa, b"body");
    assert_eq!(
        sealed,
        format!("0f{}{second}\nbody", "ab".repeat(63)).into_bytes()
    );
    assert_eq!(unhex::<64>(&sealed[..128]), Some(ed25519));
}

#[test]
fn hex_is_exactly_twice_the_bytes_in_lowercase() {
    assert_eq!(unhex::<2>(b"00ff"), Some([0, 255]));
    assert_eq!(unhex::<2>(b"09af"), Some([9, 175]));
    for text in [&b""[..], b"00f", b"00ff0", b"00FF", b"00fg", b"0 ff"] {
        assert_eq!(unhex::<2>(text), None, "{text:?}");
    }
}
