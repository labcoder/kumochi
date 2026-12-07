use kumochi_protocol::constants::{
    ANTHROPIC_KEY_ACCOUNT, INSTANCE_SERVICE, account_targets, generation_target,
};
use objc2_core_foundation::{CFBoolean, CFDictionary};
use objc2_security::{
    kSecAttrAccessControl, kSecAttrAccessGroup, kSecAttrAccessible,
    kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly, kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
    kSecAttrAccount, kSecAttrService, kSecAttrSynchronizable, kSecClass, kSecClassGenericPassword,
    kSecMatchLimit, kSecMatchLimitOne, kSecReturnAttributes, kSecReturnData,
    kSecUseAuthenticationUI, kSecUseDataProtectionKeychain, kSecValueData,
};

use super::*;

macro_rules! constant {
    ($name:path) => {
        // SAFETY: reads one immutable Security framework constant that the loader initialized.
        unsafe { $name }
    };
}

type Pairs<'a> = Vec<(&'a CFString, &'a CFType)>;

const GROUP: &str = "PREFIX.ai.kumochi.dev.instance";
const HEX: &str = "00112233445566778899aabbccddeeff";

fn stage() -> Stage {
    Stage {
        group: GROUP.to_owned(),
    }
}

fn name(index: usize) -> String {
    generation_target(CREDENTIAL_SERVICE, "anthropic", HEX, index)
}

fn holds(dict: &ItemQuery, key: &CFString, want: &CFType) -> bool {
    dict.get(key).is_some_and(|value| *value == *want)
}

#[test]
fn every_query_pins_the_exact_chunk_in_the_instance_group_without_ui() {
    #[expect(
        deprecated,
        reason = "the item pins this value; its replacement needs LocalAuthentication"
    )]
    let ui_fail = constant!(objc2_security::kSecUseAuthenticationUIFail);
    let yes: &CFType = CFBoolean::new(true).as_ref();
    let no: &CFType = CFBoolean::new(false).as_ref();
    let value = CFData::from_bytes(&[7; 12]);
    let group = CFString::from_static_str(GROUP);
    let service = CFString::from_static_str("Kumochi Dev");
    let account = CFString::from_str(&name(1));
    let pinned: [(&CFString, &CFType); 7] = [
        (
            constant!(kSecClass),
            constant!(kSecClassGenericPassword).as_ref(),
        ),
        (constant!(kSecAttrAccessGroup), group.as_ref()),
        (constant!(kSecAttrService), service.as_ref()),
        (constant!(kSecAttrAccount), account.as_ref()),
        (constant!(kSecUseDataProtectionKeychain), yes),
        (constant!(kSecAttrSynchronizable), no),
        (constant!(kSecUseAuthenticationUI), ui_fail.as_ref()),
    ];
    let stage = stage();
    let one = constant!(kSecMatchLimitOne).as_ref();
    let cases: [(&str, ItemQuery, Pairs<'_>); 3] = [
        (
            "add",
            stage.add_attributes(&account, &value),
            vec![
                (
                    constant!(kSecAttrAccessible),
                    constant!(kSecAttrAccessibleWhenUnlockedThisDeviceOnly).as_ref(),
                ),
                (constant!(kSecValueData), value.as_ref()),
            ],
        ),
        (
            "read",
            stage.read_query(&account),
            vec![
                (constant!(kSecReturnData), yes),
                (constant!(kSecReturnAttributes), yes),
                (constant!(kSecMatchLimit), one),
            ],
        ),
        ("delete", stage.query(&account, &[]), vec![]),
    ];
    for (op, dict, extra) in &cases {
        assert_eq!(dict.len(), pinned.len() + extra.len(), "{op}: no other key");
        for (key, want) in pinned.iter().chain(extra) {
            assert!(holds(dict, key, want), "{op}: {key}");
        }
    }
}

