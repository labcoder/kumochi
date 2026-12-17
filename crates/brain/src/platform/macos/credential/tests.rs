use objc2_security::{errSecInteractionNotAllowed, errSecMissingEntitlement};

use crate::platform::credential::conformance;
use crate::platform::credential::fixture::Fixture;

use super::*;

const GROUP: &str = "TESTTEAM.io.example.kumochi-test";

fn store() -> MacCredentialStore {
    MacCredentialStore {
        group: GROUP.to_owned(),
    }
}

fn scratch_name() -> String {
    let nonce = getrandom::u64().expect("random test name");
    format!("{CREDENTIAL_SERVICE}-credential-test-{nonce:016x}")
}

fn text(query: &Query, key: &CFString) -> Option<String> {
    query
        .get(key)
        .and_then(|value| value.downcast::<CFString>().ok())
        .map(|value| value.to_string())
}

fn flag(query: &Query, key: &CFString) -> Option<bool> {
    query
        .get(key)
        .and_then(|value| value.downcast::<CFBoolean>().ok())
        .map(|value| value.as_bool())
}

/// The context's address, after checking it refuses interaction.
fn no_ui_context_in(query: &Query) -> *const AnyObject {
    let context = query
        .get(constant!(kSecUseAuthenticationContext))
        .expect("every query carries a context");
    let object: *const CFType = &raw const *context;
    // SAFETY: the only value under this key is the LAContext the query builder placed there,
    // kept alive by `context` for this borrow.
    let object = unsafe { &*object.cast::<AnyObject>() };
    assert!(interaction_refused(object), "the context refuses UI");
    ptr::from_ref(object)
}

/// Checked against the SDK's own constants, not the production key table.
fn assert_names_one_item(query: &Query, target: &str) {
    assert_eq!(
        text(query, constant!(kSecClass)),
        Some(constant!(kSecClassGenericPassword).to_string())
    );
    assert_eq!(
        text(query, constant!(kSecAttrAccessGroup)).as_deref(),
        Some(GROUP)
    );
    assert_eq!(
        text(query, constant!(kSecAttrService)).as_deref(),
        Some(CREDENTIAL_SERVICE)
    );
    assert_eq!(
        text(query, constant!(kSecAttrAccount)).as_deref(),
        Some(target)
    );
    assert_eq!(
        flag(query, constant!(kSecUseDataProtectionKeychain)),
        Some(true)
    );
    assert_eq!(flag(query, constant!(kSecAttrSynchronizable)), Some(false));
}

#[test]
fn every_query_names_one_item_in_the_pinned_group_without_ui() {
    let store = store();
    let target = "test-only-target";
    let data = CFData::from_bytes(b"test-only-data");

    let read = store.read_query(target).expect("read query");
    assert_names_one_item(&read, target);
    assert_eq!(flag(&read, constant!(kSecReturnData)), Some(true));
    assert_eq!(
        text(&read, constant!(kSecMatchLimit)),
        Some(constant!(kSecMatchLimitOne).to_string())
    );
    assert!(
        !read.contains_key(constant!(kSecValueData)),
        "a read sends no data"
    );

    let add = store.add_attributes(target, &data).expect("add attributes");
    assert_names_one_item(&add, target);
    assert_eq!(
        text(&add, constant!(kSecAttrAccessible)),
        Some(constant!(kSecAttrAccessibleWhenUnlockedThisDeviceOnly).to_string())
    );
    assert!(
        add.contains_key(constant!(kSecValueData)),
        "an add carries the data"
    );
    assert!(
        !add.contains_key(constant!(kSecReturnData)),
        "an add returns nothing"
    );

    let exact = store.query(target, &[]).expect("identity query");
    assert_names_one_item(&exact, target);
    assert_eq!(
        exact.len(),
        7,
        "update and delete match only the item's key and context"
    );

    let update = update_attributes(&data);
    assert_eq!(update.len(), 1, "an update changes only the data");
    assert!(
        update.contains_key(constant!(kSecValueData)),
        "an update carries the data"
    );

    let contexts = [&read, &add, &exact].map(no_ui_context_in);
    assert!(
        contexts[0] != contexts[1] && contexts[1] != contexts[2] && contexts[0] != contexts[2],
        "every call gets its own context"
    );
}

