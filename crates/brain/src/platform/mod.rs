//! Small, safe operating-system adapters. The native runtime is still Windows only.

pub mod credential;
pub(crate) mod host_machine;
#[cfg(all(target_os = "macos", not(speech_leaf_fixture)))]
pub use macos::serve_speech_leaf;
#[cfg(speech_leaf_fixture)]
pub use macos::speech_fixture;
#[cfg(speech_leaf_fixture)]
pub use macos::speech_fixture::serve_leaf as serve_speech_leaf;

/// A greeting read by its own authenticated pair. Only Unix has such a pair.
#[cfg(not(unix))]
pub(crate) enum BoundHello {}

#[cfg(not(unix))]
impl BoundHello {
    pub(crate) fn into_greeting(self) -> kumochi_protocol::message::Hello {
        match self {}
    }
}

#[cfg(unix)]
pub(crate) use unix::pair::BoundHello;

/// Authorization selected by the local transport, not by the greeting's contents. It lives here
/// because only macOS has a transport that authenticates the greeting itself.
pub(crate) enum PeerAuth<'a> {
    Capability {
        hello: kumochi_protocol::message::Hello,
        expected: &'a kumochi_protocol::message::Capability,
    },
    #[cfg_attr(
        not(unix),
        expect(
            dead_code,
            reason = "only an authenticated pair reader can produce this greeting"
        )
    )]
    SessionBound(BoundHello),
}

/// The inherited pair's descriptors, owned. Only macOS starts a brain on an inherited pair.
#[cfg(not(target_os = "macos"))]
#[derive(Debug)]
pub enum InheritedFds {}

#[cfg(target_os = "macos")]
pub use unix::entry::InheritedFds;

/// The inherited pair, adopted; only macOS starts a brain on one. Its field is private, so the
/// shared entry type-checks as reachable while nothing here can make one.
#[cfg(not(target_os = "macos"))]
pub(crate) struct InheritedPair(InheritedFds);

#[cfg(not(target_os = "macos"))]
impl InheritedFds {
    pub(crate) fn adopt(self) -> Result<InheritedPair, std::convert::Infallible> {
        match self {}
    }
}

#[cfg(not(target_os = "macos"))]
impl crate::startup::parent_bound::AdmissionPair for InheritedPair {
    type Keyed = Self;
    type Greeted = Self;

    fn key(self, _: &[u8; kumochi_protocol::message::CAPABILITY_LEN]) -> Option<Self> {
        match self.0 {}
    }

    #[expect(
        clippy::manual_async_fn,
        reason = "an async fn here trips unused_async_trait_impl"
    )]
    fn admit(
        keyed: Self,
        _: &crate::shell_process::ShellProcess,
        _: tokio::time::Instant,
        _: impl FnOnce() -> kumochi_protocol::message::IssueSession,
    ) -> impl Future<Output = Option<Self>> {
        async move { match keyed.0 {} }
    }

    fn closed(pair: &Self) -> bool {
        match pair.0 {}
    }

    fn closed_greeted(greeted: &Self) -> bool {
        match greeted.0 {}
    }

    fn cell(greeted: &Self) -> tokio::sync::watch::Receiver<bool> {
        match greeted.0 {}
    }

    #[expect(
        clippy::manual_async_fn,
        reason = "an async fn here trips unused_async_trait_impl"
    )]
    fn serve(
        greeted: &mut Self,
        _: &mut crate::runtime::Brain,
        _: crate::runtime::Terminal,
        _: &crate::shell_process::ShellProcess,
        _: tokio::time::Instant,
    ) -> impl Future<Output = crate::runtime::Ended> {
        async move { match greeted.0 {} }
    }
}

#[cfg(target_os = "macos")]
pub(crate) use unix::pair::InheritedPair;

/// Tests drive the real inherited pair, SIGPIPE suppression included, without the Mac's entry.
#[cfg(all(test, unix))]
pub(crate) use unix::pair::inherited;

