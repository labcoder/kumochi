use std::ffi::{CString, OsStr, c_void};
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;

use objc2_core_foundation::{CFArray, Type as _};

use super::*;
use crate::engines::claude_code::policy::keychain_names;
use crate::test_support::Scratch;

const PASSWORD: &[u8] = b"kumochi-test-keychain";

/// A keychain of the test's own, deleted with its file when dropped.
struct Own {
    keychain: CFRetained<SecKeychain>,
    path: PathBuf,
}

impl Own {
    fn create(path: PathBuf) -> Self {
        let name = CString::new(path.as_os_str().as_bytes()).expect("a path");
        let mut keychain: *mut SecKeychain = ptr::null_mut();
        // SAFETY: the path is a live C string, the password is `len` live bytes, no prompt and
        // no access object are asked for, and the out pointer is writable.
        let made = unsafe {
            SecKeychain::create(
                NonNull::new(name.as_ptr().cast_mut()).expect("a pointer"),
                u32::try_from(PASSWORD.len()).expect("a short password"),
                PASSWORD.as_ptr().cast::<c_void>(),
                false,
                None,
                NonNull::from(&mut keychain),
            )
        };
        assert_eq!(made, errSecSuccess, "no keychain of the test's own");
        let keychain = NonNull::new(keychain).expect("a keychain");
        // SAFETY: a successful create returned one owned reference, released once here.
        let keychain = unsafe { CFRetained::from_raw(keychain) };
        Self { keychain, path }
    }

    /// Adds an entry from this process.
    fn add(&self, service: &str, account: &str) {
        let data = b"made up";
        // SAFETY: each name and the data are live for their given lengths, the keychain is
        // live, and no reference to the new entry is asked for.
        let added = unsafe {
            SecKeychain::add_generic_password(
                Some(&self.keychain),
                u32::try_from(service.len()).expect("a short name"),
                service.as_ptr().cast::<c_char>(),
                u32::try_from(account.len()).expect("a short name"),
                account.as_ptr().cast::<c_char>(),
                u32::try_from(data.len()).expect("short data"),
                NonNull::from(data).cast::<c_void>(),
                ptr::null_mut(),
            )
        };
        assert_eq!(added, errSecSuccess, "{service}");
    }

    /// Adds an entry as Claude Code does: Apple's tool makes it, and is on its access list.
    #[expect(clippy::disallowed_methods, reason = "spawns while holding spawn_lock")]
    fn add_with_apples_tool(&self, service: &str) {
        let _spawn = crate::platform::spawn_lock();
        let added = std::process::Command::new("/usr/bin/security")
            .args(["add-generic-password", "-a", "someone", "-s", service])
            .args(["-w", "made up"])
            .arg(&self.path)
            .status()
            .expect("Apple's security tool");
        assert!(added.success(), "{service}: {added}");
    }

    /// Whether this keychain, and no other, holds an entry of the name.
    fn has(&self, service: &str) -> bool {
        find(Some(&self.keychain), service)
            .expect("an answer")
            .is_some()
    }

    /// Whether this keychain is among `keychains`, by its file.
    fn among(&self, keychains: &[CFRetained<CFType>]) -> bool {
        let own = std::fs::canonicalize(&self.path).expect("the keychain's file");
        keychains
            .iter()
            .filter_map(|keychain| keychain.downcast_ref::<SecKeychain>())
            .filter_map(path_of)
            .any(|path| std::fs::canonicalize(path).is_ok_and(|path| path == own))
    }

    fn lock(&self) {
        // SAFETY: the keychain is the live one this test made.
        let locked = unsafe { SecKeychain::lock(Some(&self.keychain)) };
        assert_eq!(locked, errSecSuccess);
    }