#[test]
fn refusals_stay_operation_errors_and_only_not_found_is_absence() {
    assert!(matches!(found(errSecSuccess), Ok(true)));
    assert!(matches!(found(errSecItemNotFound), Ok(false)));
    assert!(matches!(
        found(errSecInteractionNotAllowed),
        Err(CredentialStoreError::Read(-25_308))
    ));
    assert!(matches!(
        found(errSecMissingEntitlement),
        Err(CredentialStoreError::Read(-34_018))
    ));
    assert!(
        matches!(
            succeeded(errSecItemNotFound, CredentialStoreError::Write),
            Err(CredentialStoreError::Write(-25_300))
        ),
        "an update racing a delete is a write error, not success or a retry"
    );
    assert!(matches!(
        succeeded(errSecInteractionNotAllowed, CredentialStoreError::Delete),
        Err(CredentialStoreError::Delete(-25_308))
    ));
}

#[test]
fn names_are_bounded_in_utf16_units() {
    let at_limit = format!("{}x", "\u{1F600}".repeat(16_383));
    assert_eq!(at_limit.encode_utf16().count(), 32_767);
    assert!(validate(&at_limit).is_ok(), "exactly the limit is accepted");
    let over = format!("{at_limit}x");
    assert!(matches!(
        validate(&over),
        Err(CredentialStoreError::InvalidTarget)
    ));
    assert!(matches!(
        validate(""),
        Err(CredentialStoreError::InvalidTarget)
    ));
    assert!(matches!(
        validate("a\0b"),
        Err(CredentialStoreError::InvalidTarget)
    ));
}

#[test]
fn invalid_input_is_refused_before_the_keychain() {
    conformance::refuses_invalid_input(&store(), &scratch_name());
}

#[test]
#[ignore = "needs a test host signed and provisioned for the data protection keychain"]
fn a_signed_host_meets_the_shared_contract() {
    let store = crate::platform::credential::admitted_store()
        .expect("the production factory admits a provisioned application identifier");
    let (target, other) = (scratch_name(), scratch_name());
    let prefix = format!("{target}/");
    let listed = [format!("{prefix}b"), format!("{prefix}a")];
    let mut names = vec![target.clone(), other.clone()];
    names.extend(listed.iter().cloned());
    let _fixture = Fixture::with_store(store.clone(), names);
    conformance::round_trip(&store, &target, &other);
    conformance::lists_owned(&store, &prefix, [&listed[0], &listed[1]], &target);
}

#[test]
fn the_listing_asks_for_every_attribute_of_the_group_and_never_data() {
    let query = store().list_query().expect("list query");
    assert_eq!(
        text(&query, constant!(kSecAttrAccessGroup)).as_deref(),
        Some(GROUP)
    );
    assert_eq!(
        text(&query, constant!(kSecAttrService)).as_deref(),
        Some(CREDENTIAL_SERVICE)
    );
    assert_eq!(
        flag(&query, constant!(kSecUseDataProtectionKeychain)),
        Some(true)
    );
    assert_eq!(flag(&query, constant!(kSecAttrSynchronizable)), Some(false));
    assert_eq!(flag(&query, constant!(kSecReturnAttributes)), Some(true));
    assert_eq!(
        text(&query, constant!(kSecMatchLimit)),
        Some(constant!(kSecMatchLimitAll).to_string())
    );
    assert!(
        !query.contains_key(constant!(kSecReturnData)),
        "a listing never asks for data"
    );
    assert!(
        !query.contains_key(constant!(kSecAttrAccount)),
        "a listing names no one item"
    );
    no_ui_context_in(&query);
}

/// Security's answer as it comes back: attribute dictionaries, one without an account name.
fn attributes(accounts: &[Option<&str>]) -> CFRetained<CFArray<CFType>> {
    let dictionaries: Vec<CFRetained<CFDictionary<CFString, CFType>>> = accounts
        .iter()
        .map(|account| {
            let service = CFString::from_str(CREDENTIAL_SERVICE);
            match account {
                Some(account) => {
                    let account = CFString::from_str(account);
                    CFDictionary::from_slices(
                        &[constant!(kSecAttrService), constant!(kSecAttrAccount)],
                        &[service.as_ref(), account.as_ref()],
                    )
                }
                None => {
                    CFDictionary::from_slices(&[constant!(kSecAttrService)], &[service.as_ref()])
                }
            }
        })
        .collect();
    let objects: Vec<&CFType> = dictionaries.iter().map(|item| item.as_ref()).collect();
    CFArray::from_objects(&objects)
}