/// Readies a parent-bound process before admission; only macOS starts one.
#[cfg(not(target_os = "macos"))]
pub(crate) fn harden() -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(target_os = "macos")]
pub(crate) use unix::entry::harden;

/// Why custody wasn't taken. It carries no path. Only macOS takes custody, so elsewhere only
/// `NotAdmitted` is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only macOS takes custody")
)]
pub(crate) enum CustodyError {
    #[error("another brain holds the session")]
    Busy,
    #[error("this edition or platform has no instance item")]
    NotAdmitted,
    #[error("the Application Support folder is unavailable")]
    Unavailable,
    #[error("the session folder or lock isn't private")]
    Untrusted,
    #[error("the session lock couldn't be opened")]
    Open(std::io::ErrorKind),
}

/// What an instance item add found. Only macOS's item, and the tests' fakes, make one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(any(
        test,
        all(debug_assertions, feature = "test-support"),
        target_os = "macos"
    )),
    expect(
        dead_code,
        reason = "only macOS and the fixtures have an instance item"
    )
)]
pub(crate) enum Added {
    Fresh,
    Duplicate,
}

/// The instance item's session lock and item; only macOS has them.
#[cfg(not(target_os = "macos"))]
pub(crate) enum InstanceLock {}

#[cfg(not(target_os = "macos"))]
impl InstanceLock {
    pub(crate) fn product(&self) -> &std::path::Path {
        match *self {}
    }

    pub(crate) fn intact(&self) -> bool {
        match *self {}
    }

    pub(crate) fn marker_len(&self, _: &str) -> Result<Option<u64>, Untrusted> {
        match *self {}
    }

    pub(crate) fn mark_len(&self, _: &str, _: u64) -> Result<(), Untrusted> {
        match *self {}
    }

    pub(crate) fn hold_store(&self, _: &[std::ffi::OsString]) -> bool {
        match *self {}
    }

    pub(crate) fn hold_erase_authority(&self, _: &[std::ffi::OsString]) -> bool {
        match *self {}
    }

    pub(crate) fn erase_authority_held(&self, _: &std::path::Path) -> bool {
        match *self {}
    }

    pub(crate) fn store_observed(&self, _: &std::path::Path) -> bool {
        match *self {}
    }

    pub(crate) fn helpers_lock(&self) -> std::io::Result<std::fs::File> {
        match *self {}
    }

    pub(crate) fn exclude_pictures(&self) -> Result<std::fs::File, Untrusted> {
        match *self {}
    }

    pub(crate) fn check_pictures(&self, _: &std::fs::File) -> Result<(), Untrusted> {
        match *self {}
    }
}

/// A log's blocking start, owned, so it runs off the dispatcher. It returns the started logger,
/// which closes when dropped.
pub(crate) type LogInstall = Box<dyn FnOnce() -> Result<Box<dyn Send>, crate::BrainError> + Send>;

#[cfg(not(target_os = "macos"))]
pub(crate) fn brain_log(
    lock: &InstanceLock,
    _live_budget: Option<u32>,
) -> Result<LogInstall, crate::BrainError> {
    match *lock {}
}

#[cfg(not(target_os = "macos"))]
pub(crate) enum InstanceItem {}

#[cfg(not(target_os = "macos"))]
impl InstanceItem {
    /// Refuses: there's no item to admit.
    pub(crate) fn admit() -> Result<Self, ()> {
        Err(())
    }
}

#[cfg(not(target_os = "macos"))]
impl crate::startup::instance::InstanceStore for InstanceItem {
    type Error = ();

    fn add(&self, _: &[u8; 32]) -> Result<Added, Self::Error> {
        match *self {}
    }

    fn inspect(&self) -> Result<(), Self::Error> {
        match *self {}
    }

    fn update(&self, _: &[u8; 32]) -> Result<(), Self::Error> {
        match *self {}
    }

