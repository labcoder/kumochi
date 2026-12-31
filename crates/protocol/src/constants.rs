//! Every name that changes if the product is renamed, in one place.
//!
//! Debug builds use separate names for everything a running install also uses (pipes, mutexes,
//! credentials, folders), so a dev build never talks to or overwrites an installed Kumochi.

/// The name people see.
pub const DISPLAY_NAME: &str = "Kumochi";

/// The fixed product identity sent on GitHub requests.
pub const HTTP_USER_AGENT: &str = "Kumochi";

/// The public GitHub App client ID for Kumochi Dev or Kumochi App.
pub const GITHUB_CLIENT_ID: Option<&str> = if cfg!(debug_assertions) {
    Some("Iv23liKFSP0RTvDt9XGM")
} else if GATE_IDENTITY {
    None
} else {
    Some("Iv23lihFReOQBi8SrkG1")
};

/// Where Kumochi's source code is published.
pub const SOURCE_URL: &str = "https://github.com/labcoder/kumochi";

/// Where Kumochi's user guide is published.
pub const HELP_URL: &str = "https://github.com/labcoder/kumochi/tree/main/docs/user";

/// Whether About offers a report draft and Chat offers one after a crash.
pub const REPORTS_ENABLED: bool = true;

/// The only recipient of an About problem report draft.
pub const SUPPORT_ADDRESS: &str = "support@kumochi.ai";

/// The user guide's page on starting a fresh profile when one is too old to erase.
pub const ERASE_OLD_GUIDE_URL: &str = "https://github.com/labcoder/kumochi/blob/main/docs/user/accounts.md#if-a-profile-is-too-old-to-erase";

/// The user guide's page on the saved sign-ins Delete everything leaves behind.
pub const ERASE_CONNECTIONS_GUIDE_URL: &str = "https://github.com/labcoder/kumochi/blob/main/docs/user/accounts.md#if-delete-everything-leaves-connections-behind";

/// Kumochi's own documents: where the repository keeps each, and the name the package gives
/// it. About opens them by that name.
pub const DOCUMENTS: [(&str, &str); 6] = [
    ("LICENSE", "LICENSE.txt"),
    ("assets/licenses/third-party.txt", "third-party.txt"),
    ("assets/licenses/CC-BY-4.0.txt", "parakeet-license.txt"),
    ("assets/licenses/Apache-2.0.txt", "phonon-license.txt"),
    (
        "assets/licenses/BigScience-Open-RAIL-M.txt",
        "supertonic-license.txt",
    ),
    (
        "assets/licenses/LFM-Open-License-1.0.txt",
        "lfm3-audio-license.txt",
    ),
];

/// The assistant's name until the user picks their own.
pub const DEFAULT_ASSISTANT_NAME: &str = "Kumo";

/// The shell's target-native executable. Cargo's `[[bin]]` names must match.
pub const SHELL_EXE: &str = if cfg!(windows) {
    "kumochi.exe"
} else {
    "kumochi"
};

/// The `NativeShell` shell's Windows executable, which `cargo xtask stage-nsh` copies to
/// [`SHELL_EXE`] beside a brain. A test in `crates/shell-nsh` holds its `[[bin]]` name to this.
pub const NSH_SHELL_EXE: &str = "kumochi-nsh.exe";

/// The brain's executable stem, as a literal so [`BRAIN_HELPER`] can be built from it.
macro_rules! brain_stem {
    () => {
        "kumochid"
    };
}

/// The brain's target-native executable.
pub const BRAIN_EXE: &str = if cfg!(windows) {
    concat!(brain_stem!(), ".exe")
} else {
    brain_stem!()
};

/// The brain helper's executable inside the macOS shell bundle, relative to its `Contents`.
pub const BRAIN_HELPER: &str = concat!(
    "Helpers/",
    brain_stem!(),
    ".app/Contents/MacOS/",
    brain_stem!()
);

/// The macOS picture helper's executable, distinct from the Keychain-enabled brain.
pub const PICTURE_EXE: &str = "kumochi-picture";

/// The folder in the local application data root (logs, store, models) and the roaming one
/// (config).
pub const DATA_DIR: &str = ProductIdentity::ACTIVE.data_dir;

/// The non-roaming host anchor folder, a sibling of the active edition's data folder.
pub const HOST_ANCHOR_DIR: &str = ProductIdentity::ACTIVE.host_anchor_dir;

/// Whether this build honours the application data override pair below. Gate-identity and debug
/// builds do, so gate and test launches stay out of the real profile; a build with the release
/// names never reads it.
pub const HONOURS_APPDATA_OVERRIDE: bool =
    cfg!(debug_assertions) || cfg!(feature = "gate-identity");

/// Overrides the local application data root on Windows, where [`HONOURS_APPDATA_OVERRIDE`].
/// Only with [`ROAMING_APPDATA_OVERRIDE`]: one alone is refused.
pub const LOCAL_APPDATA_OVERRIDE: &str = "KUMOCHI_GATE_LOCALAPPDATA";

/// Overrides the roaming application data root on Windows, where [`HONOURS_APPDATA_OVERRIDE`].
pub const ROAMING_APPDATA_OVERRIDE: &str = "KUMOCHI_GATE_APPDATA";

/// Stored namespaces, selectable independently of the caller's build profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProductIdentity {
    /// The edition's name people see: the Windows executable's description, which Explorer names
    /// its taskbar button by.
    pub display_name: &'static str,
    /// The data and configuration folder.
    pub data_dir: &'static str,
    /// The independent local host anchor folder.
    pub host_anchor_dir: &'static str,
    /// The account credential service.
    pub credential_service: &'static str,
    /// The instance capability service.
    pub instance_service: &'static str,
    /// The per-session kernel object prefix.
    pub object_prefix: &'static str,
    /// The shell's single-instance lock prefix.
    pub shell_lock: &'static str,
    /// The shell's app id: the `AppUserModelID` its windows group by in the taskbar.
    pub shell_app_id: &'static str,
    /// The GPU voice worker's `AppContainer` profile, which holds its shader cache.
    pub voice_container: &'static str,
    /// The attachment sealing worker's `AppContainer` profile.
    pub seal_container: &'static str,
    /// The SVG drawing worker's `AppContainer` profile.
    pub svg_container: &'static str,
    /// The keys whose two signatures make an update answer this edition's
    /// ([`crate::update`]); either key does, so a lost key strands no copy.
    pub update_keys: &'static [crate::update::PublicKey],
}