#[test]
fn a_listing_keeps_the_prefixed_accounts_in_name_order() {
    let items = attributes(&[
        Some("p/b"),
        None,
        Some("q/a"),
        Some("p/a"),
        Some("xp/c"),
        Some("p"),
    ]);
    let targets: Vec<String> = listed(&items, "p/")
        .expect("listing")
        .into_iter()
        .map(|stamped| {
            assert!(stamped.owner.is_none(), "the Keychain keeps no stamp");
            stamped.target
        })
        .collect();
    assert_eq!(targets, ["p/a", "p/b"]);
    assert_eq!(listed(&attributes(&[]), "p/").expect("listing").len(), 0);
}

#[test]
fn a_listing_with_an_item_that_isnt_attributes_is_refused() {
    let number = CFString::from_str("not attributes");
    let items = CFArray::<CFType>::from_objects(&[number.as_ref()]);
    assert!(matches!(
        listed(&items, "p/"),
        Err(CredentialStoreError::InvalidBlob)
    ));
}

/// The Mac's legacy check, driven by a fake status so no test reaches the Keychain.
mod legacy {
    use std::sync::OnceLock;

    use kumochi_protocol::constants::{account_target, anthropic_staging_target};
    use objc2_security::{
        errSecInteractionNotAllowed, errSecMissingEntitlement, kSecReturnAttributes,
        kSecReturnPersistentRef, kSecReturnRef,
    };

    use super::*;

    /// Every name earlier builds wrote: host and signout, two chunked records with a manifest
    /// and 2 slots of 64 chunks each, the key and its staging record.
    const NAMES: usize = 2 + 2 * (1 + 2 * 64) + 2;

    fn absent(seen: &mut Vec<String>) -> impl FnMut(&str) -> Result<i32, CredentialStoreError> {
        move |name| {
            seen.push(name.to_owned());
            Ok(errSecItemNotFound)
        }
    }

    #[test]
    fn every_legacy_name_absent_passes_after_checking_each_exactly_once() {
        let mut seen = Vec::new();
        assert!(legacy_absent(&OnceLock::new(), &mut || true, absent(&mut seen)).is_ok());
        assert_eq!(seen.len(), NAMES);
        let unique: std::collections::BTreeSet<_> = seen.iter().collect();
        assert_eq!(unique.len(), NAMES);
        for name in [
            account_target(CREDENTIAL_SERVICE, "host"),
            account_target(CREDENTIAL_SERVICE, "chatgpt/1/63"),
            anthropic_staging_target(CREDENTIAL_SERVICE),
        ] {
            assert!(seen.contains(&name));
        }
    }

    #[test]
    fn only_not_found_is_absence() {
        let staging = anthropic_staging_target(CREDENTIAL_SERVICE);
        for answer in [
            Ok(errSecSuccess),
            Ok(errSecInteractionNotAllowed),
            Ok(errSecMissingEntitlement),
            Err(CredentialStoreError::Unsupported),
        ] {
            let mut calls = 0;
            let result = legacy_absent(&OnceLock::new(), &mut || true, |name| {
                calls += 1;
                if name == staging {
                    answer
                        .as_ref()
                        .copied()
                        .map_err(|_| CredentialStoreError::Unsupported)
                } else {
                    Ok(errSecItemNotFound)
                }
            });
            assert!(
                matches!(result, Err(CredentialStoreError::Legacy)),
                "{answer:?}"
            );
            assert_eq!(calls, NAMES, "the staging name comes last");
        }
    }

    #[test]
    fn a_present_name_refuses_before_any_later_check() {
        let present = account_target(CREDENTIAL_SERVICE, "signout");
        let mut seen = Vec::new();
        let result = legacy_absent(&OnceLock::new(), &mut || true, |name| {
            seen.push(name.to_owned());
            Ok(if name == present {
                errSecSuccess
            } else {
                errSecItemNotFound
            })
        });
        assert!(matches!(result, Err(CredentialStoreError::Legacy)));
        assert_eq!(seen, [account_target(CREDENTIAL_SERVICE, "host"), present]);
    }

