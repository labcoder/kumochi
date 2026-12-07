use objc2_core_foundation::{CFBoolean, CFNumber, CFRetained};
use objc2_security::{
    kSecAttrAccessControl, kSecAttrAccessGroup, kSecAttrAccessible,
    kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly, kSecAttrAccount, kSecAttrService,
    kSecAttrSynchronizable, kSecClass, kSecClassGenericPassword, kSecMatchLimit, kSecMatchLimitOne,
    kSecReturnAttributes, kSecReturnData, kSecUseAuthenticationUI, kSecUseDataProtectionKeychain,
    kSecValueData,
};

use super::*;

macro_rules! constant {
    ($name:path) => {
        // SAFETY: reads one immutable Security framework constant that the loader initialized.
        unsafe { $name }
    };
}

const GROUP: &str = "PREFIX.ai.kumochi.dev.instance";

fn item() -> InstanceItem {
    InstanceItem {
        group: GROUP.to_owned(),
    }
}

type Pairs<'a> = Vec<(&'a CFString, &'a CFType)>;

fn pairs(dict: &ItemQuery) -> usize {
    dict.len()
}

fn holds(dict: &CFDictionary<CFString, CFType>, key: &CFString, want: &CFType) -> bool {
    dict.get(key).is_some_and(|value| *value == *want)
}

#[test]
fn every_query_pins_the_exact_item_without_ui_and_the_update_payload_holds_only_the_value() {
    #[expect(
        deprecated,
        reason = "the item pins this value; its replacement needs LocalAuthentication"
    )]
    let ui_fail = constant!(objc2_security::kSecUseAuthenticationUIFail);
    let yes: &CFType = CFBoolean::new(true).as_ref();
    let no: &CFType = CFBoolean::new(false).as_ref();
    let value = CFData::from_bytes(&[7; INSTANCE_LEN]);
    let group = CFString::from_static_str(GROUP);
    let service = CFString::from_static_str("Kumochi Dev instance");
    let account = CFString::from_static_str("capability");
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
    let item = item();
    let cases: [(&str, ItemQuery, Pairs<'_>); 4] = [
        (
            "add",
            item.add_attributes(&value),
            vec![
                (
                    constant!(kSecAttrAccessible),
                    constant!(kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly).as_ref(),
                ),
                (constant!(kSecValueData), value.as_ref()),
            ],
        ),
        (
            "inspect",
            item.inspect_query(),
            vec![
                (constant!(kSecReturnAttributes), yes),
                (
                    constant!(kSecMatchLimit),
                    constant!(kSecMatchLimitOne).as_ref(),
                ),
            ],
        ),
        (
            "read back",
            item.read_query(),
            vec![
                (constant!(kSecReturnData), yes),
                (constant!(kSecReturnAttributes), yes),
                (
                    constant!(kSecMatchLimit),
                    constant!(kSecMatchLimitOne).as_ref(),
                ),
            ],
        ),
        ("update query and delete", item.exact(), vec![]),
    ];
    for (name, dict, extra) in &cases {
        assert_eq!(
            pairs(dict),
            pinned.len() + extra.len(),
            "{name}: no other key"
        );
        for (key, want) in pinned.iter().chain(extra) {
            assert!(holds(dict, key, want), "{name}: {key}");
        }
    }
    let payload = InstanceItem::update_payload(&value);
    assert_eq!(pairs(&payload), 1, "the update changes the value alone");
    assert!(holds(&payload, constant!(kSecValueData), value.as_ref()));
    assert!(
        !payload.contains_key(constant!(kSecUseAuthenticationUI)),
        "no UI switch in the payload"
    );
}

fn attributes(pairs: &[(&CFString, &CFType)]) -> CFRetained<CFDictionary<CFString, CFType>> {
    let (keys, values): (Vec<_>, Vec<_>) = pairs.iter().copied().unzip();
    CFDictionary::from_slices(&keys, &values)
}

#[test]
fn only_an_item_of_the_exact_class_passes_and_reads_back_exactly_32_bytes() {
    let accessible = constant!(kSecAttrAccessible);
    let access_control = constant!(kSecAttrAccessControl);
    let data = constant!(kSecValueData);
    let migratable = constant!(objc2_security::kSecAttrAccessibleAfterFirstUnlock);
    let bytes: Vec<u8> = (1..=32).collect();
    let value = CFData::from_bytes(&bytes);
    let protected = (
        accessible,
        constant!(kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly).as_ref(),
    );
    // Security returns an access control on plain items too; its value isn't inspected.
    let control = CFString::from_static_str("<SecAccessControlRef: cku>");
    let accc = (access_control, control.as_ref());
    for plain in [
        attributes(&[protected, (data, value.as_ref())]),
        attributes(&[protected, accc, (data, value.as_ref())]),
    ] {
        assert!(protection(plain.as_ref()).is_ok());
        let mut into = [0_u8; INSTANCE_LEN];
        assert_eq!(readback(plain.as_ref(), &mut into), Ok(()));
        assert_eq!(into.to_vec(), bytes);
    }

    let number = CFNumber::new_i32(1);
    let text = CFString::from_static_str("value");
    let refused = [
        (
            "migratable class",
            attributes(&[
                (accessible, migratable.as_ref()),
                accc,
                (data, value.as_ref()),
            ]),
        ),
        ("no class", attributes(&[(data, value.as_ref())])),
        (
            "mistyped class",
            attributes(&[(accessible, number.as_ref()), (data, value.as_ref())]),
        ),
    ];
    for (name, item) in &refused {
        assert_eq!(
            protection(item.as_ref()).map(drop),
            Err(ItemError::Ineligible),
            "{name}"
        );
        let mut into = [0xEE_u8; INSTANCE_LEN];
        assert_eq!(
            readback(item.as_ref(), &mut into),
            Err(ItemError::Ineligible),
            "{name}"
        );
        assert_eq!(into, [0xEE; INSTANCE_LEN], "{name}: nothing copied");
    }
    assert_eq!(
        protection(text.as_ref()).map(drop),
        Err(ItemError::Ineligible),
        "not a dictionary"
    );

    let short = CFData::from_bytes(&bytes[..31]);
    let long = CFData::from_bytes(&[bytes.as_slice(), &[33]].concat());
    for (name, item) in [
        ("no value", attributes(&[protected])),
        (
            "mistyped value",
            attributes(&[protected, (data, text.as_ref())]),
        ),
        ("31 bytes", attributes(&[protected, (data, short.as_ref())])),
        ("33 bytes", attributes(&[protected, (data, long.as_ref())])),
    ] {
        assert!(
            protection(item.as_ref()).is_ok(),
            "{name}: the attributes alone pass"
        );
        let mut into = [0xEE_u8; INSTANCE_LEN];
        assert_eq!(
            readback(item.as_ref(), &mut into),
            Err(ItemError::Ineligible),
            "{name}"
        );
        assert_eq!(into, [0xEE; INSTANCE_LEN], "{name}: nothing copied");
    }
}

#[test]
fn the_item_prints_no_group() {
    assert_eq!(format!("{:?}", item()), "InstanceItem(..)");
}