/// Where a copy that updates itself asks for a newer version, and where it may go from there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdateSource {
    /// The one address every copy fetches the signed answer from.
    pub answer: &'static str,
    /// The page where a person gets the latest version themselves.
    pub page: &'static str,
    /// The only hosts the answer, a file it names and every redirect on the way may be on.
    pub hosts: &'static [&'static str],
}

/// Who updates this copy, fixed when it is built: itself, from this source, or with `None`
/// not Kumochi. A copy with `None` holds no check, no download, no switch and no address.
/// Only Kumochi itself has one, so a Dev or Gate build never asks the address.
pub const UPDATE_SOURCE: Option<UpdateSource> =
    if ProductIdentity::ACTIVE.is(ProductIdentity::RELEASE) {
        Some(KUMOCHI_UPDATE_SOURCE)
    } else {
        None
    };

/// Kumochi's own source. A copy that is out keeps asking this address, so it never changes.
const KUMOCHI_UPDATE_SOURCE: UpdateSource = UpdateSource {
    answer: "https://updates.kumochi.ai/update.answer",
    page: "https://github.com/labcoder/kumochi/releases",
    hosts: &[
        "updates.kumochi.ai",
        "raw.githubusercontent.com",
        "github.com",
        "release-assets.githubusercontent.com",
    ],
};

/// Kumochi's update keys: the main one, then the spare.
// shortcut: their SLH-DSA halves are [`UNMADE_UPDATE_HALF`] until the owner has made them, and no
// Release is signed meanwhile (`mac-bundle --prepare-beta`); the real halves replace both.
const UPDATE_KEYS: [crate::update::PublicKey; 2] = [
    update_key(
        b"cff8ce8a94394eab9c862f06cb7762b27153445a146723300fe1c9f19e2ba3db",
        b"0000000000000000000000000000000000000000000000000000000000000000",
    ),
    update_key(
        b"efc3fee94e51acc4eb7e9ba8b8fcad00f5354e64aed87a59086d28f6ca386e5a",
        b"0000000000000000000000000000000000000000000000000000000000000000",
    ),
];

/// Stands where an update key's SLH-DSA half isn't made yet. Nobody takes it for a key, and a
/// Release whose keys hold it isn't signed.
pub const UNMADE_UPDATE_HALF: [u8; 32] = [0; 32];

/// Stand-in update keys for rehearsals, which only Dev and Gate builds trust. Their secret halves
/// are published: the Ed25519 halves are RFC 8032's first two test vectors, and the SLH-DSA
/// halves the first two keys of NIST's SLH-DSA-SHA2-128f signature generation tests (ACVP
/// `SLH-DSA-sigGen-FIPS205`, group 1, cases 1 and 2).
const REHEARSAL_UPDATE_KEYS: [crate::update::PublicKey; 2] = [
    update_key(
        b"d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
        b"61e2cfb46230e632892fe6c715a4d041d71a383d9f0a1ed7fcbd28bd0934f4b0",
    ),
    update_key(
        b"3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
        b"e60c9307fe28b2658c02691ed88c4eacbc5f78469e7dc99bef209373ea480a8f",
    ),
];

/// An update key from its Ed25519 half and its SLH-DSA half, as `update-answer public` prints them.
const fn update_key(ed25519: &[u8], slh_dsa: &[u8]) -> crate::update::PublicKey {
    match (crate::update::unhex(ed25519), crate::update::unhex(slh_dsa)) {
        (Some(ed25519), Some(slh_dsa)) => crate::update::PublicKey { ed25519, slh_dsa },
        _ => panic!("each half of an update key is 64 lowercase hex digits"),
    }
}

/// Builds one edition's names from its display literal, its lowercase prefix, its shell's app id
/// and its `AppContainer` prefix, so each edition spells its name once, and gives it its update keys.
macro_rules! identity {
    ($name:literal, $prefix:literal, $app_id:literal, $container:literal, $keys:expr) => {
        ProductIdentity {
            display_name: $name,
            data_dir: $name,
            host_anchor_dir: concat!($name, " Host Anchor"),
            credential_service: $name,
            instance_service: concat!($name, " instance"),
            object_prefix: $prefix,
            shell_lock: concat!($prefix, "-shell"),
            shell_app_id: $app_id,
            voice_container: concat!($container, ".Voice"),
            seal_container: concat!($container, ".Seal"),
            svg_container: concat!($container, ".Svg"),
            update_keys: $keys,
        }
    };
}

impl ProductIdentity {
    /// Installed product namespaces, even when selected by debug-built tooling.
    pub const RELEASE: Self = identity!(
        "Kumochi",
        "kumochi",
        "ai.kumochi.shell",
        "Kumochi",
        &UPDATE_KEYS
    );

    /// Isolated development namespaces.
    pub const DEV: Self = identity!(
        "Kumochi Dev",
        "kumochi-dev",
        "ai.kumochi.dev.shell",
        "KumochiDev",
        &REHEARSAL_UPDATE_KEYS
    );

    /// The gate tools' own namespaces (OSC-680), so a gate run never touches either real identity.
    /// Only the `gate-identity` feature selects them, and only a gate tool's command line enables
    /// it: never a manifest, a default or another crate.
    pub const GATE: Self = identity!(
        "Kumochi Gate",
        "kumochi-gate",
        "ai.kumochi.gate.shell",
        "KumochiGate",
        &REHEARSAL_UPDATE_KEYS
    );

    /// Names used by the running app, unchanged from the profile-dependent aliases.
    pub const ACTIVE: Self = if cfg!(feature = "gate-identity") {
        Self::GATE
    } else if cfg!(debug_assertions) {
        Self::DEV
    } else {
        Self::RELEASE
    };
}

const _: () = {
    if cfg!(feature = "mac-bundle-dev") {
        require_bundle_identity(ProductIdentity::DEV);
    }
    if cfg!(feature = "mac-bundle-release") {
        require_bundle_identity(ProductIdentity::RELEASE);
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        assert!(
            ProductIdentity::ACTIVE.mac_speech() == cfg!(feature = "mac-speech-libraries"),
            "macOS beta speech libraries do not match speech admission"
        );
    }
};

const fn require_bundle_identity(expected: ProductIdentity) {
    assert!(
        ProductIdentity::ACTIVE.is(expected),
        "macOS bundle edition does not match the compiled product identity"
    );
}

impl ProductIdentity {
    /// Whether this is the edition `other`, for constants: each edition has its own prefix.
    const fn is(self, other: Self) -> bool {
        let (own, other) = (
            self.object_prefix.as_bytes(),
            other.object_prefix.as_bytes(),
        );
        let mut matched = 0;
        while matched < own.len() && matched < other.len() && own[matched] == other[matched] {
            matched += 1;
        }
        matched == own.len() && matched == other.len()
    }

