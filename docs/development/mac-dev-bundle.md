# macOS Dev bundle

A signed, provisioned bundle is the only way the brain gets its data protection keychain groups
on macOS: an unsigned or ad-hoc Cargo build can't hold them, so it stays refused. `cargo xtask
mac-bundle` builds that bundle for the Dev edition. It's for development on a Mac you've
provisioned. With `--beta` it signs the same Dev edition with a Developer ID identity and
Developer ID profiles instead, for beta artifacts; notarization is separate and not done yet.
It carries the GPUI shell unless `--shell nsh` asks for the NativeShell shell
([shell-nsh.md](shell-nsh.md)). With `--first-light` it builds the Dev bundle with the brain's and
the NativeShell shell's default-off `first-light` features; that flag is for first light only,
needs `--shell nsh`, and is refused with `--beta`. `--key-paste`, only with `--first-light`, also
turns on the NativeShell shell's `key-paste-acceptance`.

```text
cargo xtask mac-bundle [--beta | --first-light [--key-paste]] [--shell nsh] --identity <sha1> --shell-profile <file> --brain-profile <file> --out <new-dir>
```

## First-light Anthropic API key check

**Use all three flags.** Without `--key-paste` you can't add or replace a key. On a fresh
profile that leaves no way to connect Claude: first light has no [Claude Code subscription
host](claude-code.md). The flag doesn't control other accounts or checks of an already saved key.

```sh
cargo xtask mac-bundle --shell nsh --first-light --key-paste \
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
   again. To check inference, select an Anthropic model and send one approved typed turn
   (first light allows one model request per launch).
4. Choose **Remove key… → Remove key**. Confirm **No key saved** now and after a second
   relaunch. This disconnects the key locally, not at the provider.

## How the bundle is built

```mermaid
flowchart LR
  P[two profiles: development, or Developer ID with --beta] --> C{checked}
  C --> B[cargo build: Dev shell, GPUI or NativeShell, and brain; both first-light features with --first-light]
  B --> S[stage the bundle]
  S --> SB[sign the brain helper] --> SS[sign the shell app]
  SS --> V[verify signatures]
  V --> K[K-8 checks on each signed app]
  K --> L[launch the brain once: exit 69]
```

- **Inputs.** `--identity` is the 40-digit SHA-1 of a certificate whose private key is on this
  Mac: Apple Development without `--beta`, Developer ID Application with it; no name matching, so codesign can't pick a different one. Each
  profile is read once, and those bytes are both checked and embedded. It must be a current macOS
  profile from one team, authorize that certificate, name exactly the role's App ID from
  `constants::AppleIds::DEV` under the profile's own App ID prefix, and allow the role's own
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
- **Layout.** `Kumochi Dev.app/Contents/MacOS/kumochi`, with the brain nested at
  `Contents/Helpers/kumochid.app` as a background-only app (`LSBackgroundOnly`). With
  `--shell nsh` the shell's executable is `kumochi-shell-nsh`'s `kumochi-nsh`, carried under the
  same name `kumochi`, and its `Info.plist` sets `LSUIElement`: it launches as a menu bar app,
  then [joins the Dock](shell-nsh.md#the-mac-first-light) only while a normal window is open. Each app embeds
  its own profile at `Contents/embedded.provisionprofile`. The shell's `Info.plist` carries
  `NSMicrophoneUsageDescription`, the text macOS shows when Kumochi first asks for microphone
  access: `mac-microphone-usage` from `locales/en/shell.ftl`, which must stay one plain line.
- **Signing.** The brain helper is signed first, then the shell, each with hardened runtime, no
  timestamp, and exactly three entitlements: its App ID, its team, and two keychain groups (its
  App ID and the instance group). The App ID and both groups start with the profile's prefix; the
  team entitlement is the bare team. The shell, which will capture the microphone, also gets the
  hardened runtime's `com.apple.security.device.audio-input`; it needs no profile grant.
- **K-8 checks.** After signing, each app is checked as it will ship, reading back its own
  signature and the profile embedded in it rather than what the task asked for. `codesign -d
  --entitlements` must show no `com.apple.security.get-task-allow`, with any value, so no
  debugger can take the task port. `codesign -dvvv` must describe a thin, single-architecture
  Mach-O with exactly one code directory and one hash choice, carrying the hardened-runtime
  flag. A universal app, or a slice signed with alternate digests, is refused, because the
  display shows only one of its slices or directories. The embedded profile must
  grant exactly the role's App ID and the team, so another role's profile can't stand in. The
  signed App ID, team and keychain groups must be exactly that profile's prefixed App ID, team
  and granted groups, plus the audio-input exception on the shell only, and nothing else may be
  signed in. These run in both modes,
  so a Dev bundle is held to the same rule.
- **Launch check.** A bare launch is detached, which no Mac build supports, so the signed brain
  is run once with no arguments and must exit 69 within 10 s, with or without `--first-light`
  (first light admits only the parent-bound entry); it's killed and reaped if it doesn't. The system
  kills a binary whose signature or entitlements its profile doesn't authorize before `main`, so a
  69 shows the brain's were accepted. The shell isn't launched, so its signature is only checked
  statically.
- **First-light mode.** `--first-light` changes only the build: `cargo build` gets
  `--features kumochi-brain/first-light,kumochi-shell-nsh/first-light`, and the profiles,
  signing, K-8 checks and launch check are the Dev mode's. It's for first light only, never a
  beta, and only with `--shell nsh`: the GPUI shell has no first-light link. Without the feature,
  the NativeShell shell exits 69 on the Mac. `--key-paste` adds
  `kumochi-shell-nsh/key-paste-acceptance` to that list and changes nothing else; it is refused
  without `--first-light` or when given twice. First-light success output says whether API-key
  Paste was enabled by the selected build features; it doesn't check Paste.
- **Beta mode.** `--beta` changes only the identity and profile kind: `--identity` is a
  Developer ID Application certificate's hash, and each profile a macOS Developer ID profile
  for the same Dev App IDs. The bundle, entitlements and K-8 checks are the same. Shortcut:
  there's no secure timestamp (`--timestamp=none`, so signing makes no network call) and no
  notarization, so Gatekeeper refuses the app once it's downloaded to another Mac. Add both before
  the beta goes to anyone else.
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