    #[test]
    fn a_refusal_is_final_for_the_process() {
        let latch = OnceLock::new();
        assert!(legacy_absent(&latch, &mut || true, |_| Ok(errSecSuccess)).is_err());
        let mut seen = Vec::new();
        assert!(matches!(
            legacy_absent(&latch, &mut || true, absent(&mut seen)),
            Err(CredentialStoreError::Legacy)
        ));
        assert!(seen.is_empty(), "a latched refusal checks nothing again");
        assert!(matches!(
            legacy_delete(&latch, &account_target(CREDENTIAL_SERVICE, "host")),
            Some(Err(CredentialStoreError::Legacy))
        ));
    }

    #[test]
    fn a_no_from_live_checks_no_further_name_and_refuses_for_good() {
        let latch = OnceLock::new();
        let fired = std::cell::Cell::new(false);
        let mut seen = 0;
        let result = legacy_absent(&latch, &mut || !fired.get(), |_| {
            seen += 1;
            if seen == 3 {
                fired.set(true);
            }
            Ok(errSecItemNotFound)
        });
        assert!(matches!(result, Err(CredentialStoreError::Legacy)));
        assert_eq!(
            seen, 3,
            "the call in flight finished; no later name was asked"
        );
        assert_eq!(latch.get(), Some(&false));
        assert!(matches!(
            legacy_delete(&latch, &account_target(CREDENTIAL_SERVICE, "host")),
            Some(Err(CredentialStoreError::Legacy))
        ));
    }

    /// The test process never latches the legacy check, so its store's delete of a legacy name
    /// refuses before the native call.
    #[test]
    fn the_store_delete_answers_a_legacy_name_without_the_native_call() {
        let store = store();
        assert!(matches!(
            store.delete_by(&account_target(CREDENTIAL_SERVICE, "host"), |_| {
                panic!("a legacy name is never deleted")
            }),
            Err(CredentialStoreError::Legacy)
        ));
        let mut made = false;
        let other = store.delete_by(&scratch_name(), |_| {
            made = true;
            errSecItemNotFound
        });
        assert!(matches!(other, Ok(())));
        assert!(made, "any other name is deleted as usual");
    }

    #[test]
    fn a_legacy_delete_is_never_made_and_other_deletes_are() {
        let host = account_target(CREDENTIAL_SERVICE, "host");
        let unchecked = OnceLock::new();
        assert!(matches!(
            legacy_delete(&unchecked, &host),
            Some(Err(CredentialStoreError::Legacy))
        ));
        let passed = OnceLock::new();
        let mut seen = Vec::new();
        assert!(legacy_absent(&passed, &mut || true, absent(&mut seen)).is_ok());
        for name in [host, anthropic_staging_target(CREDENTIAL_SERVICE)] {
            assert!(
                matches!(legacy_delete(&passed, &name), Some(Ok(()))),
                "{name}"
            );
        }
        assert!(legacy_delete(&passed, &scratch_name()).is_none());
    }

    #[test]
    fn the_status_query_names_one_exact_item_and_asks_for_nothing_back() {
        let name = scratch_name();
        let query = store().status_query(&name).expect("status query");
        assert_eq!(
            text(&query, constant!(kSecAttrAccount)).as_deref(),
            Some(name.as_str())
        );
        assert_eq!(
            text(&query, constant!(kSecAttrService)).as_deref(),
            Some(CREDENTIAL_SERVICE)
        );
        assert_eq!(
            text(&query, constant!(kSecAttrAccessGroup)).as_deref(),
            Some(GROUP)
        );
        assert_eq!(
            flag(&query, constant!(kSecUseDataProtectionKeychain)),
            Some(true)
        );
        assert!(!no_ui_context_in(&query).is_null());
        for key in [
            constant!(kSecReturnData),
            constant!(kSecReturnAttributes),
            constant!(kSecReturnRef),
            constant!(kSecReturnPersistentRef),
        ] {
            assert!(query.get(key).is_none(), "nothing is copied out");
        }
        assert!(query.get(constant!(kSecMatchLimit)).is_some());
    }

    #[test]
    fn the_refusal_names_nothing() {
        let error = CredentialStoreError::Legacy;
        let shown = format!("{error} {error:?}");
        assert_eq!(
            shown,
            "earlier credential names are present or unchecked Legacy"
        );
        assert!(!shown.contains(CREDENTIAL_SERVICE));
    }
}