    /// Whether a Mac build of this edition may run the speech workers. On arm64 only: Dev in a
    /// debug build, and a bundle only with the speech libraries in it (`mac-speech-libraries`);
    /// Release only as its bundle made with them, never an ordinary optimized build. Gate never.
    /// A plain Cargo build starts no brain, so only tests ask it there. This is the one rule: the
    /// brain starts the workers by it and the shell offers speech input by it. Each then leaves
    /// out its own builds without them, by its own features (first light, the brain's fixtures),
    /// and the brain also needs macOS 14.
    #[must_use]
    pub const fn mac_speech(self) -> bool {
        let libraries = cfg!(feature = "mac-speech-libraries");
        let bundle = cfg!(any(
            feature = "mac-bundle-dev",
            feature = "mac-bundle-release"
        ));
        cfg!(all(target_os = "macos", target_arch = "aarch64"))
            && if self.is(Self::DEV) {
                cfg!(debug_assertions) && (libraries || !bundle)
            } else {
                self.is(Self::RELEASE) && cfg!(feature = "mac-bundle-release") && libraries
            }
    }
}

/// An edition's macOS bundle identifiers and group names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppleIds {
    /// The shell's bundle identifier, which is also the App ID its profile names.
    pub shell: &'static str,
    /// The nested brain's bundle identifier and App ID.
    pub brain: &'static str,
    /// The picture helper's signing identifier and App Sandbox container name.
    pub picture: &'static str,
    /// The app group suffix reserved under the signing team. No bundle claims it yet.
    pub app_group: &'static str,
    /// The keychain group suffix the shell and brain share, under their App ID prefix.
    pub instance_group: &'static str,
}

impl AppleIds {
    /// The Dev edition's isolated identifiers.
    pub const DEV: Self = Self {
        shell: ProductIdentity::DEV.shell_app_id,
        brain: "ai.kumochi.dev.brain",
        picture: "ai.kumochi.dev.picture",
        app_group: "ai.kumochi.dev.shared",
        instance_group: "ai.kumochi.dev.instance",
    };

    /// The Release edition's identifiers.
    pub const RELEASE: Self = Self {
        shell: ProductIdentity::RELEASE.shell_app_id,
        brain: "ai.kumochi.brain",
        picture: "ai.kumochi.picture",
        app_group: "ai.kumochi.shared",
        instance_group: "ai.kumochi.instance",
    };

    /// The identifiers of an edition allowed to run on the Mac: Dev and Release, never Gate, which
    /// has none. This is the one rule: the shell's start, its right to own a brain, the brain's
    /// start, the Keychain items and the grant tile all ask it.
    #[must_use]
    pub fn admitted(identity: ProductIdentity) -> Option<Self> {
        match identity {
            ProductIdentity::DEV => Some(Self::DEV),
            ProductIdentity::RELEASE => Some(Self::RELEASE),
            _ => None,
        }
    }
}

/// What only a Gate-identity build of the shell and the brain carries, in the line each logs at
/// start, so a gate tool can tell its images from any other build, which compiles the Gate names
/// for comparison too.
pub const GATE_EDITION: &str = "kumochi-edition-gate";

/// The edition this build logs at start: [`GATE_EDITION`] only in a Gate-identity build.
pub const EDITION: &str = if cfg!(feature = "gate-identity") {
    GATE_EDITION
} else {
    "kumochi-edition-other"
};

/// Whether this is a Gate-identity build. A gate-only feature of another crate asserts it at
/// compile time, so it never builds into a Dev or release product.
pub const GATE_IDENTITY: bool = cfg!(feature = "gate-identity");

/// Check an entered Anthropic key before saving it. Each side reads this once and passes
/// it on as a value so tests cover both modes.
pub const VERIFIED_KEY_ENTRY: bool = true;

/// A one-shot Windows test pair, never an ordinary Gate tool or a shipping build.
pub const SCOPED_GATE: bool = cfg!(feature = "scoped-gate");
/// A launch mode, not an edition. Ordinary Gate recovery has no authority over this pair.
pub const SCOPED_GATE_MARKER: &str = "kumochi-launch-scoped-pair";
const _: () = assert!(
    !SCOPED_GATE
        || (GATE_IDENTITY
            && !cfg!(debug_assertions)
            && matches!(crate::platform::Os::CURRENT, crate::platform::Os::Windows)),
    "scoped-gate requires a Windows release build with explicit gate-identity"
);

/// A Gate run's public ID: a scoped pair's, or a harness run's for its instance credential.
pub const GATE_RUN_ENV: &str = "KUMOCHI_GATE_RUN";
/// Private run parents below Known Local `AppData`, outside the ordinary gate tools' recovery.
pub const SCOPED_GATE_DIR: &str = "kumochi-gate-scoped";
/// The initiating shell PID after `--parent-bound` in a scoped pair.
pub const GATE_SHELL_ARG: &str = "--gate-shell=";

mod draw_admission;
pub use draw_admission::{DrawRefusal, Side, StartMode, draw_admission};

/// The log folder, in the [`DATA_DIR`] folder in the local application data root.
pub const LOGS_DIR: &str = "logs";

/// `NativeShell`'s own storage folder (window placement and web storage), in the [`DATA_DIR`]
/// folder so a throwaway profile isolates it and an erase removes it.
pub const WINDOW_STATE_DIR: &str = "window-state";

/// The brain's SQLite store, in the [`DATA_DIR`] folder in the local application data root.
pub const STORE_FILE: &str = "history.db";

/// The store's name before [`STORE_FILE`]. A build that finds it copies it once, then removes
/// every file under this name at each start and never opens it again.
pub const LEGACY_STORE_FILE: &str = "kumochi.db";

/// The copy of [`LEGACY_STORE_FILE`] until it's published as [`STORE_FILE`].
pub const STORE_STAGE_FILE: &str = "history.db.adopting";

/// The brain's credential authority, beside [`STORE_FILE`]; the gate tools' cleanup reads it too.
pub const AUTHORITY_FILE: &str = "credentials.db";

/// The empty account-session lock file, in the [`DATA_DIR`] folder in the local application
/// data root.
pub const SESSION_LOCK: &str = "session.lock";

/// The user's settings, in the [`DATA_DIR`] folder in the roaming application data root, beside
/// the store on macOS.
pub const CONFIG_FILE: &str = "config.toml";