#[test]
fn only_a_pasted_anthropic_generations_canonical_names_are_admitted() {
    for index in [0, 1] {
        assert_eq!(
            staged(&name(index)).map(|account| account.to_string()),
            Ok(name(index)),
            "{index}"
        );
    }
    let refused = [
        String::new(),
        ANTHROPIC_KEY_ACCOUNT.to_owned(),
        format!("{CREDENTIAL_SERVICE}/gen/anthropic/{HEX}"),
        generation_target(CREDENTIAL_SERVICE, "github", HEX, 0),
        generation_target(INSTANCE_SERVICE, "anthropic", HEX, 0),
        generation_target(CREDENTIAL_SERVICE, "anthropic", &HEX.to_uppercase(), 0),
        generation_target(CREDENTIAL_SERVICE, "anthropic", &HEX[1..], 0),
        generation_target(CREDENTIAL_SERVICE, "anthropic", &format!("{HEX}0"), 0),
        generation_target(CREDENTIAL_SERVICE, "anthropic", &HEX.replace('f', "g"), 0),
        generation_target(CREDENTIAL_SERVICE, "anthropic", HEX, 2),
        format!("{}/x", name(0)),
        format!("{CREDENTIAL_SERVICE}/gen/anthropic/{HEX}/01"),
        format!("{CREDENTIAL_SERVICE}/gen/anthropic/{HEX}/+1"),
        format!("{CREDENTIAL_SERVICE}/gen/anthropic/{HEX}/"),
    ];
    for account in refused
        .iter()
        .cloned()
        .chain(account_targets(CREDENTIAL_SERVICE))
    {
        assert_eq!(
            staged(&account).err(),
            Some(ItemError::Ineligible),
            "{account}"
        );
    }
}

#[test]
fn the_shell_only_writes_and_the_brain_only_reads() {
    assert_eq!(
        (StageWriter::ROLE, StageReader::ROLE),
        (Role::Shell, Role::Brain)
    );
}

#[test]
fn each_call_refuses_what_the_stage_doesnt_hold_before_any_item_call() {
    let writer = StageWriter(stage());
    let reader = StageReader(stage());
    let mut into = [0xEE_u8; CREDENTIAL_CHUNK_SIZE];
    assert_eq!(
        [
            writer.add("other", &[1]),
            writer.add(&name(0), &[]),
            writer.add(&name(0), &[1; CREDENTIAL_CHUNK_SIZE + 1]),
            reader.read("other", &mut into).map(drop),
            reader.delete("other"),
        ],
        [const { Err(ItemError::Ineligible) }; 5]
    );
    assert_eq!(into, [0xEE; CREDENTIAL_CHUNK_SIZE], "nothing copied");
}

#[test]
fn a_chunk_holds_1_to_2000_bytes() {
    for value in [vec![7], vec![9; CREDENTIAL_CHUNK_SIZE]] {
        let (account, view) = chunk(&name(1), &value).expect("a chunk");
        assert_eq!(
            (account.to_string(), view.to_vec()),
            (name(1), value.clone()),
            "{} bytes",
            value.len()
        );
    }
    for size in [0, CREDENTIAL_CHUNK_SIZE + 1] {
        assert_eq!(
            chunk(&name(0), &vec![1; size]).err(),
            Some(ItemError::Ineligible),
            "{size} bytes"
        );
    }
    assert_eq!(chunk("other", &[1]).err(), Some(ItemError::Ineligible));
}

#[test]
fn a_chunks_view_holds_its_bytes_and_releases_its_backing_once() {
    let before = RELEASED.with(std::cell::Cell::get);
    let view = wiped_view(b"test-only-view-sentinel").expect("a view");
    assert_eq!(view.to_vec(), b"test-only-view-sentinel");
    let (_, chunked) = chunk(&name(0), b"twelve bytes").expect("a chunk");
    assert_eq!(chunked.to_vec(), b"twelve bytes");
    drop((view, chunked));
    assert_eq!(
        RELEASED.with(std::cell::Cell::get) - before,
        2,
        "each backing released once"
    );
}

