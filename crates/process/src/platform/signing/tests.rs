use core_foundation::string::CFString;

use super::*;

#[test]
fn dynamic_status_is_not_a_signature_flag_and_debugging_invalidates_a_live_pair() {
    const VALID: i64 = 1;
    const DEBUGGED: i64 = 0x1000_0000;
    const RUNTIME: i64 = 0x10000;
    assert!(SigningInfo::valid_status(VALID));
    for status in [0, RUNTIME, DEBUGGED, VALID | DEBUGGED] {
        assert!(!SigningInfo::valid_status(status));
    }
}

#[test]
fn a_failed_requirement_reports_the_rule_but_never_the_signing_identifier() {
    let [status, id] = [
        // SAFETY: Security owns this immutable key throughout the test.
        unsafe { kSecCodeInfoStatus },
        // SAFETY: Security owns this immutable key throughout the test.
        unsafe { kSecCodeInfoIdentifier },
    ]
    .map(|key| {
        // SAFETY: retain Security's borrowed, non-null CFString keys.
        unsafe { CFString::wrap_under_get_rule(key) }
    });
    let check = |bits: i64, signature, actual: &str| {
        SigningInfo(CFDictionary::from_CFType_pairs(&[
            (status.as_CFType(), CFNumber::from(bits).as_CFType()),
            (id.as_CFType(), CFString::new(actual).as_CFType()),
        ]))
        .check_live(signature, "expected")
    };
    let failed = Err(security_framework::base::Error::from_code(-1));
    assert_eq!(check(1, Ok(()), "expected"), Ok(()));
    assert_eq!(check(1, failed, "expected"), Err("certificate"));
    assert_eq!(check(1, failed, "private-marker"), Err("identifier"));
    assert_eq!(check(0, Ok(()), "expected"), Err("status"));
    for signature in [Ok(()), failed] {
        assert_eq!(check(0x1000_0001, signature, "expected"), Err("debugged"));
    }
}

#[test]
fn only_an_explicit_sandbox_without_inheritance_or_other_grants_is_admitted() {
    let sandbox = (CFString::new(APP_SANDBOX), CFBoolean::true_value());
    let valid = |pairs: &[_]| sandbox_only(&CFDictionary::from_CFType_pairs(pairs).into_untyped());
    assert!(valid(std::slice::from_ref(&sandbox)));
    assert!(!valid(&[]));
    assert!(!valid(&[(
        CFString::new(APP_SANDBOX),
        CFBoolean::false_value()
    )]));
    for extra in ["inherit", "network.client", "files.user-selected.read-only"] {
        let name = CFString::new(&format!("com.apple.security.{extra}"));
        assert!(!valid(&[sandbox.clone(), (name, CFBoolean::true_value())]));
    }
}

#[test]
fn only_a_team_and_one_identifier_can_enter_the_live_requirement() {
    use security_framework::os::macos::code_signing::SecRequirement;

    for (signer, issuer, leaf) in [
        (AppleSigner::Development, "2.1", "1.12"),
        (AppleSigner::DeveloperIdApplication, "2.6", "1.13"),
    ] {
        let requirement = signer
            .requirement("DEVTEAM001", "com.example.helper")
            .unwrap();
        assert!(requirement.parse::<SecRequirement>().is_ok());
        assert_eq!(
            requirement,
            format!(
                "anchor apple generic and certificate 1[field.1.2.840.113635.100.6.{issuer}] exists \
                 and certificate leaf[field.1.2.840.113635.100.6.{leaf}] exists \
                 and certificate leaf[subject.OU] = \"DEVTEAM001\" and identifier \"com.example.helper\""
            )
        );
        assert!(signer.requirement("OTHER", "com.example.helper").is_none());
        assert!(
            signer
                .requirement("badteam123", "com.example.helper")
                .is_none()
        );
        assert!(signer.requirement("DEVTEAM001", "my\" or true").is_none());
        assert!(signer.requirement("DEVTEAM001", "").is_none());
    }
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