/// Log file name prefixes; the appender adds the date. Neither may start with the other, because
/// the appender prunes old files by prefix and would count the other process's logs.
pub const BRAIN_LOG: &str = "kumochi-brain";
/// See [`BRAIN_LOG`]; the screen worker's own file.
pub const SCREEN_LOG: &str = "kumochi-screen";
/// See [`BRAIN_LOG`]; the speech worker's own file.
pub const SPEECH_LOG: &str = "kumochi-speech";
/// See [`BRAIN_LOG`]; the GPU voice worker's own file.
pub const VOICE_LOG: &str = "kumochi-voice";
/// See [`BRAIN_LOG`]; Claude Code's MCP bridge, in the launch's own folder.
pub const BRIDGE_LOG: &str = "kumochi-bridge";
/// See [`BRAIN_LOG`].
pub const SHELL_LOG: &str = "kumochi-shell";

/// The label at the start of every session prologue (`Kumochi session`). Release and Dev share
/// it: the prologue's channel byte keeps their sessions apart.
pub const SESSION_LABEL: &str = "Kumochi session";

/// The sole argument for a brain the shell starts under its own lifetime.
pub const PARENT_BOUND: &str = "--parent-bound";

/// The argument after [`PARENT_BOUND`] that starts the offline drawing replay; only a macOS
/// `first-light` debug brain accepts it.
pub const DRAW_REPLAY_ARG: &str = "--draw-replay";

/// An optional count of model requests on a debug parent-bound launch.
pub const LIVE_BUDGET_ARG: &str = "--live-budget=";

/// What the shell starts its owned brain to serve, and its optional live request cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParentBoundStart {
    /// Configured engines or the offline drawing replay.
    pub mode: StartMode,
    /// The positive model request limit for this launch; `None` is uncapped.
    pub live_budget: Option<u32>,
}

impl From<StartMode> for ParentBoundStart {
    fn from(mode: StartMode) -> Self {
        Self {
            mode,
            live_budget: None,
        }
    }
}

/// Reads a positive request count. The legacy environment reader still maps invalid or zero to zero.
#[must_use]
pub fn live_budget_count(value: &str) -> Option<u32> {
    value
        .trim()
        .parse::<std::num::NonZeroU32>()
        .ok()
        .map(std::num::NonZeroU32::get)
}

/// The explicit argument carrying an approved cap to the next process.
#[must_use]
pub fn live_budget_arg(count: u32) -> String {
    format!("{LIVE_BUDGET_ARG}{count}")
}

/// The model slug the offline drawing replay answers as, on the `ChatGpt` connection.
pub const DRAW_REPLAY_MODEL: &str = "draw-replay";

/// The one byte a parent-bound brain writes on its control leg once its instance item is
/// published, before the handshake: the shell reads the item only after it.
pub const SESSION_READY: u8 = b'R';

/// The brain's exit code when another session of this user holds its profile or instance: a
/// refusal the shell backs off from, not a crash.
pub const BRAIN_EXIT_BUSY: u8 = 75;

/// A brain's exit code when this edition's data folder, a folder above it or its lock isn't
/// trusted: custody's refusal for a parent-bound brain, the start gate's folder chain for a
/// detached one. The shell says so.
pub const BRAIN_EXIT_FOLDER_UNTRUSTED: u8 = 78;

/// A parent-bound brain found a missing or empty store whose old copy may remain after a purge.
pub const BRAIN_EXIT_STORE_RETIRED: u8 = 79;

/// A parent-bound brain couldn't rule out a pending erase, which it can't complete.
pub const BRAIN_EXIT_ERASE_OWED: u8 = 80;

/// A detached brain's exit code when the OS credential store is too full to take its instance
/// capability: the shell that started it shows how to make room instead of retrying.
pub const BRAIN_EXIT_STORE_FULL: u8 = 77;

/// The shell's exit code after an erase it asked for: the brain starts a fresh shell, with no
/// crash backoff and no drawing clear.
pub const SHELL_EXIT_RESTART: u8 = 76;

/// Grace a parent shell gives its owned brain before forcing retirement.
pub const BRAIN_CHILD_QUIT_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

/// The shell's exit code when it refused to start before linking, since it must draw and its
/// drawing owner didn't start: the brain counts no crash, clears no drawing and relaunches nothing.
pub const SHELL_EXIT_REFUSED: u8 = 71;

/// The pipe Claude Code's MCP bridge connects back on, after [`OBJECT_PREFIX`], the session and a
/// dash, and before the launch's value.
pub const BRIDGE_PIPE: &str = "claude-bridge";

/// Prefix of every per-session kernel object name: pipes and mutexes.
pub const OBJECT_PREFIX: &str = ProductIdentity::ACTIVE.object_prefix;

/// The credential store service for the user's credentials (accounts and keys, from slice 3).
pub const CREDENTIAL_SERVICE: &str = ProductIdentity::ACTIVE.credential_service;

/// The credential store service for the rotating instance capability.
pub const INSTANCE_SERVICE: &str = ProductIdentity::ACTIVE.instance_service;

/// Base name of the shell's single-instance lock file in [`DATA_DIR`].
/// Windows uses `<SHELL_LOCK>-<session id>.lock` under `%LOCALAPPDATA%`.
/// macOS uses `<SHELL_LOCK>.lock` under `~/Library/Application Support`.
pub const SHELL_LOCK: &str = ProductIdentity::ACTIVE.shell_lock;

/// The shell's app id for this edition ([`ProductIdentity::shell_app_id`]).
pub const SHELL_APP_ID: &str = ProductIdentity::ACTIVE.shell_app_id;

/// The GPU voice worker's `AppContainer` profile for this edition
/// ([`ProductIdentity::voice_container`]).
pub const VOICE_CONTAINER: &str = ProductIdentity::ACTIVE.voice_container;

/// The attachment sealing worker's `AppContainer` profile for this edition
/// ([`ProductIdentity::seal_container`]).
pub const SEAL_CONTAINER: &str = ProductIdentity::ACTIVE.seal_container;

/// The brain's argument that runs it as the attachment sealing worker: one picked image in on
/// stdin, one sealed JPEG or refusal out on stdout, inside [`SEAL_CONTAINER`].
pub const SEAL_WORKER_ARG: &str = "--seal-worker";

/// The SVG drawing worker's `AppContainer` profile for this edition
/// ([`ProductIdentity::svg_container`]).
pub const SVG_CONTAINER: &str = ProductIdentity::ACTIVE.svg_container;