    fn read(&self, _: &mut [u8; 32]) -> Result<(), Self::Error> {
        match *self {}
    }

    fn delete(&self) -> Result<(), Self::Error> {
        match *self {}
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn instance_custody(_: crate::StartMode) -> Result<InstanceLock, CustodyError> {
    Err(CustodyError::NotAdmitted)
}

#[cfg(all(test, not(target_os = "macos")))]
pub(crate) fn instance_custody_at(_: &std::path::Path) -> Result<InstanceLock, CustodyError> {
    Err(CustodyError::NotAdmitted)
}

/// A fresh Support folder for the instance item's native fixtures, and its cleanup; only macOS
/// has them.
#[cfg(all(test, not(target_os = "macos")))]
pub(crate) fn instance_fixture(_: &str) -> std::path::PathBuf {
    panic!("only macOS has the instance item's native fixtures")
}

#[cfg(all(test, not(target_os = "macos")))]
pub(crate) fn instance_fixture_clean(_: &std::path::Path, _: &[&str]) {
    panic!("only macOS has the instance item's native fixtures")
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) use macos::instance::lock_at as instance_custody_at;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use macos::instance::tests::{
    clean as instance_fixture_clean, support as instance_fixture,
};
#[cfg(target_os = "macos")]
pub(crate) use macos::instance::{InstanceLock, KeychainItem as InstanceItem, instance_custody};
#[cfg(target_os = "macos")]
pub(crate) use macos::log::brain_log;

#[cfg(target_os = "macos")]
pub(crate) use macos::capture::{display_at, screen_capturer};
#[cfg(target_os = "macos")]
pub use macos::claude_group::serve_claude_guard;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use macos::claude_install::locate as locate_claude;
#[cfg(target_os = "macos")]
pub(crate) use macos::clock::{qpc_age, qpc_at, qpc_left};
#[cfg(target_os = "macos")]
pub use macos::serve_screen_leaf;

#[cfg(any(windows, all(test, not(target_os = "macos"))))]
pub(crate) fn locate_claude(
    profile: &std::path::Path,
) -> Result<std::path::PathBuf, crate::engines::claude_code::install::FindError> {
    crate::engines::claude_code::install::locate_in(
        profile,
        kumochi_protocol::constants::CLAUDE_CODE_PATHS,
    )
}

#[cfg(all(windows, feature = "test-support"))]
pub use windows::{WindowProbe, WindowSample, WindowSession};

/// The memory this computer has for a local model.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn installed_memory() -> kumochi_protocol::local_tier::Memory {
    kumochi_protocol::local_tier::Memory::Unknown
}
#[cfg(target_os = "macos")]
pub(crate) use macos::memory::installed_memory;
#[cfg(windows)]
pub(crate) use windows::installed_memory;

/// The bytes free on the graphics card, whichever program uses the rest. Only Windows can say.
#[cfg(not(windows))]
pub(crate) fn free_card_memory() -> Option<u64> {
    None
}
#[cfg(windows)]
pub(crate) use windows::free_card_memory;

/// Turns off the packed copies of Phonon's weights that xn-gemm keeps, up to 256 MiB. It never
/// clears them, and unloading the voice gives back at most 38 MiB, so they'd stay until quit.
/// shortcut: Windows keeps them only because it hasn't been measured there; once it has and they
/// can go, drop this condition.
#[cfg(target_os = "macos")]
pub(crate) fn skip_packed_weights() {
    xn_gemm::packed_cache::set_budget_mb(0);
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn skip_packed_weights() {}

pub(crate) mod claude;
mod connected_shell;
#[cfg(any(windows, target_os = "macos", test))]
mod counter;
mod erase_files;
pub(crate) mod key_opener;
mod library;
#[cfg(target_os = "macos")]
mod macos;
mod model_files;
pub(crate) mod native_workers;
mod pipe;
mod process;
mod protected;
mod runtime_admission;
mod session_lock;
#[cfg(any(not(target_os = "macos"), test))]
mod settings;
mod shell_process;
pub(crate) mod speech_wire;
mod tls_control;
mod tls_provider;
mod trust_roots;
#[cfg(unix)]
mod unix;
pub(crate) mod voice_wire;
#[cfg(windows)]
mod voice_worker;

pub(crate) use erase_files::{EraseFiles, Removal};
pub(crate) use library::check_pin;
pub(crate) use model_files::{ModelFiles, Unpinned};
pub(crate) use shell_process::{ShellOwner, Unconfirmed, arm_parent};

#[cfg(all(target_os = "macos", not(test)))]
pub(crate) use macos::settings::{read_settings, write_settings};
#[cfg(any(not(target_os = "macos"), test))]
pub(crate) use settings::{read_settings, write_settings};

/// Why the settings file couldn't be read: kinds only, never a path or the file's bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsRead {
    /// The folder or the file isn't one only this user controls.
    Untrusted,
    /// Reading failed, or the text isn't UTF-8.
    Read(std::io::ErrorKind),
}

/// How a settings replacement that didn't finish ended.
#[derive(Debug)]
pub(crate) enum SettingsWrite {
    /// The old file is untouched.
    Unchanged(std::io::Error),
    /// The new file may be the one named, but that it's durable, or still named, isn't known.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(
            dead_code,
            reason = "only the macOS adapter can leave a save unconfirmed"
        )
    )]
    Unconfirmed,
}

