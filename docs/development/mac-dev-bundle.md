# macOS bundles

A signed, provisioned bundle is the only way the brain gets its data protection keychain groups
on macOS: an unsigned or ad-hoc Cargo build can't hold them, so its shell opens but starts no
brain, and its brain refuses before it makes or locks a data folder. `cargo xtask
mac-bundle` builds that bundle for the Dev edition by default. It's for development on a Mac
you've provisioned. `--beta` stages the distinct Release edition with a Developer ID Application
certificate and two Release Developer ID profiles. The Release app is Kumochi itself: launching it
opens the real Kumochi data of the macOS login it runs in, and nothing points it at another folder.
The task does not acquire certificates or profiles. The existing beta notarization path still
requires its own notary credentials ([Notarization](#notarization)).
Both carry the [shell](shell-nsh.md), which starts the brain nested in its own bundle. With
`--first-light` it also builds the brain's and the shell's default-off
`first-light` features, which add the offline drawing replay; that flag is refused with
`--beta`. `--key-paste`, only with `--first-light`, also turns on the shell's
`key-paste-acceptance`. The alternative `--key-submission` builds the dormant
[verified-key adapters](accounts.md) in both processes. It enables neither Paste nor key entry.

```text
cargo xtask mac-bundle [--beta
                        | [--first-light [--key-paste | --key-submission]] [--live-budget=<count>]
                        | [--speech-leaf-fixture] [--speech-libraries <dir>]]
                       --identity <sha1> --shell-profile <file> --brain-profile <file> --out <new-dir>
```

For an approved live check, `--live-budget=<count>` is accepted without `--beta` or either speech option. It prints the explicit shell launch argument after staging; it doesn't embed the cap
in the bundle or launch the shell. Pass the printed argument for the approved launch as shown
in [Engines](engines.md).

## How the editions stay apart

Dev and Release are built to be installed and run side by side. Each takes every name it stores
under from its own row in `crates/protocol/src/constants.rs`:

| What | Dev | Release |
|---|---|---|
| Shell and brain bundle ids | `ai.kumochi.dev.shell`, `ai.kumochi.dev.brain` | `ai.kumochi.shell`, `ai.kumochi.brain` |
| Application Support folder, with the store, credentials file, settings, logs and models | `Kumochi Dev` | `Kumochi` |
| Host anchor folder | `Kumochi Dev Host Anchor` | `Kumochi Host Anchor` |
| Locks beside that folder | `Kumochi Dev.instance.lock`, `Kumochi Dev.helpers.lock`, `Kumochi Dev.pictures.lock` | `Kumochi.instance.lock`, `Kumochi.helpers.lock`, `Kumochi.pictures.lock` |
| Shell's lock inside it | `kumochi-dev-shell.lock` | `kumochi-shell.lock` |
| Keychain group the shell and brain share | `ai.kumochi.dev.instance` | `ai.kumochi.instance` |

Account items stay in each brain's own Keychain group, which its bundle id names. The shell and
brain talk over an unnamed socket pair, and sign-in listens on a loopback port the system picks,
so neither edition has a socket name or port to share.

A shell and brain from different editions never connect. Each reads or writes the pair's key only
in its own edition's Keychain group, and the handshake also mixes in the edition, so even the same
key is refused, before any history opens. The refusal comes late: by then the brain has made and
locked its own edition's folder and replaced its own Keychain item. That takes a bundle assembled
and signed by hand, since `mac-bundle` refuses a mixed one.

`AppleIds::admitted` in `constants.rs` is the one rule for which editions may run on the Mac: Dev
and Release, never Gate. The shell's start and its right to own a brain, the brain's start, the
Keychain items and the Input Monitoring grant tile all ask it.

Kumochi's test switches stay out of Release. First light, key paste and the storage test hooks don't compile
in a release build, and the `KUMOCHI_*` test variables and `--live-budget` do nothing or are
refused. The one exception is `--quit-after-ms`, which works as it does on Windows, where the
installer check needs it.

Tests show the separation with both editions' names in one scratch folder. No signed Release build
has run yet, so whether macOS keeps the two signed apps' Keychain groups apart, and how both apps
behave side by side, is unproved. Both start with the same default shortcut, so one press should
reach both until one of them is changed. The menu bar item's tooltip names its edition.

## Dormant speech leaf check

In plain Dev, `--speech-libraries <dir>` stages the pinned pair without selecting a fixture
feature or enabling speech. Omit it to stage no libraries. Like the fixture, the pair excludes
`--beta`, `--first-light`, `--key-paste`, `--key-submission` and `--live-budget`.

`--speech-leaf-fixture` alone selects the brain's default-off `speech-leaf-fixture` feature
in a debug Dev bundle. It excludes `--beta`, `--first-light`, `--key-paste`, `--key-submission` and
`--live-budget`. It does not change provisioning, bundle identity, hardened runtime or the
bare brain's exit-69 check. It is not a distribution mode.

For the **signed package check**, add `--speech-libraries <dir>` to
`--speech-leaf-fixture`. The signed package check has run only on arm64 macOS 26.
Point `<dir>` at the local `lib` directory from the [pinned archive](voice-natives.md#offline-mac-arm64-abi-fixture).
Use a new absolute `--out` on private local APFS, with a physical parent outside synced
folders and no inherited ACL. No other writer may change the inputs or staging tree. The task
creates the output at mode 0700. Discard incomplete output on any failure.

The task signs both libraries, then signs the nested brain with a
[library constraint](https://developer.apple.com/documentation/security/defining-launch-environment-and-library-constraints),
then signs the shell. It checks the signed constraint and both sealed file pins before the
usual bare launch. No download, speech request or library load is part of packaging.
Only the combination of both speech options selects the brain's `speech-leaf-libraries`
feature, which requires the pair. With `--speech-leaf-fixture`, omit
`--speech-libraries` for the original empty control. Only the explicitly run signed
package and model tests load the libraries, on the first valid `Unload` or `Load`.
Run the empty control when you change worker admission or shutdown; it needs no libraries.
Run the signed package check when you change signing, packaging or the library checks.

Before a separately authorized signed check:

1. Pin the reviewed source head and Dev fixture bundle. Export `SIGNED_SPEECH_FIXTURE_BRAIN` as the
   canonical absolute path of its nested `Contents/Helpers/<brain>.app/Contents/MacOS/<brain>`,
   not a copy or the shell. Set `approved_sha256` to the reviewed artifact's lowercase
   executable hash, not one computed from the candidate. Use `codesign --verify --strict --deep`
   on the outer bundle and `codesign --verify --strict` on that nested executable.
   With `codesign --display --verbose=4`, check that its signed identifier, team and
   hardened runtime match the approved Dev fixture receipt. For the package check,
   verify the [library constraint](voice-natives.md#loading-on-each-platform)
   and [both sealed pins](voice-natives.md#signed-mac-speech-package) too.
2. Export `SIGNED_SPEECH_FIXTURE_SCRATCH` as a fresh, empty, dedicated mode-0700 folder under a
   canonical user-owned APFS parent, outside Application Support and file-provider paths. A
   directory directly under root-owned `/tmp` does not qualify. Before creating the lock and
   again when deriving the model root, the fixture refuses Application Support, its ancestors
   and descendants. Privacy checks cannot prove a folder is disposable. Never reuse scratch.

With those checks complete and the run authorized, use the feature matching the package:

```sh
# Empty control
printf '%s  %s\n' "$approved_sha256" "$SIGNED_SPEECH_FIXTURE_BRAIN" | shasum -a 256 -c - &&
cargo test --locked --offline -p kumochi-brain --features speech-leaf-fixture --test entry -- \
  --ignored --exact speech_fixture_signed_nested_brain_round_trip --nocapture

# Signed package
printf '%s  %s\n' "$approved_sha256" "$SIGNED_SPEECH_FIXTURE_BRAIN" | shasum -a 256 -c - &&
cargo test --locked --offline -p kumochi-brain --features speech-leaf-libraries --test entry -- \
  --ignored --exact speech_fixture_signed_nested_brain_round_trip --nocapture
```

The test starts the brain headless with an empty environment in a private process group. It
requires a zero exit and `Unloaded; reaped; start-to-admitted-us=<micros>` before 15 seconds.
The package check also requires the `Loaded; ` prefix. Receipts cannot substitute for
one another. A missing, replaced or damaged library must produce no successful receipt.
On failure it stops the owned group before reaping its leader; cleanup has a further two
seconds. The nested leaf stays in that group, so a stopped leaf is covered by that fallback
even when its own parent watch cannot run.
The interval starts just before the shared supervisor spawns and ends when it returns ready.
It covers admission only, not the later package check. Record the first run before warm
repeats and compare it with the two-second admission deadline. Account for all fixture
children before removing only the scratch directory created for this run. A failed run
or group signal alone is not proof of cleanup; retain scratch until custody is confirmed.
Neither check needs a shell launch, profile, credentials, model, microphone or network.
Same-image exec ordering and lock recovery are separate checks.

### Signed model loop

Use the signed package checks and fresh scratch above. Before this run only, stage the four
`VoicePart::SpeechInput` files under `$SIGNED_SPEECH_FIXTURE_SCRATCH/<Dev data folder>/models/speech-input`.
Use `DATA_DIR` for this build, not a path under Application Support. Verify each size and SHA-256
against `protocol::voice`. Use private 0700 folders and single-link 0400 regular files, all owned
by this user with no ACL. No other writer may change the files or names during the run.

```sh
printf '%s  %s\n' "$approved_sha256" "$SIGNED_SPEECH_FIXTURE_BRAIN" | shasum -a 256 -c - &&
cargo test --locked --offline -p kumochi-brain --features speech-leaf-libraries --test entry -- \
  --ignored --exact speech_fixture_signed_model_round_trip --nocapture
```

The driver adds `--decode` after the scratch path. It requires
`Decoded; Unloaded; reloaded; reaped; start-to-admitted-us=<micros>` and zero exit
within 90 seconds: two 30-second loads, two parallel decode pairs, two 5-second unloads,
two post-unload probes, admission and shutdown. This still times only admission.
The [worker check](voice.md#the-speech-worker) uses synthetic silence and discards the
results. It does not test recognition quality, microphone capture or product activation.

### Manual library-constraint omission check

Run only in an authorized signing session. Use the paired check above first. Keep
the omission variation outside the product: there is no option to weaken signing.

1. Copy the sealed bundle to fresh private staging. Use a private diagnostic build
   of the same helper source. Keep the signed dylibs, their recorded pins, profiles
   and entitlements byte-identical. In the policy omit only sherpa's
   CodeDirectory hash from the helper's library constraint, leaving the team and
   ORT hash. Sign the helper and then the shell with the same identity and runtime.
2. Repeat strict verification, check the embedded constraint (not just the input
   plist) and pin the new signed executable independently. Use the same headless
   launch, one valid `Unload`, a fresh scratch folder and the same deadline.
3. With private test instrumentation, time authentication from parent lookup through
   the last name check, before loading. Require both pins, the first open and API 28
   telemetry-off to pass. Clear `errno` before sherpa's actual load, require `dlopen`
   to return null and sample `EPERM` immediately. Record only the stage and numbers.
   Require no successful reply, exit 70, confirmed reap and a free lock. An earlier
   refusal, a timeout or a failed test alone does not prove enforcement.

## First-light Anthropic API key check

**Use both flags.** Without `--key-paste` you can't add or replace a key. On a fresh
profile that leaves no way to connect Claude: the Mac has no [Claude Code subscription
host](claude-code.md). The flag doesn't control other accounts or checks of an already saved key.

```sh
cargo xtask mac-bundle --first-light --key-paste \
  --identity "$IDENTITY" --shell-profile "$SHELL_PROFILE" \
  --brain-profile "$BRAIN_PROFILE" --out "$NEW_DIR"
```

1. Require a successful build that prints `first-light API-key paste: enabled`. If it says
   `disabled`, rebuild in a new output directory before testing. The line confirms the build
   features, not Keychain access or provider acceptance.
2. Launch that signed Dev bundle. In **Settings → Connections → Anthropic API key**, wait for
   **No key saved**. **Paste and check key** replaces any saved key *before* the provider
   checks it. Only the person doing the check should paste a workspace-scoped key. **Key saved**
   can appear while checking; wait for **Anthropic accepted the key**.
   The [Keychain adapter](accounts.md#anthropic-api-key)
   requests no UI: stop on a runtime Keychain prompt. A build-time signing prompt is separate.
3. Quit and relaunch the same bundle and profile. Verify the key is accepted without pasting
   again. To check inference, select an Anthropic model and send one approved typed turn.
4. Choose **Remove key… → Remove key**. Confirm **No key saved** now and after a second
   relaunch. This disconnects the key locally, not at the provider.

## How the bundle is built

```mermaid
flowchart LR
  P[two profiles: Dev development, or Release Developer ID with --beta] --> C{checked}
  C --> B[build shell and brain: bundle profile for Dev, release profile for beta]
  B --> S[stage the bundle]
  S -->|Dev| SP[stage, sign and check the dormant picture helper] --> SB[sign the brain helper]
  S -->|beta| SB
  SB --> SS[sign the shell app]
  SS --> V[verify signatures]
  V --> K[K-8 checks on the shell and brain]
  K --> L[launch the brain once: exit 69]
  L --> N{--beta with the kumochi-notary profile?}
  N -- yes --> NS[notarize, staple, validate]
  N -- no --> D[done; a beta says notarization is dormant]
```

- **Inputs.** `--identity` is the 40-digit SHA-1 of a certificate whose private key is on this
  Mac: Apple Development without `--beta`, Developer ID Application with it; no name matching, so codesign can't pick a different one. Each
  profile is read once, and those bytes are both checked and embedded. It must be a current macOS
  profile from one team, authorize that certificate, name exactly the role's App ID from
  `constants::AppleIds::{DEV, RELEASE}` under the profile's own App ID prefix, and allow the role's own
  group and the shared instance group under that prefix. The prefix is read from the profile's
  `ApplicationIdentifierPrefix`, never assumed to be the team: they usually match, but an older
  App ID can have its own. Both profiles must share the team and the prefix. Without `--beta`
  a profile must be a development one, listing at least one device in `ProvisionedDevices`;
  with it, a Developer ID one, with `ProvisionsAllDevices` true and no device list. Which of
  these top-level keys are present comes from one successful parse of the profile; a present
  key that can't be read as its type refuses the profile, so a failed read never counts as an
  absent key. The
  expiry is checked again after the build, just before signing. `--out` must not exist yet.
  These checks read the profile's decoded contents without verifying Apple's signature on it, so
  they catch a wrong or stale profile early but aren't the authority: the system is, when it
  launches each app.
- **The build.** Default: `cargo build --profile bundle`. The workspace's `bundle` profile inherits
  `dev` and pins debug assertions on, so the bundle is the Dev edition under the Dev names
  whatever `dev` itself sets, and it carries the `[profile.dev.package]` overrides. It differs
  in `opt-level = 3`, line-table debug info and no incremental cache. A plain dev build ran the shell's frame work unoptimized
  (OSC-1794): on a 120 Hz MacBook Pro display the largest gap between frames while the peek
  opened was 66 ms and while the panel opened 36 ms, against 28 ms and 19 ms optimized. A cold
  build took about 5 minutes there at four jobs, inside the task's 30-minute limit, and its
  artifacts go to `target/bundle`, beside a dev build's rather than over it. `--beta` uses
  `cargo build --profile release`. The task selects a protocol feature for the expected edition;
  protocol compares it with its compiled `ProductIdentity::ACTIVE`, including any per-package
  overrides, and refuses mismatches before staging. Cargo must also report the expected
  debug assertions setting for every bundled executable.
- **Beta symbols.** After signature verification and before notarization, the task
  keeps the signed executables and matching dSYMs in a new private sibling of
  `--out`, with `.symbols` added to its name. It also checks the signed programs
  and license documents for [local source paths](release.md#source-paths-in-shipped-files).
  Keep the symbols on the release machine;
  only the app goes to the notary. See [Private symbols](release.md#private-symbols).
- **Layout.** `Kumochi Dev.app/Contents/MacOS/kumochi` for Dev, `Kumochi.app/Contents/MacOS/kumochi`
  for Release, with the brain nested at
  `Contents/Helpers/kumochid.app` as a background-only app (`LSBackgroundOnly`). The
  shell's executable is `kumochi-shell-nsh`'s `kumochi-nsh`, carried under the name
  `kumochi`, and its `Info.plist` sets `LSUIElement`. Dev launches as a menu bar app,
  then [joins the Dock](shell-nsh.md#the-mac) only while a normal window is open. Each of these two apps embeds
  its own profile at `Contents/embedded.provisionprofile`. The shell carries the app icon at
  `Contents/Resources/AppIcon.icns`, named by `CFBundleIconFile`, next to
  the license files in `constants::DOCUMENTS`, which the About page opens. The
  background-only brain carries none of these resources. The task writes the `.icns` itself
  from `assets/icon/app-{16,32,64,128,256}.png`, as PNG
  entries in the slots `iconutil` names 16, 32, 128 and 256 pt at 1x and 16, 32 and 128 pt at 2x,
  and refuses a source that isn't exactly its slot's size. Shortcut: the sources stop at 256 px,
  so 256 pt at 2x and 512 pt are left for macOS to scale up. The shell's `Info.plist` carries
  `NSMicrophoneUsageDescription`, the text macOS shows when Kumochi first asks for microphone
  access: `mac-microphone-usage` from `locales/en/shell.ftl`, which must stay one plain line.
- **Version.** All `Info.plist`s carry the crate version as `CFBundleShortVersionString` and the
  build's Unix time in seconds as `CFBundleVersion`. Copies of each edition share that edition's
  identifier, and LaunchServices opens the highest `CFBundleVersion` registered for it, so the
  newest build wins over older copies of that edition left in other folders. Before this, every copy carried the same
  version and LaunchServices could open a stale one (OSC-1741). A build time is used rather than
  a git count, because two builds of one commit must still differ.
- **Signing.** After the [Dev-only picture helper](#picture-helper-container), the task signs the brain, then the shell, each with hardened runtime, no
  timestamp (a beta being notarized gets Apple's secure timestamp), and exactly three entitlements: its App ID, its team, and two keychain groups (its
  App ID and the instance group). The App ID and both groups start with the profile's prefix; the
  team entitlement is the bare team. The shell, which will capture the microphone, also gets the
  hardened runtime's `com.apple.security.device.audio-input`; it needs no profile grant.
- **K-8 checks.** After signing, the shell and brain are each checked as they will ship, reading back their own
  signature and the profile embedded in it rather than what the task asked for. `codesign -d
  --entitlements` must show no `com.apple.security.get-task-allow`, with any value, so no
  debugger can take the task port. `codesign -dvvv` must describe a thin, single-architecture
  Mach-O with exactly one code directory and one hash choice, carrying the hardened-runtime
  flag. A universal app, or a slice signed with alternate digests, is refused, because the
  display shows only one of its slices or directories. The embedded profile must
  grant exactly the role's App ID and the team, so another role's profile can't stand in. The
  signed bundle identifier must match the role's edition and the signed App ID, team and keychain
  groups must be exactly that profile's prefixed App ID, team
  and granted groups, plus the audio-input exception on the shell only, and nothing else may be
  signed in. These run in both modes,
  so a Dev bundle is held to the same rule.
- **Launch check.** A bare launch is detached, which no Mac build supports, so the signed brain
  is run once with no arguments and must exit 69 within 10 s in every packaging mode;
  it's killed and reaped if it doesn't. The system
  kills a binary whose signature or entitlements its profile doesn't authorize before `main`, so a
  69 shows the brain's were accepted. The shell isn't launched, so its signature is only checked
  statically.
- **First-light mode.** `--first-light` changes only the build: `cargo build` gets
  `--features kumochi-brain/first-light,kumochi-shell-nsh/first-light`, and the profiles,
  signing, K-8 checks and launch check are the Dev mode's. It adds the debug-only drawing replay
  and the draw timing flag, never in a beta. `--key-paste` adds
  `kumochi-shell-nsh/key-paste-acceptance` to that list and changes nothing else; it is refused
  without `--first-light` or when given twice. First-light success output says whether API-key
  Paste was enabled by the selected build features; it doesn't check Paste.
  Instead of `--key-paste`, `--key-submission` adds `key-submission-acceptance`
  to the brain and NativeShell, which forwards it to shell-core. It requires
  `--first-light` and prints `first-light API-key submission adapters: built, entry disabled`.
  This is a debug acceptance build: use made-up keys only.
- **Identity matrix.** Apple Development signing uses `ai.kumochi.dev.shell` and
  `ai.kumochi.dev.brain`, with the `ai.kumochi.dev.instance` shared Keychain group suffix.
  `--beta` uses Developer ID Application signing for `ai.kumochi.shell` and `ai.kumochi.brain`,
  with the `ai.kumochi.instance` suffix. The role's own Keychain group uses its own App ID.
  Mixed editions and profiles for the wrong role are refused. The app group suffixes
  `ai.kumochi.dev.shared` and `ai.kumochi.shared` are only reserved under the signing team;
  neither bundle is granted an app group entitlement in this cut.
- **Nothing identifying is printed or committed.** The team, identity and profile values stay in
  the output folder. Messages name only the option or the role, never a path or an argument's
  value. The stderr of codesign and the other tools, and Cargo's build output, which can name them
  or local paths, are withheld; a failed build says which `cargo build` shows why.
- **The first signed use** of the key may ask for the login keychain password. Only the Mac's
  owner answers that. Each codesign call gets 2 minutes, and `cargo metadata`, `security`,
  `plutil`, `base64` and `shasum` 30 s each, in their own process group. At the deadline the
  whole group is stopped once and the task fails, so a prompt nobody answers doesn't hang it, and
  a pipe a helper outside the group keeps open fails it 2 s later. The Cargo build gets 30
  minutes the same way, so a hung build fails the task; only `date` isn't bounded.

## Picture helper container

Only Dev builds the [dormant picture helper](processes.md#the-dormant-mac-picture-helper)
(`kumochi-brain/picture-helper`). It stages `Contents/Helpers/kumochi-picture.app` beside the
brain, background-only and without a provisioning profile. It signs with the supplied Dev
identity and checks the signed identifier, single code directory and hardened runtime. The
only entitlement is App Sandbox, never the brain's Keychain grants or sandbox inheritance.
Neither packaging nor the shell launches it. Once launched, its `AppleIds::picture` names a separate, writable
`~/Library/Containers/<identifier>` even if the worker writes no files itself.

Removal (OSC-2037) must wait for exclusive use and remove only this edition's verified
container, without following links, even if the person keeps chats. If macOS refuses
access or a worker is still alive, report removal as incomplete.

## Notarization

Only `--beta` notarizes, and only on a Mac whose login keychain holds notarytool's keychain
profile `kumochi-notary` (the product's `constants::ProductIdentity::RELEASE` prefix and
`-notary`: the credentials are the team's, not an edition's). The task never reads the notary
credentials: nothing comes from a file, the environment or the command line, and the only thing
it passes notarytool is the profile's name. The Mac's owner adds the profile once, typing the
app-specific password into notarytool's own prompt:

```sh
xcrun notarytool store-credentials kumochi-notary --apple-id <apple-id> --team-id <team>
```

```mermaid
flowchart LR
  H[notarytool history with the profile] -->|exit 69, no keychain item| D[dormant: sign with no timestamp, say so at the end]
  H -->|succeeds| T[sign with a secure timestamp]
  H -->|anything else| F[fail before the build]
  T --> Z[ditto zip] --> S[notarytool submit --wait] --> A{Accepted?}
  A -- yes --> ST[stapler staple, stapler validate]
  A -- no --> R[fail, naming the submission id]
```

- **Before the build** the task runs `xcrun notarytool history --keychain-profile kumochi-notary
  --output-format json`. Without the profile, notarytool exits 69 and reports no keychain item
  before it contacts Apple; the step is then dormant, the beta is signed offline exactly as
  before, and the task succeeds with a closing line that says the bundle isn't notarized and names
  the command that sets it up. Gatekeeper refuses that beta once it's downloaded to another Mac.
  Any other failure, such as credentials Apple refuses or a locked keychain, fails the task before
  the build, so a broken profile is never taken for a missing one. With the profile, this call
  contacts Apple.
- **Signing** a beta that will be notarized uses `--timestamp`, a call to Apple's timestamp
  service, because notarization requires a secure timestamp. Dev bundles, `--first-light`
  included, keep `--timestamp=none` and every other codesign argument, so their designated
  requirement (the bundle identifier and the signing certificate chain) and the TCC grants and
  keychain items that match it are unchanged; the icon only adds a sealed resource.
- **After the launch check** the shell app, with the brain nested in it, is zipped with `ditto`
  (bounded at five minutes) into the output folder and submitted with `xcrun notarytool submit
  --keychain-profile kumochi-notary --wait --output-format json`, bounded at one hour. The zip
  is removed whatever the verdict. It must be `Accepted` from a notarytool that exited 0;
  otherwise the task fails with the `notarytool log` command that shows why, naming the
  submission id when notarytool gave one. The log can quote paths, so the task doesn't fetch it.
  Then `xcrun stapler staple` attaches the ticket and `xcrun stapler validate` checks it, so the
  app opens on another Mac without a network check.