/// The brain's argument that runs it as the SVG drawing worker: one checked SVG in on stdin, one
/// picture or refusal out on stdout, inside [`SVG_CONTAINER`].
pub const SVG_WORKER_ARG: &str = "--svg-worker";

/// The brain's argument that deletes this edition's worker containers and exits, for the
/// uninstaller: they are outside the folder it removes.
pub const FORGET_CONTAINERS_ARG: &str = "--forget-containers";

/// The brain's argument that removes the profile's connections and exits, for the uninstaller. One
/// more says what becomes of the rest: [`UNINSTALL_KEEP`] or [`UNINSTALL_DELETE`].
pub const UNINSTALL_ARG: &str = "--uninstall";
/// Keeps settings, chats, tasks, logs and voice models.
pub const UNINSTALL_KEEP: &str = "keep";
/// Deletes them too.
pub const UNINSTALL_DELETE: &str = "delete";

/// [`UNINSTALL_ARG`]'s exit code when Kumochi is open, so nothing was removed.
pub const UNINSTALL_OPEN: i32 = 3;
/// [`UNINSTALL_ARG`]'s exit code when it knows what's left, plus the bits below and `1 << n` for each
/// thing it should have removed, the nth of `message::Category::ALL`. No other start of a brain ends
/// above 255, so an older one, which takes the argument for a normal start and can end with 0, is
/// never taken for done. Any other code means it couldn't tell.
pub const UNINSTALL_DONE: i32 = 0x400;
/// Connections this profile has no record of are left.
pub const UNINSTALL_OTHERS: i32 = 0x80;
/// An erase that began earlier is still owed, and the next start finishes it.
pub const UNINSTALL_OWED: i32 = 0x100;

/// The folder in the profile's data that holds a newer version until it is installed: each
/// download in a folder named by its SHA-256, under [`UPDATE_SETUP`] or [`UPDATE_ARCHIVE`].
pub const UPDATE_FOLDER: &str = "updates";
/// The name Windows' download is kept under: the installer.
pub const UPDATE_SETUP: &str = "Setup.exe";
/// The name the Mac's download is kept under: the zipped app.
pub const UPDATE_ARCHIVE: &str = "app.zip";

/// The file in [`UPDATE_FOLDER`] that stays open, shared with no one, from the moment an install
/// is decided until the installer has ended. A start that finds it held ends at once.
pub const UPDATE_LOCK: &str = "install.lock";

/// How long a starting shell waits for the brain's install before it ends that brain and goes on
/// [guess]: checking the file takes a second or two, and a start is waiting.
pub const UPDATE_INSTALL_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// How many times the installer is started for one download: About says "the next time" after
/// the first and "the next version" after the second, so this isn't a tuning key.
pub const UPDATE_INSTALL_TRIES: u8 = 2;

/// The brain's argument that installs the newer version this profile holds and exits, for the
/// shell's start, before any brain runs. With [`UPDATE_INSTALL_NOW`] after it the person pressed
/// Restart to update, so the switch isn't asked. After an install that stopped halfway a newer
/// shell asks an older brain, so neither word nor [`UPDATE_INSTALLING`] ever changes.
pub const UPDATE_INSTALL_ARG: &str = "--install-update";
/// The person chose this install.
pub const UPDATE_INSTALL_NOW: &str = "now";
/// [`UPDATE_INSTALL_ARG`]'s exit code once the installer runs: the shell that asked ends at once,
/// so both programs can be replaced. Any other code means nothing was started.
pub const UPDATE_INSTALLING: u8 = 81;
/// Setup's flag, after `/S`, for an update Kumochi started itself: it waits for both programs
/// to end, and opens Kumochi again whatever happened.
pub const SETUP_UPDATE_FLAG: &str = "/UPDATE";
/// The shell's flag at the start that follows Restart to update: its first act installs
/// whatever the switch says.
pub const SHELL_UPDATE_NOW: &str = "--update-now";
/// The shell's flag at the start Setup makes once an update ended, well or badly: this start
/// installs nothing, so a version that couldn't be installed is tried at a later start and not
/// in a loop. A later version's Setup gives it to this shell, so its name never changes.
pub const SHELL_AFTER_UPDATE: &str = "--after-update";
/// The one argument Setup gives each staged program before it replaces an installed one. The
/// program answers with [`CHECK_OK`] and does nothing else; a program that can't load on this
/// computer, or a brain that can't open this profile, answers otherwise or not at all.
pub const CHECK_ARG: &str = "--check";
/// [`CHECK_ARG`]'s exit code: this program runs here.
pub const CHECK_OK: u8 = 82;

/// The credential store account under [`INSTANCE_SERVICE`] holding the capability. Windows
/// appends the session id ([`instance_entry`]), since each session runs its own brain; a Gate
/// harness run appends its run id instead ([`run_instance_entry`]), so its item can never be a
/// desk package's; macOS uses it as is.
pub const INSTANCE_ACCOUNT: &str = "capability";

/// The vault's maximum number of chunks in one record slot.
pub const ACCOUNT_MAX_CHUNKS: usize = 64;

/// The vault's chunked records, account first, revocations second.
pub const ACCOUNT_CHUNKED_RECORDS: [&str; 2] = ["chatgpt", "revoke"];

/// An exact raw-store target; unlike keyring entries, the vault uses slash joining.
#[must_use]
pub fn account_target(service: &str, entry: &str) -> String {
    format!("{service}/{entry}")
}

/// Every account/key target, including both vault slots and the shell's key staging record.
pub fn account_targets(service: &str) -> impl Iterator<Item = String> + '_ {
    ["host", "signout"]
        .into_iter()
        .map(move |entry| account_target(service, entry))
        .chain(ACCOUNT_CHUNKED_RECORDS.into_iter().flat_map(move |record| {
            std::iter::once(account_target(service, record)).chain((0..2).flat_map(move |slot| {
                (0..ACCOUNT_MAX_CHUNKS)
                    .map(move |index| account_target(service, &format!("{record}/{slot}/{index}")))
            }))
        }))
        .chain([
            anthropic_key_target(service),
            anthropic_staging_target(service),
        ])
}

/// The keyring account for a Windows session's capability.
#[must_use]
pub fn instance_entry(session: u32) -> String {
    format!("{INSTANCE_ACCOUNT}-{session}")
}

/// The Windows Credential Manager target used by keyring for an instance capability.
#[must_use]
pub fn instance_target(service: &str, session: u32) -> String {
    // keyring's Windows backend joins the account and service with a dot, not a slash.
    format!("{}.{service}", instance_entry(session))
}

