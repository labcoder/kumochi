# Release builds and notices

Build release binaries with the exact stable Rust version in `rust-toolchain.toml`.
The workspace `rust-version` is the minimum supported compiler, not the release
build pin. Validate a pin change with the normal CI checks and a locked Windows
release build of the shell and brain.

## Rehearse a Windows release

1. Use a clean checkout with the [Windows installer prerequisites](#windows-installer).
   Fetch the release tags and main first (`git fetch origin --tags main`). The task checks
   local Git data, not GitHub. `HEAD` must be on `origin/main`; the workspace version must
   be higher than every `v<version>` tag by SemVer precedence, including betas.
2. Run `cargo xtask release --dry-run target/rehearsal` with a new directory under `target`
   or outside the checkout. Its parent must exist. Avoid `=` in the path: it separates
   fields in the update task. An untracked output in the source tree fails the final
   clean-tree check. On failure discard the incomplete output and retry with a new name.
3. The task checks notice freshness, runs `package-windows` once into `package`, then
   makes and checks `rehearsal.answer` against that exact Setup. From the output directory
   run `sha256sum -c SHA256SUMS` in Git Bash. Only Setup and the checksum list are for a
   tester. Keep `package.symbols` private. The [Gate answer](updates.md) has a public test
   key and unusable addresses; it is never an update for an installed release.

Setup is **unsigned**. The task does not install, launch, tag or publish anything.
It does not replace the disposable Windows installer check, a [linked-file notice
audit](#source-package-notices), or a clean-machine check of Windows warnings and blocks.

## Unsigned Windows build on GitHub

The repository owner can select **Actions → Release → Run workflow → Unsigned** on `main`.
The owner must also be the one who starts a rerun. Other requests stop before a build.
It runs the rehearsal above and the existing Windows installer check on the same Setup.
After all checks pass, it verifies the checksum again and uploads `package/Kumochi-Setup.exe`
and `SHA256SUMS` as `Windows-x64-unsigned-<commit>` for seven days. Anyone signed in to GitHub
can download it. Extract the artifact and run `sha256sum -c SHA256SUMS` from its root.

The run also compiles the Mac app exactly as Signed does, so a broken Mac release build shows
before signing. It uploads no Mac files: unsigned, the brain can't start.

The Unsigned choice has read-only repository access, uses no signing secrets and makes no release
or tag. Both Release and **Windows installer (manual)** (`windows-installer-manual.yml`)
upload the installer check's test pictures separately. The manual check uploads
nothing else.

## Stage a signed draft

Run **CI** and **macOS** on the candidate `main` commit first. Choose **Signed**
with public notes and no surrounding whitespace. Use `x.y.z` or `x.y.z-beta.n`
in `Cargo.toml`. The request checks `release-signing` protection and refuses any
signing secret visible outside the environment. This choice never publishes a
release, tag or update.

From starting Signed until Release finishes, **do not merge changes to
`.github/workflows`**. [GitHub checks workflow files against the default branch](https://docs.github.com/en/rest/releases/releases#update-a-release)
even when the draft's target stays the same. The job token cannot write workflows.
If they differ, restore those files on main to the draft commit's versions or
delete the draft and start Signed again. Never retarget the draft.
Do not edit the title, notes or prerelease mark until Release finishes, even after publication.

For multiline notes: `jq -n --rawfile n notes.txt '{action:"Signed",notes:($n|gsub("^\\s+|\\s+$";""))}' | gh workflow run release.yml --ref main --json`.

```mermaid
flowchart LR
  R[check the request] --> W[build and test Windows]
  R --> M[compile the Mac app]
  W --> D[stage Windows in the draft]
  D --> S[approval, then sign and stage the Mac app]
  M -- unsigned tar, its hash apart --> S
  S --> V[verify and attest]
```

Windows and the Mac app build side by side, read-only and without secrets.

- **Windows** builds the speech kit without the shared cache, hashes Setup and matching
  symbols before testing, then hands off only these unsigned files as a one-day public
  artifact, separate from the test pictures. A Linux job with no checkout compares them with
  both build hashes before staging them in this run's draft.
- **Mac** checks the notices, requires Release speech and both public update keys, and compiles.
  It hands off one tar of the [unsigned programs and their symbols](mac-dev-bundle.md#building-first-signing-later),
  which keeps the executable bits. This public artifact lasts 30 days, as long as GitHub
  allows an approval or a rerun. The owner can delete an abandoned run's Mac artifact by hand.

Only when both are done, over an hour in, does GitHub ask the owner to approve
`release-signing`. Cancel an unwanted run: it holds the release queue while waiting for approval.

The signing job checks the signing values first and compiles only `xtask`. Before importing the
certificate it checks the [pinned speech archive](voice-natives.md#offline-mac-arm64-abi-fixture)
before extraction, and the Mac tar against the SHA-256 that the build job reported as a job
output, apart from the file. That hash proves the file is the same one, not that the build is
harmless. Packaging refuses a build from another commit and checks both library pins before
signing. It [notarizes the app and DMG](mac-dev-bundle.md#notarization). It downloads Setup by draft ID and requires
the original Windows build hash before signing the update for Setup and the
stapled-app ZIP (at most 200 MiB). Reviewed model IDs are in
`.github/release-models.txt`, one per line. The first answer uses serial 1. Each
later one uses the authenticated published serial plus one, including on a retry.

Only the protected signing job runs project code with repository write access: `xtask` with its
dependencies, and one launch of the signed brain. The app's own dependencies compile in the
read-only Mac job. Checkout does not save credentials. Only the download and upload steps
receive the token in their environment.
That narrows exposure, not access: actions can read `github.token` and build code
can leave a process running. No signed file goes through Actions artifacts.
Use **Re-run failed jobs** at the same commit, within 30 days of starting the run. A signing
retry keeps both builds and notarizes again. Rebuilding Windows reruns staging and protected
signing too; rebuilding the Mac app reruns signing. Every new attempt of the signing job asks
for approval again. Each uploader replaces only its own assets in the still-unpublished draft
for this run. Before starting a new run for that version, delete the old unpublished draft,
never a release.
If another run's draft blocked staging, delete that draft and choose **Re-run
failed jobs** on the blocked run to keep its Windows build. If staging failed
and the one-day Windows files have expired, choose **Re-run all jobs** instead.

The Mac uploader re-downloads the draft's answer, Setup and ZIP, compares the bytes
and runs `update-answer check` on them. A final Linux job without a checkout reads
all six files back, matches their hashes to the original job outputs, checks both
payloads against the answer and attests `SHA256SUMS`. Only that job can issue
attestations. The first line binds the source SHA, draft ID, tag, previous `updates`
commit (or `first`), notes hash and run ID. No other assets are accepted. Use the
draft ID from its summary to review the exact candidate. Check both original
hosted symbol archives for unexpected personal paths and signing material.

## Publish the verified draft

Use **Release** with the numeric ID from Signed, or **Signed + release** with
notes to continue from a fresh build. The owner must separately approve
`release-publishing`. Cancel an unwanted approval wait: it holds the queue.
Before approving, open the summary link, check the version and ID, test the
draft downloads while signed in to GitHub and
confirm **Settings → General → Releases → Enable release immutability** is on.
The workflow token cannot read that administrator setting. Only the published
release reports whether GitHub actually made it immutable.

Before requesting approval and again before publishing, the workflow stops if
any other draft has an `update.answer`. Listing drafts needs repository write
access. Confirm the reported version and ID, delete the abandoned draft on GitHub
and rerun the job. Deleting the draft removes the file, not its signature:
anyone who already downloaded that answer still has it.

No rebuild. The job checks the manifest's GitHub attestation against this repository,
the Release workflow, main and the source commit. It rehashes the exact files and
checks the version, URLs, notes, previous answer and tag history. It refuses an
existing tag for a draft. A beta is a prerelease. After publishing it checks the
immutable release and tag target and downloads every asset without credentials.
Repeated signing can produce different valid answers with the same serial. Only
the exact `update.answer` from this immutable release may advance `updates`, in
a one-file commit without a force push. The job verifies the public raw file by
commit and checks the branch still points there. Branch caches can lag.

- **Published, not immutable:** that ID cannot be rescued. Leave `updates` alone,
  enable immutability and use a higher version. The setting is not retroactive.
- **Published immutable, forwarding failed:** run **Release** again with the same
  ID. This skips the workflow comparison and never overwrites a newer answer.
  Do not rebuild, edit the release, move the tag or push an older answer.

**Withdraw a bad update:** cancel any Release run in progress first or Withdraw
waits behind it. Choose **Withdraw** on main without notes or a draft ID. Approve
signing, check the offered version and next serial, then approve publication.
Only `updates` advances: same version and model list, **no files**. If the branch
moved but verification failed, **Re-run failed jobs** on that run. A new Withdraw
will find no active offer. Sign any staged draft again before releasing it.

**Tell people:** keep Kumochi open, choose **Check for updates** and wait until
the bad offer is gone before restarting. Until a copy reads the withdrawal, it
can still install a cached download on restart. Installed copies don't downgrade.
Ship the fix at a higher version.

**Add or withdraw a Claude model** without a new version:

1. Change `.github/release-models.txt` on main through a pull request. To withdraw a built-in,
   take its ID out and name it in `WITHDRAWN` in `connections/anthropic/models_tests.rs`.
   **The whole list on main goes out to the published version**, with any ID that main added for
   the next one. If an ID wasn't reviewed with the published version's requests, take it out first
   or wait for the next release.
2. Choose **Models** on main without notes or a draft ID. Approve signing, check the version,
   serial and the IDs added and withdrawn in the summary, then approve publication.

Only `updates` advances: same version, page and files, next serial. The run stops if the list
is empty or names the same models, or if nothing is published yet. It stops after a withdrawal too:
no offer stands then, and the list goes out with the next release. If main's list has changed since
the run was started, start Models again. Copies read the list at their next check. A copy newer than
the published version [keeps its built-ins](updates.md#reviewed-claude-models). Sign any staged draft
again before releasing it.

**Finish a half-published Release before Models or Withdraw**, also one that is published but not yet
forwarded to `updates`. Once either moves `updates`, that version can't be offered anymore.

## Private symbols

`package-windows` and `mac-bundle --beta` need **two new directories**. Given
`--out target/beta` on Mac or `target/beta` on Windows, the second is
`target/beta.symbols`. Choose a local parent outside any sync service.
Windows creates the symbols directory with the parent's default permissions;
Mac creates it with mode `0700`. Both refuse existing directories before building.
Keep that sibling on the release machine for as long as anyone runs the build,
including across `cargo clean` (move it out of `target` first). Treat failed runs
as incomplete and retry with a fresh name.

Only those two packaging commands ask Cargo for separate line tables
(`profile.release.debug="line-tables-only"` and `profile.release.split-debuginfo="packed"`).
Ordinary `--release` builds skip them. Cargo still strips the executables. The task
saves copies of the staged executables with their PDBs (Windows) or dSYMs (Mac),
checks the copies and writes `index.txt` last. It refuses mismatched or missing
symbols. On Mac this includes the [picture helper](mac-dev-bundle.md#picture-helper-container)
alongside the shell and brain. All three signed arm64 programs and the license documents
must total under 50,000,000 bytes, excluding speech libraries. The final app byte
count includes all files in the stapled bundle. Neither Setup nor the app bundle
contains the archive. Kumochi uploads no symbols or panic records.

**Never publish symbols from a developer's computer.** They can name local source
paths. Only the matching archive from the GitHub-hosted run that built the release
may accompany it, never a local rebuild. Keep the original PDBs or dSYMs, image
index and matching executables together. On Mac those executables carry the same
Developer ID signature as the app. The unsigned workflow does not upload symbols.

### Source paths in shipped files

Both packaging tasks use rustc's `--remap-path-prefix` with `--remap-path-scope=macro`
to shorten the home, checkout, rustup and Cargo roots in embedded source locations.
The crate, file and line still identify a panic site. Private debugger data keeps
the original paths. Before creating Setup or notarizing a beta, packaging checks
the staged programs and license documents for the builder's home directory in
UTF-8 and UTF-16LE. Windows also checks the finished Setup. A match stops
packaging and reports only the file name and count. The voice libraries a copy
downloads after install are in neither package. The Mac beta's two speech
libraries are the pinned upstream files, which packaging checks against their
hashes instead.

### Reading a panic record offline

A tester can read and share just `shell-panic.txt` or `brain-panic.txt` from
`logs`. No dump, whole log folder or symbol download is needed. `at=` already
names the panic site when available. For the callers, match `build=`, platform,
architecture, role and **`image=`** against the archive. A rebuild of the same
commit is not a substitute. Without an exact match, don't guess.

Each `stack` value is a hexadecimal return offset. Subtract one byte to land
inside the calling instruction. For example, for `1234`:

- Windows: match the CodeView GUID and decimal age. With the PDB beside the saved
  executable, run `llvm-symbolizer --obj=kumochi.exe --relative-address 0x1233`
  in the archive (use `kumochid.exe` for the brain).
- Mac: match the Mach-O UUID and slice. Add the saved executable's `__TEXT`
  `vmaddr` from `otool -l kumochi`. For `0x100000000` on Apple silicon, run
  `dwarfdump --lookup 0x100001233 kumochi-nsh.dSYM` (use `kumochid.dSYM` for the
  brain). Check `Line info` for the inlined call site; `atos` can show only the
  enclosing function.

Optimizations can inline or remove frames, and not every address has a source line.

## Windows installer

The hosted installer check compares the Start menu shortcut's app ID with the release
identity in `crates/protocol/src/constants.rs`, regardless of how that declaration wraps.
The shell, brain and Setup take `LegalCopyright` from `constants::COPYRIGHT`. The check reads
all three files' properties and compares them with the Required Notice in the staged notices.

Build the kit and package from a checkout outside your user folder: the kit's source paths
stay in the program, and the path check refuses paths under your user folder.

On Windows, unpack the [NSIS 3.13 portable ZIP](https://sourceforge.net/projects/nsis/files/NSIS%203/3.13/nsis-3.13.zip/download)
and put its `makensis.exe` on `PATH`. In the [x64 developer prompt for the speech
kit](voice-natives.md#building-the-static-windows-cpu-kit), run:

```console
cargo xtask voice-engine build
cargo xtask package-windows target/package
```

Use a new directory with an existing parent. Packaging and the dry run recheck the kit
offline before building. They build the locked x64 MSVC release shell and brain together
with `kumochi-brain/windows-speech`, check their release identity without running
them, then stage `kumochi.exe`, `kumochid.exe` and the license files in `constants::DOCUMENTS`.
Before making `Kumochi-Setup.exe`, it uses Visual Studio Installer's `vswhere` to find
`dumpbin /imports` and lists each program's normal and delay-loaded DLLs. Packaging refuses
imports of VCRUNTIME, MSVCP, UCRT or its `api-ms-win-crt-*` forwarders.
The Cargo build cache is `target/package-windows-build`. A
failed command can leave an incomplete output directory; it never reuses one.

It prints three sizes in bytes, which track how lean Kumochi stays: the Setup download, the
installed core (every file Setup copies; its uninstaller and install record come on top), and
the Parakeet model files Setup doesn't carry. Packaging stops before compiling Setup if the
installed core reaches **50,000,000 bytes**, plus **14,000,000 bytes** only for the engine
linked with `windows-speech`. The download targets (about 15 MB for the beta
and, long-term, smaller than comparable desktop assistants) don't block packaging.

The first NativeShell build, before the size check, was 20,727,539 bytes to download and
52,922,734 installed. Setup is one solid
bzip2 block: on the last release
measured with the earlier shell that was 15,342,367 bytes, against 16,714,606 with zlib, and a silent
install on the reference machine took 1.7 to 3.1 s, against about 0.4 s. The
license files are checked out with LF line endings (`.gitattributes`), so the installed
count is the same on every checkout.

One locked release build selects `kumochi-shell-nsh` and `kumochi-brain` (`SHIPPED_PACKAGES`), so the
brain's dependencies resolve with NativeShell's feature requests, and the task stages `kumochi-nsh.exe`
as `kumochi.exe`, the name the brain admits.

The shell and brain link the C runtime statically on x64 MSVC, including Gate builds.
Starting Kumochi needs no separate Visual C++ install. A security fix to the linked runtime
requires rebuilding and updating Kumochi. The optional [GPU voice DLLs](voice-natives.md#the-gpu-runtime)
still need the system's Visual C++ Redistributable. The static CPU speech libraries don't.

The NativeShell shell embeds its text, theme and shader sources. The drawing renderer
compiles with Windows' FXC (`d3dcompiler_47.dll`) only. NativeShell's shaders do too, unless a
`dxcompiler.dll` is on the DLL search path; wgpu then uses that one.

Setup is unsigned and needs no elevation. It installs into a new directory under
the current user's `LocalAppData\Programs` by default; choose another new directory
for a rehearsal. A silent install takes another folder with `/D=`, last on the line and without
quotes: it must be a full path on a drive that exists, or NSIS uses the folder it would
have suggested instead: the one Installed apps names, or the default.

Setup also updates or repairs its own copy, and refuses any other folder that isn't empty. A folder is its
own when `Kumochi.install.ini` there names exactly that folder; a copy from a Setup before this
record held the account's data folder counts as someone else's. If that data folder isn't the
current account's, Setup and Uninstall both refuse. Setup also refuses a folder that is one of the
profile's two (`Kumochi` in `%LOCALAPPDATA%` and `%APPDATA%`), is inside one or holds one, so that deleting
a profile never reaches the program. Browse adds `\Kumochi` to a chosen folder, which a
new install needs; if that folder is itself a copy, Setup updates it instead.

1. A new install writes its record first, so Setup can finish one that was stopped.
2. Every new file goes into a `Kumochi.update` subfolder, and their total size must match what was
   packaged. Setup removes only its own file names there, and refuses a link, another copy or a folder
   that still holds something else.
3. An update asks to close Kumochi if `kumochi.exe` or `kumochid.exe` can't be opened for writing. This is
   a check, not a lock: starting Kumochi right after it can still stop step 4.
4. Each new file replaces the old one with a rename: `Uninstall.exe` first, then the shell, the notices
   and the brain.

**Kumochi updating itself** runs the same steps with `/S /UPDATE /D=<its folder>`. Then Setup makes no new
copy, waits up to 15 s at step 3 instead of asking, runs the staged `kumochi.exe` and `kumochid.exe` with
`--check` before step 4 and goes on only if both exit with 82 within 30 s, copies the pair it is about to
replace into `Kumochi.previous`, puts the kept shell back if step 4 stops partway, and starts
`kumochi.exe --after-update` when it ends, well or badly, once the shell that asked has gone.
After an update that went through it first runs the new `kumochid.exe --install-update`, which
installs nothing and counts the file as installed ([updates.md](updates.md#the-install)).

Every rename into place, the put-back included, is tried for 3 s before Setup gives up on it. A
program that ran a moment ago, as both new programs do for `--check`, and one a virus scanner
reads can be renamed but not replaced until they are let go. Setup exits with 2 when it stops,
and with 3 when an update stopped partway and it couldn't put the kept shell back either.

If anything fails before step 4, such as a full disk, the old copy is untouched, and a new install takes
its record and folder away; the record stays while something holds a staged file, so the next Setup can
finish. If step 4 stops
partway, the shell and brain can be of two builds, which refuse each other at the handshake: running
Setup again on the same folder repairs that. The uninstaller goes first because an old one with a new
brain could remove the app and say nothing of the connections. Setup never runs `Uninstall.exe`, and neither may an
updater: moving to a new version must not remove what an uninstall removes.

**The words.** Setup and uninstall are in Spanish on a Spanish Windows of any region, and in English on
any other. Their texts are `locales/en/installer.nsh` and `locales/es/installer.nsh`.

**The pages.** `xtask/windows/look.nsh` lays one sky under NSIS's own pages, with Windows' own controls on
it, so the keyboard and screen readers work as in any dialog. The page that shows the progress turns into the
last one when the work ends. Four rules keep it whole:

- The sky is the first control of the window, so Windows paints it before the rest. After a word or a picture
  changes, the whole window is painted again.
- From y 226 down the sky is one colour, `CREAM`. Check boxes, group captions and buttons paint their own
  background, so they sit there and get the same one.
- Places are pixels at 100% times the display's scale. NSIS's own dialog units don't scale evenly.
- With high contrast on when Setup starts, or a picture that can't be drawn, there is no picture and Windows
  picks every colour. The picture and the words' colours always go together.

The pictures in `assets/setup` are the sky and four Kumos on a clear background, at 100, 150 and 200%.
Windows' GDI+ puts them together at the display's scale. A new picture keeps its name and size.

The last page's **Open Kumochi** box is ticked, and starts the shell when the person chooses Finish. It's the
only program Setup starts, and a silent Setup starts none, unless Kumochi started Setup to update itself
(`/S /UPDATE`, [updates.md](updates.md#the-install)): that one asks each staged program whether it runs here
(`--check`) and opens the shell again at the end. When Setup stops, that page gives the reason if it's known. It
says the disk is full only when the files that are still missing need more room than is left. After an uninstall
that left something, the last page repeats the first message that said so.

Run `Uninstall.exe` from the installation directory to remove
the files Setup owns and the profile's connections. The uninstaller refuses an absent or mismatched
install record and leaves unrelated files in place.

Before it removes a file it runs `kumochid.exe --uninstall keep`, or `--uninstall delete` if the person
ticked the box to delete the rest of the profile too. That mode shows no window, starts no engine and
uses no network. It works for the installed names only (Gate builds have it for the hosted check), takes
no path and logs nothing.

1. It checks where the profile's folders are, before it makes or deletes anything. `delete` refuses an
   `APPDATA` that isn't this account's own roaming folder; `keep` doesn't use that folder.
2. It takes the profile's lock and checks the shells' own locks. If either is held, or a shell's can't be
   read, Kumochi counts as open and nothing is removed.
3. It deletes the Claude Code folder under its own lock and the marker of a Disconnect that didn't finish,
   then the instance capabilities left in Credential Manager, which it lists again, then the saved
   credentials, which it proves gone. One that stays doesn't stop the others. `credentials.db` stays:
   it holds no secret, and lets a later install recognise a deleted entry that Windows brings back.
4. With `delete`, and only if step 3 just proved the connections gone, it records the same erase Delete
   everything does, with that proof, and runs it, voice models included. An older proof isn't enough, since
   Windows can bring a deleted entry back; if `credentials.db` is gone by then, saved names that are still
   listed count as connections left, and nobody guesses whose they are. Then the host anchor and its own
   unfinished files go unless other connections remain, and the lock files and folders that are left empty.
5. With `keep`, an erase that an earlier uninstall or Delete everything recorded stays owed, and the code
   says so. The next start finishes it, or an uninstall with the box ticked.

Its exit code is `UNINSTALL_OPEN`, or `UNINSTALL_DONE` plus a bit for each thing left, for sign-ins this
profile has no record of (`UNINSTALL_OTHERS`) and for an owed erase (`UNINSTALL_OWED`). It ends itself after
60 seconds. Uninstall treats that, a missing brain and any other code as not knowing what's left. That
includes 0: an older brain ignores the argument, starts as usual and ends with 0 after 30 seconds without a
shell, and no start of any brain ends as high as `UNINSTALL_DONE`. When something is left or isn't known, the
person chooses: try again, remove the app anyway, or keep it. The box is never ticked for the person, and no
switch ticks it.

A silent uninstall (`/S`) never deletes the rest of the profile. It ends with:

- 0 when it's done, also when sign-ins this profile has no record of are left;
- 2 when it kept the app, because Kumochi is open or something is left or isn't known;
- 2 with the app removed when an earlier erase is still owed or the workers' containers stayed.

Unless step 4 already did, Uninstall then runs
`kumochid.exe --forget-containers`, which deletes this edition's worker containers
(voice, sealing and drawing) and exits without opening a profile. Windows keeps each
as a record and a folder under `LocalAppData\Packages`, outside the installation; they
hold no user data, and the next worker to start makes its own again, so a second
installed copy loses nothing. If that fails, the files still go, and Uninstall says so and exits with 2.
That is the code of the copy of itself that `Uninstall.exe`
starts and doesn't wait for, so whoever starts `Uninstall.exe` sees 0. If the brain is missing, the files go
only when the person chose Ignore. Setup never changes a user's chats
or credentials.

A new install adds Kumochi to the Start menu and to Windows' Installed apps, both for the current account
only. The shortcut carries the app ID the shell gives its windows (`ProductIdentity::shell_app_id`).
Installed apps shows the workspace's version and the installed core's size, and its **Uninstall** runs
`Uninstall.exe`. Its `InstallLocation` is the folder Setup suggests next time, and says which copy owns
both entries: a new install takes them over, an update refreshes only its own copy's and never brings back
a removed shortcut, and Uninstall removes only its own copy's. If Windows refuses one, the install still
succeeds.

Uninstall removes the shell and the notices, the shortcut, the entry in Installed apps, `kumochid.exe`,
`Uninstall.exe` and the install record, in that order. So a second try from Installed apps always finds the
brain, and asks it again with the box as it is then. Before the shortcut and the entry go, Uninstall checks
that Windows would let it delete the three files that come after them, and stops there if not. If something
takes hold of one right after that, run `Uninstall.exe` in the installation folder to finish. If it's gone
too, run Setup again on the same folder, then uninstall.

**Open when Windows starts** is a value of the user's `Run` key, the setting's only record. A new install
adds it, exactly as the switch in Settings does. If Windows refuses it, or Startup apps has Kumochi turned
off, Kumochi doesn't open and the switch says so. An update or repair never reads or changes it, so it
keeps the user's choice. An uninstall loses that choice, so installing again turns it on. Once the
files are gone, Uninstall deletes the value only if it names this copy's `kumochi.exe`, so another copy
keeps its own. Neither touches Task Manager's record of the user's choice (`StartupApproved`).

The installer uses NSIS's [Zlib-licensed core and System plug-in, and its bzip2 compressor](https://nsis.sourceforge.io/License)
under the bzip2 license; their notice is the `nsis` entry in `third-party.txt`, and `cargo xtask notices`
fails if Setup's compressor changes without a new license review. NSIS's LZMA compressor is
CPL-1.0, which Kumochi doesn't ship.
System calls Windows to claim the new directory atomically, compare the installed
path exactly before replacing or deleting files, replace each one, and lay out and draw the pages. The compiler itself does not ship. This is not an invitation
package: check the [speech library credits](voice-natives.md#licenses) against the
final worker link before distribution. Model weights are never bundled. Profile
provisioning, signing and updates are separate work.

## Source-package notices

`cargo xtask notices` generates `assets/licenses/third-party.txt`. `--check` compares it
with a fresh generation and fails if it is missing or stale. Neither command launches
Kumochi, accesses its accounts or downloads voice assets.

The notices must not invent a copyright holder or year, or attach a grant to the
wrong crate or asset. The check fails if an input it covers can't be read or verified,
or if the generated file is missing or stale. This is a source-package notice, not a
complete audit of the linked product. Before any distribution, packaging must audit
the actual linked installer and bundled files and close any remaining notice gaps.

Both closures start at `kumochi-shell-nsh` and `kumochi-brain`, the same roots used by
packaging. The Windows x64 installer adds `kumochi-brain/windows-speech`; the Apple silicon
beta adds `kumochi-protocol/mac-bundle-release` and `kumochi-brain/picture-helper`.
The [beta speech selection](mac-dev-bundle.md#speech-libraries-and-the-speech-leaf-check)
also selects `kumochi-protocol/mac-speech-libraries` for notices, since the beta requires the libraries.
Locked, target-filtered Cargo metadata supplies package identities and license paths.
`cargo tree --edges normal` with each package and target selection supplies the
production graph: workspace metadata alone unifies development features and brings
in test-only optional dependencies. Build/dev edges and workspace-owned packages
are not included. The normal-edge graph deliberately keeps proc-macro crates and
their host dependencies, since code expanded by those macros ships. Ambiguous
name/version identities fail rather than guessing a package source.

The one file is a union: platform-specific notices do not claim that the other
package includes the same code. Both platforms' CI run the same `--check`.
`cargo tree` resolves a proc-macro's own dependencies for the current build host,
so a Mac host drops edges gated on `cfg(windows)`. For each target, a second tree
without proc macros identifies target-side packages. Target-filtered metadata
supplies gated edges for the remaining host-side packages and everything those
edges reach. Package identities come from both metadata catalogs, since a Mac
tree on Windows can name a proc-macro dependency absent from Mac metadata.
Following only gated edges from the initial set avoids pulling in unrelated
workspace features. The tree can still include extra current-host
dependencies, and the recovery can miss a gated edge activated only by host-side
features of a crate that also appears on the target side.

The generator reads `deny.toml`'s license allow list, named exceptions and confidence
threshold. SPDX expressions select one permitted OR branch and every required AND
part, preferring license texts found in the package's files. If text for a permitted
choice is missing, the output names the choice and uses canonical SPDX text. A selected
`WITH` expression takes the canonical text of its license and of its exception. It
preserves actual copyright notices, including continuations and scope, from the
package rather than turning them into a list of guessed holders. Where the published
legal files and source headers have no copyright line, it labels attribution from
the manifest's authors or repository. If authors aren't listed, it says “The <crate>
authors” without asserting a holder or year. A selected MPL-2.0 grant also carries an
exact-version source URL. No permitted choice, no usable attribution, or no
identifiable text for a `license-file` without an expression fails closed.

Identical license texts are grouped. Nested legal files and leading Rust comments
appear separately; they cannot satisfy the crate's own SPDX expression. Native
headers are considered in crates with a Cargo build target, not in unrelated C
tools packaged with Rust-only crates. This doesn't resolve every compilation
condition. Versioned exclusions in `notices/sources.rs` name known nonshipping inputs.
Versioned entries in `notices/sources/scoped.rs` retain specific non-leading grants
and grants from the Perl sources of ring's Windows x64 and Apple silicon objects.
Missing or ambiguous selected text, or a rule for a crate that no longer ships,
fails the check.

Other non-leading comments, embedded shaders and data loaded by `include_str!` or
`include_bytes!`, symlinked directories, folders named `fixtures`, `examples` or
`tests`, and generated or assembly sources beyond the ones handled here aren't
covered. The scan also omits the root build script and standard fixture and
benchmark directories. A git package may inherit its repository's top-level license.
Dependency changes require regeneration and review of the changed output.

Some published crates omit their repository's license files. Their exact-version
upstream texts live in `assets/licenses/upstream/<name>-<version>/`, with a provenance
notice naming the source revision, URL and text hash. Those files are reviewed input,
not a generic-license fallback. The generator never fetches them automatically and
cannot silently reuse one version's text for a new version.

`assets/licenses/inventory.json` separately pins model files and native libraries. It records sources, licenses and required notice texts.
Every current voice-manifest file must be covered exactly once with its hash and source, and so must the Mac's two pinned speech libraries (`voice-native-runtime-mac`), which only a build made with them carries. New embedded fonts or a new asset license require review; `deny.toml` bans the `nsh-base` features that would embed fonts, emoji data or syntax sets.

Parakeet's CC-BY-4.0 model attribution includes its ONNX/int8 conversion.
Phonon and Juniper notices use the retained Gradium Phonon Apache-2.0 grant.
Only `voice-native-runtime` adds utf8proc's old Unicode notice alongside Unicode-3.0,
MurmurHash3's public-domain dedication, Lucent's RE2 notice, SemVer's pattern (CC BY 3.0),
g3log (Unlicense), Pillow (HPND) and Stack Overflow and cppreference credits (CC BY-SA
3.0 and 4.0). Attribution doesn't settle the scope of share-alike. These asset decisions,
Eigen's MPL-2.0, BSL-1.0 and Apache-2.0 WITH LLVM-exception for named native assets, and
`nsis` for Setup's bzip2 compressor do not broaden crate policy.
The MIT-0, Unlicense and SHA-256 public-domain entries apply only to the pinned
llama.cpp b12774 Windows Vulkan archive. When a native binary pin changes, compare
the new archive and pinned build sources against the shipped notices, including
code compiled into the binaries rather than delivered as a separate file.
The `nsis` notice is NSIS 3.13's COPYING without upstream's LZMA/CPL-1.0 section, since Setup doesn't use LZMA.
The full retained ONNX Runtime notice includes optional components; carrying that notice
does not establish their presence or an exact-build SBOM.

Output starts with Kumochi's own `Required Notice:` line, which its license asks every copy to keep,
and the handwritten source notices, followed by asset notices, an entry for
Rust's statically linked standard library and compiler builtins, and grouped Cargo crate
license texts. The toolchain entry is outside Cargo metadata; when changing the pinned
toolchain, retain its runtime texts in `assets/licenses/rust-runtime-<version>.txt`.
CI checks freshness; this is the notice file for packaging and About.