#[cfg(all(test, unix))]
pub(crate) use std::os::unix::fs::{symlink as test_symlink_dir, symlink as test_symlink_file};
#[cfg(all(test, windows))]
pub(crate) use std::os::windows::fs::{
    symlink_dir as test_symlink_dir, symlink_file as test_symlink_file,
};

#[cfg(test)]
pub(crate) fn test_is_link(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

pub(crate) use connected_shell::connected_shell_pid;
pub(super) use connected_shell::{Registration, register_shell};
#[cfg(not(target_os = "macos"))]
pub(crate) const DATA_ROOT_ERROR: &str = "the local application data folder is unavailable";
#[cfg(target_os = "macos")]
pub(crate) const DATA_ROOT_ERROR: &str = "macOS Application Support folder is unavailable";
/// The name a downloaded newer version is kept under: Setup on Windows, the zipped app elsewhere.
pub(crate) const UPDATE_FILE: &str = if cfg!(windows) {
    kumochi_protocol::constants::UPDATE_SETUP
} else {
    kumochi_protocol::constants::UPDATE_ARCHIVE
};
/// Whether this copy can update itself where it is. Only the Mac's app can be somewhere it can't.
#[cfg(not(target_os = "macos"))]
pub(crate) fn can_install() -> bool {
    true
}
#[cfg(target_os = "macos")]
pub(crate) use macos::update::can_install;
/// What installs the newer version an open, checked file holds, taken as the one-shot's first
/// act: Windows starts Setup from it, and the Mac's brain notes here which app it replaces.
#[cfg(not(target_os = "macos"))]
pub(crate) fn installer()
-> impl FnOnce(&std::path::Path, &std::fs::File, std::fs::File) -> std::io::Result<()> {
    run_installer
}
#[cfg(target_os = "macos")]
pub(crate) use macos::update::installer;
/// Opens `path`, made if it's missing, for this process and whatever inherits the handle: no one
/// else can open it on Windows or lock it elsewhere until the last of them has ended.
pub(crate) fn open_alone(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::File::options();
    options.write(true).create(true).truncate(false);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    let file = options.open(path)?;
    file.try_lock()?;
    Ok(file)
}
/// Where the settings are for an uninstall: only Windows' folder needs a check of its own first.
#[cfg(not(windows))]
pub(crate) use config_dir as account_config_dir;
#[cfg(unix)]
pub use unix::fs::{STORE_SWAP, free_space, links_unsupported, model_free_space, replace_file};
#[cfg(all(unix, not(any(windows, target_os = "macos"))))]
pub use unix::fs::{config_dir, data_dir};
#[cfg(unix)]
pub(crate) use unix::fs::{
    confirm_file, create_new_file, entry_is_file, flush_file, len, link_file, publish_file,
    remove_file,
};
#[cfg(unix)]
pub use unix::product_folder;
#[cfg(windows)]
pub(crate) use windows::account_config_dir;
#[cfg(windows)]
pub(crate) use windows::{
    confirm_file, create_new_file, entry_is_file, flush_file, len, link_file, publish_file,
    remove_file,
};

/// Whether this process's store is held in custody's folder, which custody made.
#[cfg(target_os = "macos")]
pub(crate) use macos::held_store::bound as store_held;

/// Puts back SQLite's own `open` under a held store, so a test can open around its hook.
#[cfg(all(test, target_os = "macos"))]
pub(crate) use macos::held_store::unhook_open as unhook_store_open;

/// Whether this process's store is held in custody's folder; only macOS holds one.
#[cfg(not(target_os = "macos"))]
pub(crate) const fn store_held() -> bool {
    false
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) use macos::held_store::FAIL_PURGE_SYNC;

/// Orders a held store's name changes before the next write or cleanup receipt. Windows moves
/// write through, and an unbound Unix scratch replacement carries its own barrier.
pub(crate) fn confirm_purge(db: &std::path::Path) -> std::io::Result<()> {
    if store_held() {
        confirm_file(db)?;
    }
    Ok(())
}

/// Whether nothing is named `path`, not following a link there; an entry that can't be checked
/// may be there.
#[cfg(any(unix, windows))]
pub(crate) fn missing(path: &std::path::Path) -> bool {
    entry_is_file(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}
#[cfg(target_os = "macos")]
#[path = "macos/folders.rs"]
mod folders;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use folders::trusted_fixture_root;
#[cfg(target_os = "macos")]
pub use folders::{config_dir, data_dir};
pub use pipe::Instance;

/// Pins the initiating Windows shell and its disposable profile before discovery.
///
/// # Errors
/// Refuses a missing or mismatched peer, an unusable run or any other platform.
pub fn admit_gate(pid: std::num::NonZeroU32) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        windows::admit_gate(pid)
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

pub(crate) fn gate_shell() -> Option<&'static crate::shell_process::ShellProcess> {
    #[cfg(windows)]
    if kumochi_protocol::constants::SCOPED_GATE {
        return windows::GATE_SHELL.get();
    }
    None
}

pub(crate) fn instance_pipe(
    pipe: kumochi_protocol::frame::Pipe,
    session: u32,
    instance: Instance,
) -> std::io::Result<PipeServer> {
    let name = pipe.name(session);
    #[cfg(windows)]
    if kumochi_protocol::constants::SCOPED_GATE {
        let name = kumochi_storage::GateRun::name(name).map_err(std::io::Error::other)?;
        return create_owner_only(&name, Instance::Only);
    }
    create_owner_only(&name, instance)
}

#[cfg(target_os = "macos")]
use macos::launch_containment;
pub(crate) use pipe::{BridgeConnectError, ClientRefused};
#[cfg(not(windows))]
pub(crate) use pipe::{PipeClient, bridge_peer, client_image, open_bridge, shell_connection};
#[cfg(not(windows))]
pub use pipe::{PipeServer, create_owner_only, session_id};
#[cfg(all(test, target_os = "macos"))]
pub(crate) use process::KillRefused;
#[cfg(all(target_os = "macos", debug_assertions, feature = "test-support"))]
pub use process::group_parent_fixture;
#[cfg(not(windows))]
pub use process::quiet_failures;
#[cfg(not(target_os = "macos"))]
pub use process::run_installer;
#[cfg(windows)]
pub(crate) use process::spawn_if;
pub use process::{
    ChildPipes, Container, Containment, ContainmentTier, Helper, Job, Launch, Spawned, Stdio,
    containment, launch_detached, spawn, system_env,
};
pub(crate) use process::{HelpersJob, LeafLaunch, admit_helpers, helpers_start, voice_job};
#[cfg(not(target_os = "macos"))]
pub(crate) use protected::private_dir;
pub(crate) use protected::{
    Left, PartialFile, Untrusted, check_model_final, create_model_dir, create_model_write,
    discard_model, discard_model_partial, hold_chain, hold_model_chain, hold_model_creation,
    hold_or_create_plain, hold_plain, keep_model_final, mark, mark_len, marker, model_file,
    model_final, open_model_write, owner_only_dir, publish_model, remove_model_entry,
    remove_model_tree, remove_tree, resume_model_write, unmark, validate_model_path,
};
pub use runtime_admission::{
    Mode, SpeechMode, admits_parent_bound, claude_mode, speech_mode, supports,
};
#[cfg(all(test, target_os = "macos"))]
pub(crate) use unix::process::helpers_tests::{pids as worker_pids, speaking_workers};
#[cfg(windows)]
use windows::launch_containment;

/// No other system has a launch adapter.
#[cfg(not(any(windows, target_os = "macos")))]
const fn launch_containment(_: Mode) -> Containment {
    Containment::Unsupported
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
#[test]
fn no_launch_mode_has_an_adapter_elsewhere() {
    for mode in [Mode::Detached, Mode::ParentBound] {
        assert_eq!(containment(mode), Containment::Unsupported, "{mode:?}");
        assert!(!supports(mode), "{mode:?}");
    }
}

pub(crate) use kumochi_process::DumpExclusion;
pub(crate) use runtime_admission::{require_mode, serve_speech, serve_voice};
pub(crate) use session_lock::UnlockOnDrop;
pub use session_lock::{SessionLock, SessionLockError};
#[cfg(test)]
pub(crate) use tls_control::in_connect_scope;
pub(crate) use tls_control::{
    ConnectCut, connect_owned_scope, connect_scope, connect_timeout_at, connect_with_cut,
};
pub(crate) use tls_provider::provider as tls_provider;
#[cfg(all(windows, test))]
pub(crate) use trust_roots::OFFLINE_ROOT;
#[cfg(test)]
pub(crate) use trust_roots::client_tls_from_roots;
#[cfg(not(any(windows, target_os = "macos")))]
pub use trust_roots::trust_roots;
pub(crate) use trust_roots::{
    LookupError, NativeTlsError, TrustDiagnostics, connect_native_tls, native_client_tls,
    native_http_builder,
};
pub use trust_roots::{NativeStream, TrustRoots, TrustRootsError};
#[cfg(windows)]
pub(crate) use windows::{PipeClient, bridge_peer, open_bridge, shell_connection};

#[cfg(windows)]
#[expect(unsafe_code, reason = "calls into Win32")]
mod windows;

/// Standard output as an unbuffered file: a duplicate of its handle, so what's written there
/// passes through no buffer the standard library keeps and never zeroes.
#[cfg(windows)]
pub(crate) fn raw_stdout() -> std::io::Result<std::fs::File> {
    use std::os::windows::io::AsHandle as _;
    Ok(std::io::stdout().as_handle().try_clone_to_owned()?.into())
}

/// Standard output as an unbuffered file: a duplicate of its descriptor, so what's written there
/// passes through no buffer the standard library keeps and never zeroes.
#[cfg(unix)]
pub(crate) fn raw_stdout() -> std::io::Result<std::fs::File> {
    use std::os::fd::AsFd as _;
    Ok(std::io::stdout().as_fd().try_clone_to_owned()?.into())
}

pub use kumochi_process::spawn_lock;
pub(crate) use kumochi_process::spawn_lock_until;

#[expect(unsafe_code, reason = "calls into the pinned sherpa-onnx C API")]
#[cfg_attr(
    not(any(windows, all(target_os = "macos", not(speech_leaf_fixture)))),
    expect(dead_code, reason = "the Mac speech worker activates it (G4)")
)]
pub(crate) mod sherpa;