/// The keyring account for a Gate harness run's capability: the run id alone scopes it, since
/// one gate run runs at a time per user. A desk Gate package, Release and Dev use
/// [`instance_entry`].
#[must_use]
pub fn run_instance_entry(run: &str) -> String {
    format!("{INSTANCE_ACCOUNT}-run-{run}")
}

/// The Windows Credential Manager target used by keyring for a Gate harness run's capability.
#[must_use]
pub fn run_instance_target(service: &str, run: &str) -> String {
    // keyring's Windows backend joins the account and service with a dot, not a slash.
    format!("{}.{service}", run_instance_entry(run))
}

/// Whether `run` is a Gate run id: 32 lowercase hexadecimal digits. One rule for the run's
/// marker, its lock line and the variable its images read.
#[must_use]
pub fn is_run_id(run: &str) -> bool {
    run.len() == 32
        && run
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The `dwExtraInfo` the approved input-session harness puts on every input it injects, so the
/// harness's own fixture tells it from the user's input.
pub const INPUT_SESSION_MARKER: usize = 0x4350_5331;

/// The shell's single focus-grant input at `OpenInput`.
pub const FOCUS_INPUT_MARKER: usize = 0x4350_5346;

/// Kumochi's own Claude Code folder, in the [`DATA_DIR`] folder in the local application data
/// root: its `config` folder is `CLAUDE_CONFIG_DIR`, where Claude Code keeps its sign-in and
/// Kumochi never looks, beside the profile, application data, temporary and working folders it's
/// given.
pub const CLAUDE_CODE_DIR: &str = "claude-code";
/// The lock a brain holds, beside [`CLAUDE_CODE_DIR`], for as long as any `claude` it started
/// may still be running, so no other brain starts one against the same folder.
pub const CLAUDE_CODE_LOCK: &str = "claude-code.lock";
/// The marker a Disconnect writes, beside [`CLAUDE_CODE_DIR`], before it signs out; while it
/// stands, the folder is deleted before any `claude` starts.
pub const CLAUDE_CODE_DELETING: &str = "claude-code.deleting";
/// The folder for each Claude Code launch's owned folders, in the [`DATA_DIR`] folder in the local
/// application data root.
pub const ENGINE_DIR: &str = "engine";
/// The MCP server name Claude Code sees, so its tools are `mcp__kumochi__*`.
pub const MCP_SERVER_NAME: &str = "kumochi";
/// The credential store account under [`CREDENTIAL_SERVICE`] holding the Anthropic API key.
pub const ANTHROPIC_KEY_ACCOUNT: &str = "anthropic-key";
/// The account the shell stages a pasted key in, for the brain to check and move.
pub const ANTHROPIC_STAGING_ACCOUNT: &str = "anthropic-key-staged";

/// The exact active-key target shared by the vault and purge inventory.
#[must_use]
pub fn anthropic_key_target(service: &str) -> String {
    format!("{ANTHROPIC_KEY_ACCOUNT}.{service}")
}

/// The exact staging target shared by the shell, vault and purge inventory.
#[must_use]
pub fn anthropic_staging_target(service: &str) -> String {
    format!("{ANTHROPIC_STAGING_ACCOUNT}.{service}")
}

/// The path segment that sets write-once credential generations apart from every legacy name.
pub const CREDENTIAL_GENERATION_SEGMENT: &str = "gen";

/// The exact name of chunk `index` of one write-once credential generation.
#[must_use]
pub fn generation_target(service: &str, kind: &str, generation: &str, index: usize) -> String {
    format!("{service}/{CREDENTIAL_GENERATION_SEGMENT}/{kind}/{generation}/{index}")
}

/// The kind label of a pasted Anthropic key's generations, the one kind the shell stages.
pub const ANTHROPIC_GENERATION_KIND: &str = "anthropic";

/// One name in [`generation_target`]'s exact shape, split into its parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenerationName<'a> {
    /// The kind's label.
    pub kind: &'a str,
    /// The generation in [`generation_hex`]'s spelling.
    pub generation: &'a str,
    /// The chunk's index.
    pub index: usize,
}

/// The inverse of [`generation_target`]: `name`'s parts when it is exactly that shape under
/// `service`, with 32 lowercase hex digits and a canonically written index, and nothing else.
#[must_use]
pub fn generation_name<'a>(service: &str, name: &'a str) -> Option<GenerationName<'a>> {
    let rest = name
        .strip_prefix(service)?
        .strip_prefix('/')?
        .strip_prefix(CREDENTIAL_GENERATION_SEGMENT)?
        .strip_prefix('/')?;
    let mut parts = rest.split('/');
    let (kind, generation, index) = (parts.next()?, parts.next()?, parts.next()?);
    let hex = generation.len() == 32
        && generation
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    let parsed = index.parse::<usize>().ok()?;
    (hex && parts.next().is_none() && parsed.to_string() == index).then_some(GenerationName {
        kind,
        generation,
        index: parsed,
    })
}

/// The credential chunk size, below Windows' generic credential blob limit.
pub const CREDENTIAL_CHUNK_SIZE: usize = 2000;

/// One write-once credential's exact bounded layout, shared by both processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CredentialLayout(usize);

impl CredentialLayout {
    /// Refuses records above the existing 48-KiB authority bound.
    pub fn new(bytes: usize) -> Option<Self> {
        (bytes <= 49152).then_some(Self(bytes))
    }
    /// The exact total byte length.
    pub const fn bytes(self) -> usize {
        self.0
    }
    /// The number of names, including one empty chunk for an empty record.
    pub fn chunks(self) -> usize {
        self.0.div_ceil(CREDENTIAL_CHUNK_SIZE).max(1)
    }
    /// The exact size of a chunk at an index below `chunks()`.
    pub fn chunk_len(self, index: usize) -> usize {
        if index + 1 < self.chunks() {
            CREDENTIAL_CHUNK_SIZE
        } else {
            self.0 - CREDENTIAL_CHUNK_SIZE * (self.chunks() - 1)
        }
    }
}

/// Canonical lowercase identity spelling for every generation's target names.
pub fn generation_hex(id: &[u8; 16]) -> String {
    use std::fmt::Write as _;
    id.iter().fold(String::with_capacity(32), |mut hex, byte| {
        write!(hex, "{byte:02x}").expect("writing into a String cannot fail");
        hex
    })
}
/// Where Claude Code's native installer puts `claude.exe`, under `%USERPROFILE%`, in the order they're tried.
pub const CLAUDE_CODE_PATHS: &[&str] = &[r".local\bin\claude.exe"];
/// Native macOS launcher relative to the profile's `.local` directory.
pub const MAC_CLAUDE_BIN: &str = "bin/claude";
/// Native macOS version store relative to the same `.local` directory.
pub const MAC_CLAUDE_VERSIONS: &str = "share/claude/versions";
/// Dev builds only: set this to a file path and the brain records every pipe frame there, for
/// `cargo xtask pipe-dump`. Capabilities are zeroed in the recording.
pub const PIPE_TAP_ENV: &str = "KUMOCHI_PIPE_TAP";