    fn unlock(&self) {
        // SAFETY: the keychain is the live one this test made, and the password is `len` live
        // bytes, so nothing is asked of anyone.
        let unlocked = unsafe {
            SecKeychain::unlock(
                Some(&self.keychain),
                u32::try_from(PASSWORD.len()).expect("a short password"),
                PASSWORD.as_ptr().cast::<c_void>(),
                true,
            )
        };
        assert_eq!(unlocked, errSecSuccess);
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        // SAFETY: the keychain is the live one this test made; deleting it removes its file
        // and any place it has on the account's search list.
        let deleted = unsafe { SecKeychain::delete(Some(&self.keychain)) };
        assert!(
            deleted == errSecSuccess || std::thread::panicking(),
            "the test's keychain stays"
        );
    }
}

fn path_of(keychain: &SecKeychain) -> Option<PathBuf> {
    let mut path = [0u8; 1025];
    let mut length = 1024u32;
    // SAFETY: the keychain is live, the length says how much of the live buffer may be
    // written, and both out pointers are writable.
    let read = unsafe {
        SecKeychain::path(
            Some(keychain),
            NonNull::from(&mut length),
            NonNull::from(&mut path).cast::<c_char>(),
        )
    };
    let path = path.get(..usize::try_from(length).ok()?)?;
    (read == errSecSuccess).then(|| OsStr::from_bytes(path).into())
}

/// The keychains on the account's search list.
fn search_list() -> Vec<CFRetained<CFType>> {
    let mut list: *const CFArray = ptr::null();
    // SAFETY: the out pointer is live and writable.
    let copied = unsafe { SecKeychain::copy_search_list(NonNull::from(&mut list)) };
    assert_eq!(copied, errSecSuccess, "no search list");
    let list = NonNull::new(list.cast_mut()).expect("a list");
    // SAFETY: a successful copy returned one owned reference, released once here.
    let list = unsafe { CFRetained::from_raw(list) };
    // SAFETY: the search list is an array of keychains, which are CoreFoundation objects.
    unsafe { list.cast_unchecked::<CFType>() }.to_vec()
}

fn set_search_list(keychains: &[CFRetained<CFType>]) -> i32 {
    let list = CFArray::from_retained_objects(keychains);
    // SAFETY: the array is live and holds only keychains.
    unsafe { SecKeychain::set_search_list(list.as_opaque()) }
}

/// The account's search list with the test's keychain added, put back when dropped. macOS puts
/// no keychain a program makes on that list by itself.
struct ListBefore(Vec<CFRetained<CFType>>);

impl ListBefore {
    fn with(own: &Own) -> Self {
        let before = search_list();
        let mut longer = before.clone();
        let keychain: &CFType = own.keychain.as_ref();
        longer.push(keychain.retain());
        assert_eq!(
            set_search_list(&longer),
            errSecSuccess,
            "the list is as it was"
        );
        Self(before)
    }
}

impl Drop for ListBefore {
    fn drop(&mut self) {
        let set = set_search_list(&self.0);
        assert!(
            set == errSecSuccess || std::thread::panicking(),
            "the account's search list wasn't put back"
        );
    }
}

/// The account's default keychain while the test runs, put back when dropped.
struct DefaultBefore(Option<CFRetained<SecKeychain>>);

impl DefaultBefore {
    fn replaced_by(own: &Own) -> Self {
        let mut before: *mut SecKeychain = ptr::null_mut();
        // SAFETY: the out pointer is live and writable.
        let copied = unsafe { SecKeychain::copy_default(NonNull::from(&mut before)) };
        let before = NonNull::new(before).filter(|_| copied == errSecSuccess);
        // SAFETY: a successful copy returned one owned reference, released once here.
        let before = before.map(|before| unsafe { CFRetained::from_raw(before) });
        // SAFETY: the keychain is the live one this test made.
        let set = unsafe { SecKeychain::set_default(Some(&own.keychain)) };
        assert_eq!(set, errSecSuccess, "the test's keychain isn't the default");
        Self(before)
    }
}

impl Drop for DefaultBefore {
    fn drop(&mut self) {
        if let Some(before) = &self.0 {
            // SAFETY: the keychain is the live one that was the default before this test.
            let set = unsafe { SecKeychain::set_default(Some(before)) };
            assert!(
                set == errSecSuccess || std::thread::panicking(),
                "the account's default keychain wasn't put back"
            );
        }
    }
}