#[cfg_attr(
    any(not(test), not(all(windows, target_arch = "x86_64"))),
    expect(
        dead_code,
        reason = "the GPU voice worker is the loader's first caller"
    )
)]
pub(crate) mod llama;

#[cfg(all(test, any(windows, target_os = "macos")))]
pub(crate) use kumochi_storage::{pause_after_check, paused};
#[cfg(all(target_os = "macos", draw_replay))]
pub(crate) use macos::clock::qpc_now;
#[cfg(target_os = "macos")]
pub(crate) use macos::ocr::recognize;
#[cfg(all(windows, debug_assertions))]
pub(crate) use windows::call_throwing_export;
#[cfg(all(test, windows))]
pub(crate) use windows::fake_claude::FAKE_CLAUDE;
#[cfg(all(test, windows))]
pub(crate) use windows::local_app_data;
#[cfg(windows)]
pub(crate) use windows::ocr::recognize;
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn recognize(
    _: &mut crate::screen::ocr::Bitmap,
) -> Option<Vec<Vec<crate::screen::ocr::Word>>> {
    None
}
#[cfg(all(windows, target_arch = "x86_64"))]
pub(crate) use windows::own_process_limit;
#[cfg(all(windows, draw_replay))]
pub(crate) use windows::qpc_now;
#[cfg(all(windows, debug_assertions))]
pub use windows::raise_access_violation;
#[cfg(windows)]
pub(crate) use windows::{
    DISPLAY_CAPTURE, display_at, qpc_age, qpc_left, screen_capturer, screen_elements,
};
#[cfg(all(test, windows))]
pub(crate) use windows::{DaclEntry, dacl_entries, dacl_sddl, set_dacl, this_user};
#[cfg(all(windows, draw_replay))]
pub(crate) use windows::{MARKS_PICTURE, marks_capturer};
#[cfg(windows)]
pub use windows::{
    PipeServer, STORE_SWAP, client_image, client_process, config_dir, create_owner_only, data_dir,
    detached_command, exit_code, free_space, has_exited, links_unsupported, model_free_space,
    process_image, product_folder, quiet_failures, replace_file, server_image, session_id,
    session_lock_path,
};
#[cfg(all(test, windows))]
pub(crate) use windows::{SpawnEdge, observe_next_spawn};
#[cfg(windows)]
pub(crate) use windows::{profile_dir, user_folders};