/// Dev builds only: set this to a fixture script and the brain's fixture engine plays it instead
/// of the built-in one.
pub const FIXTURE_ENV: &str = "KUMOCHI_FIXTURE";
/// Dev builds only: fail the screen worker's next request.
pub const SCREEN_FAULT_ENV: &str = "KUMOCHI_SCREEN_FAULT";

/// Whether a user may point Kumochi at a model server on this machine's loopback address. While
/// it's off no setting, saved choice or job can reach one.
pub const LOCAL_CHAT: bool = true;

/// Whether that server may be sent pictures. Off: no request to it carries one, and Settings doesn't
/// ask the user to allow it.
pub const LOCAL_PICTURES: bool = true;

/// The oldest Ollama that can answer: the first that takes a name it runs only on this computer
/// (docs/development/engines.md, "Before each run"). `docs/user/tuning.md` names it too.
pub const OLDEST_OLLAMA: &str = "0.18.0";

/// Whether a typed send may ask for the screen, where the system can capture one. Off, the shell
/// offers no screen button and the brain refuses every typed screen turn in order; both sides flip
/// together (OSC-1105).
pub const TYPED_SCREEN: bool = true;

/// Whether a typed send may carry an image the user attached. The shell offers one only where
/// it supports a contained sealing worker. Off, it offers no picture button and
/// the brain refuses every attached turn in order, holding none of its upload; both sides flip
/// together (OSC-857).
pub const ATTACH_IMAGES: bool = true;

/// Whether a finished SVG or Mermaid flowchart in an answer shows as a picture. Off: every diagram
/// stays its code block and no drawing worker starts. A worker that can't start leaves code too.
pub const DIAGRAM_PICTURES: bool = true;

/// Whether a person's own message that names a local MP4 shows a preview and a button to open it
/// in the default player. Off: no card is drawn and no file is opened (OSC-961).
pub const CHAT_VIDEO: bool = true;

/// Dev builds only: the most model requests the brain may send, set by `cargo xtask live`.
/// A value that isn't a count allows none.
pub const LIVE_BUDGET_ENV: &str = "KUMOCHI_LIVE_BUDGET";
/// The debug allowance for Anthropic catalog requests in one process.
pub const LIVE_KEY_CATALOG_BUDGET_ENV: &str = "KUMOCHI_LIVE_KEY_CATALOG_BUDGET";
/// The debug allowance for Anthropic Messages requests in one process.
pub const LIVE_KEY_MESSAGES_BUDGET_ENV: &str = "KUMOCHI_LIVE_KEY_MESSAGES_BUDGET";

/// Enables content-free `ChatGPT` attempt stamps in a copied Dev brain.
pub const LIVE_CHATGPT_TEXT_ENV: &str = "KUMOCHI_LIVE_CHATGPT_TEXT";
/// The folder that holds numbered copies for Dev live checks.
pub const LIVE_RUNS_DIR: &str = "live";
/// The executable folder within one copied Dev live check.
pub const LIVE_RUN_BIN_DIR: &str = "bin";
/// The content-free record within one copied Dev live check.
pub const LIVE_CHATGPT_TEXT_STAMPS_FILE: &str = "chatgpt-text.stamps";
/// Gate drawing replay only: `NativeShell`'s content-free accepted-paint stamps, beside the brain's.
pub const DRAW_PAINT_STAMPS_FILE: &str = "draw-paint.stamps";
/// Gate drawing replay only: `NativeShell`'s content-free rest timing, beside its paint stamps.
pub const DRAW_REST_STAMPS_FILE: &str = "draw-rest.stamps";
/// Gate narrated drawing replay only: when `NativeShell` predicted each step's speech would start,
/// beside its paint stamps.
pub const DRAW_ONSET_STAMPS_FILE: &str = "draw-onset.stamps";
/// Gate drawing replay only: `1` makes the replay's three timing steps start with their speech,
/// which the shell plays as silence.
pub const DRAW_NARRATED_ENV: &str = "KUMOCHI_DRAW_NARRATED";
/// Builds with the drawing replay only: a Windows debug build, a `gate-draw-replay` Gate release or
/// the macOS first-light debug build. `1` selects the screen marks replay, and `overlap` the same
/// replay with two overlapping boxes. The brain starts its screen worker to generate each hold's
/// picture instead of capturing, and answers the run that carries it with recorded screen marks. A
/// start without the drawing replay refuses it; only Windows makes the picture.
pub const DRAW_MARKS_ENV: &str = "KUMOCHI_DRAW_MARKS";

/// Dev builds only: the most Claude Code launches the brain may seed. Every seeded launch counts
/// as one: a run's question, a compaction inside a run, and each title and compaction job. A value
/// that isn't a count allows none.
pub const CLAUDE_QUESTIONS_ENV: &str = "KUMOCHI_CLAUDE_QUESTIONS";

/// Dev builds only: presence denies issue filing and recovery before either can start a job.
#[cfg(debug_assertions)]
pub const LIVE_NO_FILING_ENV: &str = "KUMOCHI_LIVE_NO_FILING";

/// Dev builds only: the brain's one-shot catalog provenance capture, which
/// `cargo xtask live catalog-provenance` runs. A brain built without it exits 10.
pub const CATALOG_PROVENANCE_ARG: &str = "--catalog-provenance";

/// Dev builds only: the bounded image check, which `cargo xtask live image` runs. A brain built
/// without it exits 10.
pub const IMAGE_CHECK_ARG: &str = "--image-check";

/// Dev builds only: the image check's two-request diagnostic, which
/// `cargo xtask live image --diagnostic` runs. A brain built without it exits 10.
pub const IMAGE_DIAGNOSTIC_ARG: &str = "--image-diagnostic";

/// Dev builds only: the screen marks live check, which `cargo xtask live marks` runs. A brain
/// built without it exits 10.
pub const MARKS_CHECK_ARG: &str = "--marks-check";

/// Dev builds only: the drawing live check, which `cargo xtask live draw` runs. A brain built
/// without it exits 10.
pub const DRAW_CHECK_ARG: &str = "--draw-check";

