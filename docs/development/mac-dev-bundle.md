# macOS bundles

A signed, provisioned bundle is the only way the brain gets its data protection keychain groups
on macOS: an unsigned or ad-hoc Cargo build can't hold them, so its shell opens but starts no
brain, and its brain refuses before it makes or locks a data folder. `cargo xtask
mac-bundle` builds that bundle for the Dev edition by default. It's for development on a Mac
you've provisioned. `--beta` stages the distinct Release edition with a Developer ID Application
certificate and two Release Developer ID profiles. The Release app is Kumochi itself: launching it
opens the real Kumochi data of the macOS login it runs in, and nothing points it at another folder.
The task does not acquire certificates or profiles. A beta also requires a working
[notary profile](#notarization) before the build starts.
Both carry the [shell](shell-nsh.md), which starts the nested brain and, on demand,
the [picture helper](#picture-helper-container). With
`--first-light` it also builds the brain's and the shell's default-off
`first-light` features, which add the offline drawing replay; that flag is refused with
`--beta`. Dev and Release both use [verified key entry](accounts.md).

```text
cargo xtask mac-bundle --prepare-beta <new-dir>
cargo xtask mac-bundle [--beta --speech-libraries <dir> [--built <dir>]
                        | [--first-light] [--live-budget=<count>]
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
| Picture helper bundle id and container | `ai.kumochi.dev.picture` | `ai.kumochi.picture` |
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
Keychain items and the Input Monitoring grant tile all ask it. `ProductIdentity::mac_speech` beside
it is the one rule for which Mac builds may run the speech workers: on arm64, a debug build of Dev
and Release's bundle, and a bundle of either only when made with
[`--speech-libraries`](#speech-libraries-and-the-speech-leaf-check). An ordinary optimized build
and Gate run none.
The brain's start and the shell's Voice page both ask it, and each leaves out its own first-light
and fixture builds.

Kumochi's test switches stay out of Release. First light and the storage test hooks don't compile
in a release build, and the `KUMOCHI_*` test variables and `--live-budget` do nothing or are
refused. The one exception is `--quit-after-ms`, which works as it does on Windows, where the
installer check needs it.

Tests show the separation with both editions' names in one scratch folder. No signed Release build
has run yet, so whether macOS keeps the two signed apps' Keychain groups apart, and how both apps
behave side by side, is unproved. Both start with the same default shortcut, so one press should
reach both until one of them is changed. The menu bar item's tooltip names its edition.

## Speech libraries and the speech leaf check

In plain Dev, `--speech-libraries <dir>` stages the pinned pair and builds the shell and the brain
with `kumochi-protocol/mac-speech-libraries`, which tells them the pair is there. Speech input and
the voice for Spanish, French and Portuguese need it: a bundle made without it starts neither, and
Settings says speech input isn't available in this build. Neither the pair nor the fixture
can be combined with `--first-light` or `--live-budget`.

`--beta` requires `--speech-libraries <dir>`: Release hears, and speaks the other languages,
only as a bundle made with the pair. `MAC_BETA_SPEECH` in `xtask/src/notices.rs` is on and
selects both that required input and the notice graph, so omitting the pair is an error.
The compiled arm64 beta also refuses a mismatch between its speech feature and its worker
admission, and a packaging test compiles the beta with the pair and expects success exactly
while the switch is on. Beta signing requires a secure timestamp on both libraries; Dev signs
offline. Packaging reports the signed libraries separately from the core, and
counts every file in the stapled app, including the nested helpers.

`--speech-leaf-fixture` alone selects the brain's default-off `speech-leaf-fixture` feature
in a debug Dev bundle. It excludes `--beta`, `--first-light` and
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
`--speech-libraries` for the original empty control. In a fixture build, only the explicitly run
signed package and model tests load the libraries, on the first valid `Unload` or `Load`. An
ordinary Dev bundle or a beta made with the pair loads them when speech input or the other
languages' voice first loads.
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

## Anthropic API key check

Use a fresh test profile. The [Claude Code subscription host](claude-code.md) stays off on Mac.

```sh
cargo xtask mac-bundle \
  --identity "$IDENTITY" --shell-profile "$SHELL_PROFILE" \
  --brain-profile "$BRAIN_PROFILE" --out "$NEW_DIR"
```

1. Launch the signed Dev bundle. In Welcome or **Settings → Connections → Anthropic API key**,
   try a deliberately invalid short string. Enter should empty the field and explain the
   refusal without a provider request. The field keeps focus unless you move it.
2. Only for an approved live check, the person doing the check enters their own
   workspace-scoped key. Submit checks it before saving. Wait for **Verified**; a
   refusal must leave any old key unchanged. Relaunching causes a separate provider check.
   The [Keychain adapter](accounts.md#anthropic-api-key)
   requests no UI: stop on a runtime Keychain prompt. A build-time signing prompt is separate.
3. In Settings choose **Disconnect** and confirm. This removes the saved key locally,
   not at the provider.

## How the bundle is built

```mermaid
flowchart LR
  P[two profiles: Dev development, or Release Developer ID with --beta] --> C{checked}
  C --> B[build all three programs: bundle profile for Dev, release profile for beta, or take them from --built]
  B --> S[stage the bundle]
  S --> SP[sign the picture helper] --> SB[sign the brain helper]
  SB --> SS[sign the shell app]
  SS --> V[verify all three signatures and the picture sandbox]
  V --> K[K-8 checks on the shell and brain]
  K --> L[launch the brain once: exit 69]
  L --> N{--beta?}
  N -- yes --> NS[notarize, staple and validate the app]
  NS --> Z[make the update zip and disk image]
  Z --> I[sign, verify, notarize, staple and validate the image]
  N -- no --> D[Dev bundle ready]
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
  build took about 5 minutes there at four jobs, and its
  artifacts go to `target/bundle`, beside a dev build's rather than over it. `--beta` uses
  `cargo build --profile release`. The task selects a protocol feature for the expected edition;
  protocol compares it with its compiled `ProductIdentity::ACTIVE`, including any per-package
  overrides, and refuses mismatches before staging. Cargo must also report the expected
  debug assertions setting for every bundled executable.
- **Beta symbols.** After signature verification and before notarization, the task
  keeps the signed executables and matching dSYMs in a new private sibling of
  `--out`, with `.symbols` added to its name. It also checks the signed programs
  and license documents for [local source paths](release.md#source-paths-in-shipped-files).
  All three programs must be arm64. Together with the documents they must total less
  than 50,000,000 bytes, excluding speech libraries. Keep local symbols private;
  only the [matching hosted archive](release.md#private-symbols) may accompany a release.
- **Layout.** `Kumochi Dev.app/Contents/MacOS/kumochi` for Dev, `Kumochi.app/Contents/MacOS/kumochi`
  for Release, with the brain nested at
  `Contents/Helpers/kumochid.app` as a background-only app (`LSBackgroundOnly`). The
  shell's executable is `kumochi-shell-nsh`'s `kumochi-nsh`, carried under the name
  `kumochi`, and its `Info.plist` sets `LSUIElement`. Dev launches as a menu bar app,
  then [joins the Dock](shell-lifecycle.md#the-mac) only while a normal window is open. Each of these two apps embeds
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
  The Desktop, Documents and Downloads folder usage descriptions share `mac-folder-usage`,
  with the shell edition’s display name filled in at packaging. `en.lproj` and `es.lproj`
  carry these texts in each language as `InfoPlist.strings`; any other language gets the
  `Info.plist`'s English.
- **Version.** Every app, including each nested helper, declares `LSMinimumSystemVersion`
  `14.0` in its `Info.plist`. This sets the launch requirement, not the Mach-O deployment target.
  All three bundles set `NSHumanReadableCopyright` from `constants::COPYRIGHT`.
  Every `CFBundleShortVersionString` has [Apple's three numeric parts](https://developer.apple.com/documentation/bundleresources/information-property-list/cfbundleshortversionstring):
  `1.0.0` for `1.0.0-beta.1`. About and updates keep the full version, including the beta number.
  `CFBundleVersion` is the Unix time of packaging in seconds. Copies of each edition share that edition's
  identifier, and LaunchServices opens the highest `CFBundleVersion` registered for it, so the
  newest build wins over older copies of that edition left in other folders. Before this, every copy carried the same
  version and LaunchServices could open a stale one (OSC-1741). A time is used rather than
  a git count, because two bundles of one commit must still differ.
- **Signing.** After the [picture helper](#picture-helper-container), the task signs the brain, then the shell, each with hardened runtime, no
  timestamp for Dev or Apple's secure timestamp for beta, and exactly three entitlements: its App ID, its team, and two keychain groups (its
  App ID and the instance group). The App ID and both groups start with the profile's prefix; the
  team entitlement is the bare team. The shell, which will capture the microphone, also gets the
  hardened runtime's `com.apple.security.device.audio-input`; it needs no profile grant.
  After the deep verification of the sealed bundle, each app must separately satisfy
  `kumochi_process::AppleSigner`'s requirement for its certificate class, team and
  identifier and match the supplied leaf certificate.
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
  and the draw timing flag, never in a beta. `--key-paste` adds the legacy stage writer
  to `--first-light` only. It doesn't change NativeShell's key entry.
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
  a pipe a helper outside the group keeps open fails it 2 s later. Each Cargo build gets 90
  minutes the same way, so a hung build fails the task; only `date` isn't bounded.

## Building first, signing later

`--beta` builds and signs in one command. The [release workflow](release.md#stage-a-signed-draft)
splits it, so that the app compiles where there are no signing credentials and a signing
failure doesn't compile it again:

1. `cargo xtask mac-bundle --prepare-beta <new-dir>` requires Release speech and both public
   update keys, compiles the beta and checks the programs for
   [local source paths](release.md#source-paths-in-shipped-files). It saves the three unsigned
   programs, their matching dSYMs and `index.txt`, written last, which names the version and
   commit. It doesn't package or launch anything.
2. `cargo xtask mac-bundle --beta --built <dir>`, with the other `--beta` options, signs those
   programs instead of compiling. It refuses a folder without a finished index or from another
   commit. Every check after the build is the same, including the match between the signed
   programs and their symbols.

`--built` trusts the folder: the index names a commit, and can't show uncommitted changes or a
program replaced later. Give it only a folder you built, or one whose hash came separately, as
in the workflow.

## Picture helper container

Both modes build the [picture helper](processes.md#the-mac-picture-helper)
(`kumochi-brain/picture-helper`). They stage `Contents/Helpers/kumochi-picture.app` beside the
brain, background-only and without a provisioning profile. It uses the same signing identity
and timestamp policy as the shell. Its single code directory must have only the hardened
runtime flag. Its only entitlement is App Sandbox, never the brain's Keychain grants or
sandbox inheritance. Packaging refuses a missing or mis-signed helper without running it.
When the shell starts it, `AppleIds::picture` names a separate, writable
`~/Library/Containers/<identifier>` even if the worker writes no files itself.

Neither Disconnect nor Delete everything removes the [container](../user/README.md#remove-kumochi-from-a-mac).
The helper reads and writes pictures over pipes, not files. Any future cleanup must wait for
exclusive use and remove only this edition's verified container, without following links.

## Notarization

`--beta` always notarizes. It requires notarytool's keychain
profile `kumochi-notary` (the product's `constants::ProductIdentity::RELEASE` prefix and
`-notary`: the credentials are the team's, not an edition's). The task never reads the notary
credentials. It passes notarytool the profile
name and `--keychain` with the temporary keychain path from `KUMOCHI_NOTARY_KEYCHAIN`.
Leave it unset locally. The Mac's owner adds the profile once, typing the
app-specific password into notarytool's own prompt:

```sh
xcrun notarytool store-credentials kumochi-notary --apple-id <apple-id> --team-id <team>
```

```mermaid
flowchart LR
  H[notarytool history with the profile] -->|succeeds| T[sign with a secure timestamp]
  H -->|missing or unusable profile| F[fail before the build]
  T --> Z[ditto zip] --> S[notarytool submit --wait] --> A{Accepted?}
  A -- yes --> ST[stapler staple, stapler validate]
  A -- no --> R[fail, naming the submission id]
```

- **Before the build** the task runs `xcrun notarytool history --keychain-profile kumochi-notary
  --output-format json`. If the profile is missing, the task stops and names the command to
  create it. With the profile, this call contacts Apple. Any failure stops the task before
  it creates the private output folder. If a later step fails, follow the
  [disk image cleanup steps](mac-disk-image.md#after-a-failure) before discarding incomplete output.
- **Signing** a beta uses `--timestamp`, a call to Apple's timestamp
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
- **Downloads.** Only after stapling, `ditto -c -k --keepParent` creates a fresh update zip.
  `ditto -x -k` restores one `Kumochi.app`, including its ticket, links and executable bits.
  The same app goes into the [disk image](mac-disk-image.md#signing-and-notarizing-the-image).
  The task renames `package.work` to `package` under `--out` only after the image's own ticket
  validates. Use just `package/Kumochi-arm64.dmg` for installation and `package/Kumochi-arm64.zip`
  for updates. Hash the zip as it is, without repacking. Nothing is published by the task.