/// Whether this platform captures a display for a hold: Windows does, and the Mac through
/// `ScreenCaptureKit`.
#[cfg(not(windows))]
pub(crate) const DISPLAY_CAPTURE: bool = cfg!(target_os = "macos");

const MAC_SPEECH: SpeechMode = SpeechMode::Leaf;

/// Whether the screen worker makes the screen marks replay's generated picture. Only Windows has
/// that capturer; anywhere else a marks hold would capture the screen, so the replay refuses.
#[cfg(all(not(windows), draw_replay))]
pub(crate) const MARKS_PICTURE: bool = false;

/// No capturer here makes the marks picture; the brain never asks for one where
/// [`MARKS_PICTURE`] is false.
///
/// # Errors
/// Always `Unsupported`.
#[cfg(all(not(windows), draw_replay))]
pub(crate) fn marks_capturer() -> Result<Box<dyn crate::screen::Capturer>, crate::screen::Failure> {
    Err(crate::screen::Refusal::Unsupported.into())
}

/// No shared clock for shell input stamps is implemented here.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn qpc_age(_t_qpc: u64) -> Option<std::time::Duration> {
    None
}

/// The Windows deadline stamp for a budget that starts now, keeping the existing QPC encoding.
#[cfg(windows)]
pub(crate) fn qpc_at(budget: std::time::Duration) -> Option<u64> {
    windows::qpc_at(std::time::Instant::now().checked_add(budget)?)
}

