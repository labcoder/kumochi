use core_foundation::string::CFString;

use super::*;

#[test]
fn signed_fields_keep_their_types_and_debug_hides_the_payload() {
    // SAFETY: Security owns this immutable key throughout the test.
    let key = unsafe { kSecCodeInfoEntitlementsDict };
    // SAFETY: retain the borrowed, non-null CFString key for the synthetic dictionary.
    let key = unsafe { CFString::wrap_under_get_rule(key) };
    let marker = CFString::new("private-signing-marker");
    let field = |value| SigningInfo(CFDictionary::from_CFType_pairs(&[(key.as_CFType(), value)]));
    let invalid = field(marker.as_CFType());
    assert!(invalid.entitlements().is_none());
    assert!(invalid.flags().is_none());
    assert!(invalid.unique().is_none());
    assert!(!format!("{invalid:?}").contains("private-signing-marker"));

    let grants = CFDictionary::from_CFType_pairs(&[(marker, CFNumber::from(1))]);
    let returned = field(grants.as_CFType()).entitlements().unwrap();
    assert_eq!(returned.as_CFType(), grants.as_CFType());
}