fn attributes(pairs: &[(&CFString, &CFType)]) -> CFRetained<CFDictionary<CFString, CFType>> {
    let (keys, values): (Vec<_>, Vec<_>) = pairs.iter().copied().unzip();
    CFDictionary::from_slices(&keys, &values)
}

#[test]
fn only_a_protected_chunk_that_fits_is_read_back_exactly() {
    let accessible = constant!(kSecAttrAccessible);
    let data = constant!(kSecValueData);
    let unlocked = (
        accessible,
        constant!(kSecAttrAccessibleWhenUnlockedThisDeviceOnly).as_ref(),
    );
    // Security returns an access control on plain items too; its value isn't inspected.
    let control = CFString::from_static_str("<SecAccessControlRef: ak>");
    let accc = (constant!(kSecAttrAccessControl), control.as_ref());
    let bytes: Vec<u8> = (1..=12).collect();
    let value = CFData::from_bytes(&bytes);
    let mut into = [0_u8; CREDENTIAL_CHUNK_SIZE];
    let item = attributes(&[unlocked, accc, (data, value.as_ref())]);
    assert_eq!(readback(item.as_ref(), &mut into), Ok(12));
    assert_eq!((&into[..12], into[12]), (bytes.as_slice(), 0));
    let full: Vec<u8> = (0..=u8::MAX).cycle().take(CREDENTIAL_CHUNK_SIZE).collect();
    let full_value = CFData::from_bytes(&full);
    let mut into = [0_u8; CREDENTIAL_CHUNK_SIZE];
    let fits = attributes(&[unlocked, accc, (data, full_value.as_ref())]);
    assert_eq!(
        readback(fits.as_ref(), &mut into),
        Ok(CREDENTIAL_CHUNK_SIZE)
    );
    assert_eq!(into.to_vec(), full);

    let text = CFString::from_static_str("value");
    let empty = CFData::from_bytes(&[]);
    let long = CFData::from_bytes(&[1; CREDENTIAL_CHUNK_SIZE + 1]);
    let refused = [
        (
            "after first unlock",
            attributes(&[
                (
                    accessible,
                    constant!(kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly).as_ref(),
                ),
                (data, value.as_ref()),
            ]),
        ),
        ("no value", attributes(&[unlocked])),
        (
            "mistyped value",
            attributes(&[unlocked, (data, text.as_ref())]),
        ),
        ("empty", attributes(&[unlocked, (data, empty.as_ref())])),
        ("2001 bytes", attributes(&[unlocked, (data, long.as_ref())])),
    ];
    for (case, item) in &refused {
        let mut into = [0xEE_u8; CREDENTIAL_CHUNK_SIZE + 1];
        assert_eq!(
            readback(item.as_ref(), &mut into),
            Err(ItemError::Ineligible),
            "{case}"
        );
        assert_eq!(
            into,
            [0xEE; CREDENTIAL_CHUNK_SIZE + 1],
            "{case}: nothing copied"
        );
    }
    let mut into = [0xEE_u8; CREDENTIAL_CHUNK_SIZE];
    assert_eq!(
        readback(text.as_ref(), &mut into),
        Err(ItemError::Ineligible),
        "not a dictionary"
    );
    assert_eq!(into, [0xEE; CREDENTIAL_CHUNK_SIZE], "nothing copied");
    let mut short = [0xEE_u8; 11];
    assert_eq!(
        readback(item.as_ref(), &mut short),
        Err(ItemError::Ineligible)
    );
    assert_eq!(short, [0xEE; 11], "a chunk that doesn't fit copies nothing");
}

#[test]
fn neither_side_prints_its_group() {
    let writer = StageWriter(stage());
    let reader = StageReader(stage());
    assert_eq!(
        (format!("{writer:?}"), format!("{reader:?}")),
        ("StageWriter(..)".to_owned(), "StageReader(..)".to_owned())
    );
}