/// No system-wide deadline clock is implemented here.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn qpc_at(_budget: std::time::Duration) -> Option<u64> {
    None
}

/// How long until a deadline stamp from `qpc_at`, so never known here.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn qpc_left(_stamp: u64) -> Option<std::time::Duration> {
    None
}

/// The monitor that covers a captured display's bounds now. Only Windows and macOS capture a
/// display, so there's none.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn display_at(
    _bounds: kumochi_protocol::geometry::PhysicalRect,
) -> Option<(kumochi_protocol::geometry::PhysicalRect, u32)> {
    None
}

/// The person's own folders a Claude Code launch is told of, read from the OS and never from the
/// brain's environment. Every other folder its environment names is Kumochi's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UserFolders {
    /// Windows, for a sign-in only, so the browser it opens uses the person's real profile and
    /// doesn't start in a folder of Kumochi's.
    #[cfg_attr(
        not(any(test, windows)),
        expect(
            dead_code,
            reason = "only Windows gives a sign-in the person's folders"
        )
    )]
    SignIn {
        profile: std::path::PathBuf,
        appdata: std::path::PathBuf,
        local_appdata: std::path::PathBuf,
        /// The working folder: the system's, where no one leaves project settings to be read.
        work: std::path::PathBuf,
    },
    /// macOS, for every launch: Claude Code keeps its sign-in in the login keychain, which it
    /// reaches through the real home folder.
    #[cfg_attr(
        not(any(test, target_os = "macos")),
        expect(dead_code, reason = "only the Mac gives a launch the real home folder")
    )]
    Home(std::path::PathBuf),
}