fn prompts() -> u8 {
    let mut allowed = 0u8;
    // SAFETY: the out pointer is a live, writable Boolean.
    let read = unsafe { SecKeychain::user_interaction_allowed(NonNull::from(&mut allowed)) };
    assert_eq!(read, errSecSuccess);
    allowed
}

/// A Disconnect deletes every entry of the two names made from Kumochi's own config folder and
/// nothing beside them: not another folder's entry, a longer name, or the person's own
/// `Claude Code-credentials`. It finds them in a keychain on the search list that isn't the
/// default, twice under one name and made by Apple's tool, as Claude Code's are, and in a
/// default keychain that isn't on the list. A name that isn't there is done. A locked keychain
/// is never taken for an empty one, and nothing prompts.
///
/// It stays inside the test's own two keychains. The adapter is only ever given names made from
/// this test's scratch folder, which no other keychain on the search list can hold, and the
/// names that must stay are looked for in the test's own keychain alone. While it runs, one of
/// its keychains is on the account's search list and the other is the account's default; both
/// are put back as they were, after a failed check too.
#[test]
#[ignore = "puts a keychain of its own on the account's search list and makes another the \
            default while it runs, so it runs only on a throwaway Mac: cargo test -p \
            kumochi-brain --lib platform::macos::claude_keychain -- --ignored --test-threads=1"]
fn only_the_derived_names_go_wherever_they_are_and_a_locked_keychain_refuses() {
    let scratch = Scratch::trusted("claude-keychain");
    let default = Own::create(scratch.dir().join("default.keychain-db"));
    let own = Own::create(scratch.dir().join("own.keychain-db"));
    let _list = ListBefore::with(&own);
    let _before = DefaultBefore::replaced_by(&default);
    let list = search_list();
    assert!(own.among(&list), "the test's keychain isn't on the list");
    assert!(!default.among(&list), "the default keychain is on the list");
    let names = |folder: &str| {
        keychain_names(&scratch.dir().join(folder).join("config")).expect("an ASCII path")
    };
    let [first, second] = names("claude-code");
    let [neighbour, _] = names("claude-code 2");
    let bare = "Claude Code-credentials";
    let longer = format!("{}0", first.as_str());
    own.add_with_apples_tool(first.as_str());
    own.add(first.as_str(), "someone else");
    default.add(second.as_str(), "someone");
    for service in [neighbour.as_str(), bare, &longer] {
        own.add(service, "someone");
    }

    assert_eq!(prompts(), 1, "prompts start allowed");
    {
        let _quiet = NoPrompt::begin().expect("prompts off");
        assert_eq!(prompts(), 0, "prompts are off while a call runs");
    }
    assert_eq!(prompts(), 1, "prompts are back as they were");

    assert_eq!(Login.present(&first), Ok(true));
    assert_eq!(Login.delete(&first), Ok(()));
    assert_eq!(Login.delete(&second), Ok(()));
    assert_eq!(Login.present(&first), Ok(false));
    assert_eq!(Login.present(&second), Ok(false));
    assert!(!own.has(first.as_str()) && !default.has(second.as_str()));
    assert!(own.has(neighbour.as_str()) && own.has(bare) && own.has(&longer));
    assert_eq!(Login.delete(&first), Ok(()), "not there is done");

    // Whatever macOS does with an entry in a locked keychain, it is done only when gone.
    own.lock();
    let deleted = Login.delete(&neighbour);
    own.unlock();
    assert_eq!(deleted.is_ok(), !own.has(neighbour.as_str()), "{deleted:?}");

    default.lock();
    assert_eq!(Login.present(&neighbour), Err(KeychainRefused));
    assert_eq!(Login.delete(&neighbour), Err(KeychainRefused));
    assert_eq!(prompts(), 1, "prompts are back as they were");
    default.unlock();
}