/// Dev builds only: one fetch of the GPU voice's natives archive through the brain's downloader,
/// which `cargo xtask live voice-fetch` runs. A brain built without it exits 10.
pub const VOICE_FETCH_CHECK_ARG: &str = "--voice-fetch-check";

/// The capture's one output file, in its `target\live\<time>` run folder.
pub const CATALOG_PROVENANCE_FILE: &str = "catalog-provenance.json";

/// Dev builds only: the uncovered backlog, in estimated tokens, at which a thread compacts after
/// a run, lowered for the live check. A value that isn't a count keeps the default.
pub const COMPACT_AT_ENV: &str = "KUMOCHI_COMPACT_AT";

#[cfg(test)]
mod identity_tests;

#[cfg(test)]
mod tests {
    use super::{
        BRAIN_LOG, CREDENTIAL_GENERATION_SEGMENT, CREDENTIAL_SERVICE, EDITION, GATE_EDITION,
        GenerationName, KUMOCHI_UPDATE_SOURCE, ProductIdentity, REHEARSAL_UPDATE_KEYS, SCREEN_LOG,
        SHELL_LOG, SPEECH_LOG, UNMADE_UPDATE_HALF, UPDATE_SOURCE, VOICE_LOG, account_targets,
        generation_name, generation_target,
    };

    /// Tests run as Dev, which has no source, so Kumochi's own is read here. A check off HTTPS
    /// or on a host outside the list is refused before it is sent, and the page stays on a
    /// host the copies already use.
    #[test]
    fn kumochis_update_source_is_https_on_its_own_hosts() {
        let source = KUMOCHI_UPDATE_SOURCE;
        for address in [source.answer, source.page] {
            let host = address
                .strip_prefix("https://")
                .and_then(|rest| rest.split('/').next());
            assert!(
                host.is_some_and(|host| source.hosts.contains(&host)),
                "{address}"
            );
        }
    }

    /// A Dev or Gate build with the source would ask Kumochi's real address, tests included.
    #[test]
    fn only_kumochi_itself_has_an_update_source() {
        let kumochi = !cfg!(debug_assertions) && !cfg!(feature = "gate-identity");
        assert_eq!(UPDATE_SOURCE.is_some(), kumochi);
    }

    /// One half twice would leave no spare, and a rehearsal key's secret halves are published.
    /// Only the two SLH-DSA halves that aren't made yet are the same.
    #[test]
    fn kumochi_has_two_update_keys_of_its_own() {
        let [main, spare] = ProductIdentity::RELEASE.update_keys else {
            panic!("a main key and a spare");
        };
        assert_ne!(main.ed25519, spare.ed25519);
        assert!(main.slh_dsa != spare.slh_dsa || main.slh_dsa == UNMADE_UPDATE_HALF);
        for rehearsal in REHEARSAL_UPDATE_KEYS {
            for key in [main, spare] {
                assert_ne!(key.ed25519, rehearsal.ed25519);
                assert_ne!(key.slh_dsa, rehearsal.slh_dsa);
            }
        }
    }

    #[test]
    fn a_generation_name_parses_only_generation_targets_exact_shape() {
        let hex = "0123456789abcdef0123456789abcdef";
        let name = generation_target("svc", "anthropic", hex, 12);
        assert_eq!(
            generation_name("svc", &name),
            Some(GenerationName {
                kind: "anthropic",
                generation: hex,
                index: 12
            })
        );
        assert_eq!(
            generation_name("svc", &generation_target("svc", "host", hex, 0)),
            Some(GenerationName {
                kind: "host",
                generation: hex,
                index: 0
            })
        );
        let upper = "0123456789ABCDEF0123456789abcdef";
        for refused in [
            String::new(),
            format!("svc/gen/anthropic/{hex}"),
            format!("svc/gen/anthropic/{hex}/12/0"),
            format!("svc/gen/anthropic/{hex}/012"),
            format!("svc/gen/anthropic/{hex}/+12"),
            format!("svc/gen/anthropic/{hex}/"),
            format!("svc/gen/anthropic/{upper}/12"),
            format!("svc/gen/anthropic/{}/12", &hex[1..]),
            format!("svc/gen/anthropic/{hex}0/12"),
            format!("svcx/gen/anthropic/{hex}/12"),
            format!("svc/generation/anthropic/{hex}/12"),
            format!("other/gen/anthropic/{hex}/12"),
        ] {
            assert_eq!(generation_name("svc", &refused), None, "{refused}");
        }
    }

    #[test]
    fn only_a_gate_identity_build_logs_the_gate_edition() {
        assert_eq!(EDITION == GATE_EDITION, cfg!(feature = "gate-identity"));
    }

    #[test]
    fn github_registration_matches_the_build_profile() {
        #[cfg(debug_assertions)]
        assert_eq!(super::GITHUB_CLIENT_ID, Some("Iv23liKFSP0RTvDt9XGM"));
        #[cfg(all(not(debug_assertions), feature = "gate-identity"))]
        assert_eq!(super::GITHUB_CLIENT_ID, None);
        #[cfg(all(not(debug_assertions), not(feature = "gate-identity")))]
        assert_eq!(super::GITHUB_CLIENT_ID, Some("Iv23lihFReOQBi8SrkG1"));
    }

    #[test]
    fn generation_names_never_overlap_a_legacy_name() {
        let prefix = format!("{CREDENTIAL_SERVICE}/{CREDENTIAL_GENERATION_SEGMENT}/");
        let legacy: Vec<String> = account_targets(CREDENTIAL_SERVICE).collect();
        assert_eq!(legacy.len(), 262, "every legacy name is counted");
        for name in &legacy {
            assert!(
                !name.starts_with(&prefix),
                "a legacy name is in the generation space"
            );
        }
        let name = generation_target(CREDENTIAL_SERVICE, "chatgpt", &"0".repeat(32), 24);
        assert!(
            name.starts_with(&prefix),
            "generation names use the segment"
        );
        assert!(
            !legacy.contains(&name),
            "a generation name is a legacy name"
        );
    }

    #[test]
    fn log_prefixes_dont_overlap() {
        let logs = [BRAIN_LOG, SCREEN_LOG, SHELL_LOG, SPEECH_LOG, VOICE_LOG];
        for (index, one) in logs.iter().enumerate() {
            for other in &logs[index + 1..] {
                assert!(
                    !one.starts_with(other) && !other.starts_with(one),
                    "{one} and {other} overlap"
                );
            }
        }
    }
}