impl UserFolders {
    /// The real home a launch is told of, where it's told of one.
    pub(crate) fn home(self) -> Option<std::path::PathBuf> {
        match self {
            Self::Home(home) => Some(home),
            Self::SignIn { .. } => None,
        }
    }
}

/// The real home under which Claude Code leaves each question's log: the Mac's, where every
/// launch is told of it. None elsewhere, where every folder a question is told of is Kumochi's.
///
/// # Errors
/// Fails when the user database can't name it.
pub(crate) fn log_home() -> std::io::Result<Option<std::path::PathBuf>> {
    if !cfg!(target_os = "macos") {
        return Ok(None);
    }
    Ok(user_folders(FoldersFor::Other)?.and_then(UserFolders::home))
}

/// The launch the person's folders are read for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FoldersFor {
    SignIn,
    /// Version, Status or a question.
    Other,
}

/// The account's home, from the user database, for every launch, a sign-in or not.
///
/// # Errors
/// Fails when the user database can't name it; nothing is guessed from the environment.
#[cfg(target_os = "macos")]
pub(crate) fn user_folders(_: FoldersFor) -> std::io::Result<Option<UserFolders>> {
    kumochi_storage::account_home()
        .map(|home| Some(UserFolders::Home(home)))
        .map_err(|_| std::io::ErrorKind::NotFound.into())
}

/// Without a native resolver, no folder is guessed from the environment.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn user_folders(_: FoldersFor) -> std::io::Result<Option<UserFolders>> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(all(test, windows))]
pub(crate) use windows::test_pair;

#[cfg(test)]
#[test]
fn missing_data_root_diagnostics_name_the_platform_source() {
    let expected = if cfg!(target_os = "macos") {
        "macOS Application Support folder is unavailable"
    } else {
        "the local application data folder is unavailable"
    };
    assert_eq!(
        crate::store::StoreError::NoLocalAppData.to_string(),
        expected
    );
    assert_eq!(
        crate::logging::LoggingError::NoLocalAppData.to_string(),
        expected
    );
}
