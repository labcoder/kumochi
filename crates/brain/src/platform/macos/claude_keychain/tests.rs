use std::ffi::{CString, c_void};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use super::*;
use crate::engines::claude_code::policy::keychain_names;
use crate::test_support::Scratch;

/// A keychain of the test's own, deleted with its file when dropped.
struct Own(Entries);

impl Own {
    fn create(path: &Path) -> Self {
        let path = CString::new(path.as_os_str().as_bytes()).expect("a path");
        let password = b"kumochi-test-keychain";
        let mut keychain: *mut SecKeychain = ptr::null_mut();
        // SAFETY: the path is a live C string, the password is `len` live bytes, no prompt and
        // no access object are asked for, and the out pointer is writable.
        let made = unsafe {
            SecKeychain::create(
                NonNull::new(path.as_ptr().cast_mut()).expect("a pointer"),
                u32::try_from(password.len()).expect("a short password"),
                password.as_ptr().cast::<c_void>(),
                false,
                None,
                NonNull::from(&mut keychain),
            )
        };
        assert_eq!(made, errSecSuccess, "no keychain of the test's own");
        // SAFETY: a successful create returned one owned reference, released once here.
        Self(Entries(unsafe {
            CFRetained::from_raw(NonNull::new(keychain).expect("a keychain"))
        }))
    }

    fn add(&self, service: &str) {
        let account = b"someone";
        let secret = b"not a secret";
        // SAFETY: each name and the data are live for their given lengths, the keychain is
        // live, and no reference to the new entry is asked for.
        let added = unsafe {
            SecKeychain::add_generic_password(
                Some(&self.0.0),
                u32::try_from(service.len()).expect("a short name"),
                service.as_ptr().cast::<c_char>(),
                u32::try_from(account.len()).expect("a short name"),
                account.as_ptr().cast::<c_char>(),
                u32::try_from(secret.len()).expect("short data"),
                NonNull::from(secret).cast::<c_void>(),
                ptr::null_mut(),
            )
        };
        assert_eq!(added, errSecSuccess, "{service}");
    }

    fn has(&self, service: &str) -> bool {
        self.0.entry(service, READ).expect("an answer").is_some()
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        // SAFETY: the keychain is the live one this test made; deleting it removes its file
        // and its place in the account's keychain list.
        let deleted = unsafe { SecKeychain::delete(Some(&self.0.0)) };
        assert!(
            deleted == errSecSuccess || std::thread::panicking(),
            "the test's keychain stays"
        );
    }
}

/// Disconnect deletes the two names made from Kumochi's own config folder and nothing beside
/// them: not another folder's entry, and not the person's own `Claude Code-credentials`. A name
/// that isn't there is done. A locked keychain refuses, with no prompt, rather than saying absent.
#[test]
#[ignore = "makes a keychain of its own, which macOS adds to the account's keychain list, so it \
            runs only on a throwaway Mac: cargo test -p kumochi-brain --lib \
            platform::macos::claude_keychain -- --ignored --test-threads=1"]
fn only_the_two_derived_names_go_and_a_locked_keychain_refuses() {
    let scratch = Scratch::trusted("claude-keychain");
    let own = Own::create(&scratch.dir().join("own.keychain-db"));
    let names = |config: &str| keychain_names(Path::new(config)).expect("an ASCII path");
    let [first, second] =
        names("/Users/sam/Library/Application Support/Kumochi/claude-code/config");
    let [neighbour, _] =
        names("/Users/sam/Library/Application Support/Kumochi 2/claude-code/config");
    let bare = "Claude Code-credentials";
    let longer = format!("{}0", first.as_str());
    for service in [
        first.as_str(),
        second.as_str(),
        neighbour.as_str(),
        bare,
        &longer,
    ] {
        own.add(service);
    }

    assert_eq!(own.0.present(&first), Ok(true));
    assert_eq!(own.0.delete(&first), Ok(()));
    assert_eq!(own.0.delete(&second), Ok(()));
    assert_eq!(own.0.present(&first), Ok(false));
    assert_eq!(own.0.present(&second), Ok(false));
    assert!(own.has(neighbour.as_str()) && own.has(bare) && own.has(&longer));
    assert_eq!(own.0.delete(&first), Ok(()), "not there is done");

    // SAFETY: the keychain is the live one this test made.
    assert_eq!(unsafe { SecKeychain::lock(Some(&own.0.0)) }, errSecSuccess);
    assert_eq!(own.0.present(&neighbour), Err(KeychainRefused));
    assert_eq!(own.0.delete(&neighbour), Err(KeychainRefused));
    let mut allowed = 0u8;
    // SAFETY: the out pointer is a live, writable Boolean.
    let read = unsafe { SecKeychain::user_interaction_allowed(NonNull::from(&mut allowed)) };
    assert_eq!(
        (read, allowed),
        (errSecSuccess, 1),
        "prompts are back as they were"
    );
}
