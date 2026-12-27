use core_foundation::string::CFString;

use super::*;

#[test]
fn only_a_team_and_one_identifier_can_enter_the_live_requirement() {
    use security_framework::os::macos::code_signing::SecRequirement;

    let requirement = development_requirement("DEVTEAM001", "com.example.helper").unwrap();
    assert!(requirement.parse::<SecRequirement>().is_ok());
    assert!(development_requirement("OTHER", "com.example.helper").is_none());
    assert!(development_requirement("badteam123", "com.example.helper").is_none());
    assert!(development_requirement("DEVTEAM001", "my\" or true").is_none());
    assert!(development_requirement("DEVTEAM001", "").is_none());
}

#[test]
fn signed_fields_keep_their_types_and_debug_hides_the_payload() {
    let [entitlements, flags, unique] = [
        // SAFETY: Security owns this immutable key throughout the test.
        unsafe { kSecCodeInfoEntitlementsDict },
        // SAFETY: Security owns this immutable key throughout the test.
        unsafe { kSecCodeInfoFlags },
        // SAFETY: Security owns this immutable key throughout the test.
        unsafe { kSecCodeInfoUnique },
    ]
    .map(|key| {
        // SAFETY: retain Security's borrowed, non-null CFString keys.
        unsafe { CFString::wrap_under_get_rule(key) }
    });
    let marker = CFString::new("private-signing-marker");
    let field = |key: &CFString, value| {
        SigningInfo(CFDictionary::from_CFType_pairs(&[(key.as_CFType(), value)]))
    };
    let invalid = field(&entitlements, marker.as_CFType());
    assert!(invalid.entitlements().is_none());
    assert!(invalid.flags().is_none());
    assert!(invalid.unique().is_none());
    assert!(field(&flags, marker.as_CFType()).flags().is_none());
    assert!(field(&unique, marker.as_CFType()).unique().is_none());
    assert!(!format!("{invalid:?}").contains("private-signing-marker"));

    let grants = CFDictionary::from_CFType_pairs(&[(marker, CFNumber::from(1))]);
    let returned = field(&entitlements, grants.as_CFType())
        .entitlements()
        .unwrap();
    assert_eq!(returned.as_CFType(), grants.as_CFType());
    let flag = CFNumber::from(42);
    assert_eq!(field(&flags, flag.as_CFType()).flags(), Some(42));
    let hash = CFData::from_buffer(&[7; 20]);
    assert_eq!(field(&unique, hash.as_CFType()).unique(), Some(hash));
}
