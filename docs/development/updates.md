# Updates

Kumochi learns of a newer version from one signed file, the **update answer**, and installs it
only when the person restarts or at the next start. This page has the answer's format, the rule
for reading one, the daily check with its switch, the download of the version an answer offers,
the install on Windows and on the Mac, and the task that makes and checks one. Kumochi itself
has the address and its two keys compiled in. A Dev or Gate build has no address, so it asks
no one.

The code is `crates/protocol/src/update.rs` (the format and the rule),
`crates/brain/src/update.rs` (the request and the download, which uses the voice models'
downloader in `crates/brain/src/voice/download.rs`, and the check at the moment of use),
`crates/brain/src/runtime/update.rs` (when to ask, when to fetch and what the shell is told),
`crates/shell-core/src/startup.rs` (the shell's first act), `xtask/windows/installer.nsi`
(Setup's update mode), `crates/brain/src/platform/macos/update.rs` (the Mac's install) and
`xtask/src/update_answer.rs` (the task).

## The answer

One file, the same for every copy. Its first line is two signatures in 34,304 lowercase hex
digits: an Ed25519 signature, 128 digits, then an SLH-DSA-SHA2-128f signature
([FIPS 205](https://csrc.nist.gov/pubs/fips/205/final)), 34,176. Everything after the first
newline is the body, in JSON:

| Field | What it holds |
|---|---|
| `product` | The edition it is for, by its display name: `Kumochi`, or `Kumochi Gate` in a rehearsal |
| `serial` | A number that goes up with every answer published, also when only the model list changed |
| `version` | The newest release, as [SemVer](https://semver.org): `1.0.0-beta.2` comes before `1.0.0` |
| `notes` | The page that says what changed |
| `files` | For each system (`windows-x86_64`, `macos-aarch64`): the download's `url`, its exact `size` in bytes and its `sha256` in lowercase hex |
| `claude_models` | The exact Claude model IDs reviewed for the requests this version sends |

A later release may add a field and never changes one. Every installed copy keeps reading the same
address, so a reader ignores a field it doesn't know.

Both signatures are over the bytes `kumochi-update-2`, a zero byte, then the body exactly as
served. The prefix keeps a signature over an answer from being valid as anything else, and its
number names this format. The first format had the Ed25519 signature alone, and no answer went
out in it.

There are two because they fail for different reasons. Ed25519 rests on a curve that a large
quantum computer would break. SLH-DSA is a post-quantum signature that rests on SHA-256 alone,
which an answer already needs for the files it names. A copy takes an answer only with both, so
an update stays genuine while either holds. SLH-DSA signs as the standard does with no context
and no fresh randomness: the same answer signed again is the same file, and any FIPS 205
implementation can check one. Both share the one first line, so whatever reads a body skips
exactly one line.

## Reading one

A copy acts only on an answer that `Answer::open` returned: that one is signed for this edition
and isn't a replay. `Answer` is also the plain document the task writes, so one made any other
way proves nothing. `open` makes no system call and holds no cryptography: the caller brings the
bytes and the two signature checks, and `open` owns the rule that both must pass for one key.

```mermaid
flowchart TD
  F[the file] --> S{at most 64 KiB?}
  S -- no --> R1[TooLarge]
  S -- yes --> L{a first line of 34,304 hex digits?}
  L -- no --> R2[Unsigned]
  L -- yes --> K{did one of the edition's keys make both signatures over the prefix and the body?}
  K -- no --> R3[Signature]
  K -- yes --> J{is the body an answer, each system once, each hash 64 hex digits?}
  J -- no --> R4[Malformed]
  J -- yes --> P{for this edition?}
  P -- no --> R5[Product]
  P -- yes --> N{serial at least the highest this profile accepted?}
  N -- no --> R6[Replayed]
  N -- yes --> A[Answer]
```

- **Nothing in the body is read before both signatures pass.** A body that isn't JSON at all is
  refused as `Signature` when no key signed it.
- **The keys are the edition's**, in `ProductIdentity::update_keys`: two, so a lost key strands no
  copy, and either one signs. A key is two public halves of 32 bytes, an Ed25519 one and an
  SLH-DSA one, and both signatures must be the same key's: the main key's Ed25519 signature
  beside the spare's SLH-DSA one is refused, like either signature alone. Kumochi's are in
  `constants.rs`, the main key first. Dev and Gate builds trust two stand-in keys whose secret
  halves are published, so they prove nothing outside a rehearsal: RFC 8032's first two
  Ed25519 test vectors, and the first two keys of NIST's SLH-DSA-SHA2-128f signature generation
  tests (ACVP `SLH-DSA-sigGen-FIPS205`, group 1).
- **A system is listed once.** A body that lists one twice is `Malformed`, so no two readers can
  differ on which file it names.
- **A lower serial is a replay.** That is what keeps an old file from bringing back a model that
  was withdrawn. The same serial reads again, so it must be the same answer: whoever publishes
  gives a changed answer a higher serial, whichever of the two keys signs it. A reader can't
  tell two answers with one serial apart, so that rule is the publishing step's to keep.
- **`Answer::newer`** gives the download for a copy, and only when the answer's version is higher
  than the running one and lists that copy's system. So an old answer can't take a copy back to
  an older version, even on a profile that has accepted nothing yet. Build metadata (`+…`)
  makes no version higher, as SemVer says: `1.0.0+2` isn't offered to `1.0.0`.
- There is no expiry date. A withheld answer can hide a newer version but can't install anything,
  and an expiry would silence every copy if a signing date were missed.
- A version that was taken back can still be offered to a copy that hasn't read the withdrawal:
  the old answer stays signed, so whoever controls the address or one of its hosts can serve it
  to a fresh profile, or to one that last read that answer or an earlier one.
- 64 KiB is the format's own bound, which the task keeps too, so it isn't a tuning key. The
  signature line takes 34,305 bytes of it.

## The check

The brain asks, never the shell. `constants::UPDATE_SOURCE` says who updates a copy, fixed when
it is built: the copy itself, from that source, or with `None` not Kumochi. A copy with `None`
holds no check, no switch and no address: the brain asks nothing, tells the shell nothing, and
refuses `SetAutoUpdate` and `CheckForUpdates`. Only Kumochi itself has a source: every Dev and
Gate build has `None`, so no build made for development or a test asks the address. An
optimized build without the Gate feature is Kumochi, whoever made it: it checks for updates
like any copy, and the switch turns that off. The address is
`https://updates.kumochi.ai/update.answer`, which forwards once to the file `update.answer`
on the repository's `updates` branch.

```mermaid
flowchart TD
  S[the brain starts] --> W[wait: first_check_s, or what is left of check_every_s since the last answer, whichever is longer]
  W --> O{auto_update on?}
  O -- no --> N[nothing is asked]
  O -- yes --> G[one GET of the answer's address]
  P[Check for updates is pressed] --> G
  G --> A{Answer::open admits it within answer_s?}
  A -- yes --> K[keep its serial and the time in config.toml, tell the shell]
  K --> V{a newer version for this computer, and the switch on?}
  V -- yes --> L[fetch its file: the download, below]
  A -- no, pressed --> F[tell the shell the check got no answer]
  A -- no, daily --> Q[say nothing]
  K --> D[the next check is check_every_s away]
  F --> D
  Q --> D
```

- **No automatic network check starts during start-up.** Until the first check is due there is
  no client and no task. The first check is five minutes after the brain starts at the
  earliest, and a day after the last answer. While a newer version is known and not installed
  the day isn't waited out: the check five minutes after a start is what goes on with its
  download.
- **The day is counted on the wall clock too.** A timer stands still while a Mac sleeps, so a
  day on it can be a week on a laptop. The wait wakes at least every 15 minutes and asks the
  clock, and the check is due once either says so.
- **The request is the same from every copy.** One HTTPS `GET` with `User-Agent: Kumochi`,
  `Accept: */*` and `Accept-Encoding: identity`. No version, system, language, install number,
  cookie, query, referrer or cache header, and no proxy. The copy finds its own system in the
  answer (`windows-x86_64`, `macos-aarch64`), so the request never names it. The host sees the
  computer's internet address and the time, as any website does; `docs/user/privacy.md` says so.
- **Where a request may go.** The answer's address and every redirect, at most five, must be
  HTTPS without credentials, on a host in the source's list and on the port the answer's address
  uses. Anything else ends the check before a byte is sent there. The list is
  `updates.kumochi.ai`, `raw.githubusercontent.com`, `github.com` and
  `release-assets.githubusercontent.com`: the address, where it forwards to, where an answer
  names its files, and where GitHub sends a release file from. It is compiled into every copy
  that updates itself, so if GitHub sends release files from another host one day, installed
  copies refuse that redirect, and a release then puts its files where they still go. The
  list allows whole hosts, not only this repository's paths on them: what is used from there
  is decided by the signature and by the size and SHA-256 it covers.
- **Bounds.** The reply is read only up to 64 KiB, and the whole check, connecting included, ends
  after `[tuning.update] answer_s`. A closed port, a refusal, a reply cut short, a file no key
  signed and an answer older than the profile accepted each end the check with their own cause.
  The log names the cause and never what the server sent.
- **The switch** is `auto_update` in `config.toml`, on by default and saved like every setting
  (`SettingsOp::SetAutoUpdate`). Off: no daily check, a check that is asking and a download on
  its way are ended, and `CheckForUpdates` is refused, because the approved privacy sentence
  allows only a check the person can switch off. A file that can't be read counts as off.
- **Quit and Delete everything** end a check that is asking and a download on its way as they
  begin, and no check starts while Delete everything is under way or once shutdown has begun.
  So nothing of updates reaches out, and no file of a download is written, after either. What
  an answer left to keep (`[update]` in `config.toml`) is a settings save like any other: one
  already accepted may still finish before the profile is handed over, under the profile's
  lock. When Delete everything ended a check or a download, the shell is told at once that
  none is on its way, and the next check is five minutes away, for an erase that doesn't go
  through.
- **What is kept.** `[update] serial`, `checked`, `newer`, `tried` and `tries` in
  `config.toml`: the highest serial accepted, when an answer was last read, the version the
  last answer offered this computer, and the SHA-256 of the file an install was last started
  for with how many times it was. The serial is what `Answer::open` is given next time, so a replay stays refused
  across restarts. The version keeps a copy that restarts from calling itself up to date; it
  is forgotten once the copy has reached it. A `checked` in the future, left by a clock that
  was wrong, counts as no last answer and isn't shown. Only an
  answer moves `checked`: a check that got none taught nothing, so a copy that is restarted
  asks again five minutes after that start.
- **What the shell is told.** `ControlToShell::Update(UpdateView)`, on connect and on every
  change: the switch, when an answer was last read, the version when it is higher than this
  copy's, whether a check is asking or the pressed one got no answer, where that version's
  file stands (`UpdateDownload`), the page to get the latest version from, and how many times
  an install of the file that is here was started. Settings → About shows it (`settings_view/about.rs`): "Up to date ·
  checked today at 09:12" in the person's own time, **Check for updates**, and the switch. With
  the switch off it shows a link to that page and no check button. Only a check the person
  pressed says that it failed; the daily one tries again the next day. A check pressed while
  the daily one is asking joins it: there is one request, and its failure is said.

### Reviewed Claude models

`claude_models` lists exact IDs reviewed for this Messages request format. For this version or
a newer one, omitting an ID withdraws it, including a built-in. An answer for an older version
can add models but can't withdraw this copy's built-ins. **An empty list means no opinion**: use the
seven built-ins, just as before any answer. The brain applies the list to the
[current key catalog](accounts.md#anthropic-api-key) even if no download is offered. The switch
stops new checks, not the use of a list already accepted.

Before saving the serial, the same settings worker writes and flushes the signed answer in
`update-reviews/`, a sibling of `updates/`. Separate directories let the settings worker publish
the review cache while a download holds `updates/` for file creation on Windows.
It alternates `reviews` and `reviews-2` so that replacing a file never unlinks the newest good
copy. Download cleanup and uninstall when keeping the profile leave them alone. Delete everything
and uninstall with profile removal delete them with the profile. A failed cache write is logged
and doesn't prevent saving the replay floor.

At startup the brain verifies both files again and takes the highest serial at least as high as
the saved one. That serial also protects the next check and install if saving settings was
interrupted. Older copies that don't read the list ignore both files. If a saved serial is
above zero but neither file reaches it and verifies, the brain logs this and checks after
`first_check_s` instead of waiting out the day. The last check time stays true. With updates
off, only built-ins count until checks resume and a signed answer arrives.

## The download

When an admitted answer offers this computer a newer version and the switch is on, the brain
fetches the file the answer names. Nothing else starts a download, and nothing is fetched with
the switch off.

- **Where it is kept.** In `updates/` in the profile's data folder, in a folder named by the
  file's SHA-256, as `Setup.exe` on Windows and `app.zip` on the Mac, with `.part` after the
  name until it is whole. The file's name is the build's own, and the folder's is 64 hex digits
  or nothing is fetched, so nothing an answer says steers a path. What is in a folder is always
  part of the file its name says: a file cut short never becomes the start of another. When a
  fetch starts, the other folders named by a SHA-256 there are removed, once `updates/` itself
  has passed the check a download's folder passes: nothing is listed or removed through a link,
  and nothing else kept in `updates/` is touched. Delete everything removes `updates/` with
  the rest of the profile.
- **Where a request may go.** The file's address and every redirect follow the check's rule:
  HTTPS without credentials, a listed host, the port the answer's address uses. The request has
  `User-Agent: Kumochi`, `Accept-Encoding: identity` and, when it goes on from a part, `Range`.
  It names no version and carries no cookie.
- **One downloader.** `Downloader::for_update` is the voice models' downloader with the update
  source's rule for addresses. The folder is opened under the model storage's rules
  (`platform/model_files.rs`), a download cut short goes on from what arrived, and the file gets
  its name only once its size and SHA-256 are the answer's. A file that is already whole is
  hashed and kept without a request.
- **Bounds.** A file over `[tuning.update] download_mb` isn't asked for. Before a byte is asked
  for, the disk must have room for the file, twice that again for the install, and a tenth to
  spare.

| How it ends | `UpdateDownload` | What is kept | Tried again |
|---|---|---|---|
| Whole, with the answer's size and SHA-256 | `Ready` | The file | No need |
| Another size or SHA-256, or over the limit | `Refused` | Nothing: what arrived is deleted | Not while the answers offer that file and the brain runs |
| No room on the disk | `NoSpace` | Nothing was asked for | With the next answer that offers it |
| A Mac's app that can't be replaced where it is ([On the Mac](#on-the-mac)) | `NoPlace` | Nothing was asked for | With the next answer that offers it |
| Anything else: the connection, the host's refusal, an address off the list | `Cut` | What arrived | With the next answer that offers it |

- **The next answer that offers it** is the next daily check, a pressed check, or the first
  check after a start. Turning the switch back on puts the next check `first_check_s` away.
- **A download and its result belong to the file the last answer offered:** its address, size
  and SHA-256. An answer that offers another file, also under the same version, ends a
  download on its way, forgets where the older file stood and starts on the new one. An answer
  that offers none does the same and starts nothing. So "ready" is only ever said of the file
  offered now.
- **The switch off** ends a download at once and keeps what arrived. A file that is already
  whole stays ready, and About says then that it installs only when the person chooses.
- **The signed offer.** Once the file is whole, the answer that offered it is written beside
  the folders as `updates/offer`, byte for byte as it was signed, by the download's own task:
  whatever ends a download ends that write too. It is written and read through the model
  storage's checked files, replaced whole and never cut in place, and never through a link.
  When a later answer offers the same file while it downloads, the latest one is kept. It
  is the only thing a profile keeps that says what may be installed, and it says so only
  through its signature.
- **After a start** the brain reads that offer. When it still stands (signed for this edition,
  not older than the serial the profile accepted, a higher version than this copy's) and its
  file is where a download is put only after its check, the newer
  version is ready from the first moment, with the switch on or off. Nothing is hashed for
  that; an install checks everything again. A profile with no `updates` folder reads nothing.
- **An answer that offers nothing newer** removes every download's folder: that is how the
  file of the version just installed goes.
- **About** shows where it stands in one line: "Downloading 1.1.0 · 42%", "Kumochi 1.1.0 is
  ready", or why it isn't. The order is in `status_lines` (`settings_view/about.rs`).

## The install

Both programs are replaced together, and only as the first act of a start or after the person
chose **Restart to update**, once the normal Quit has finished. Never while either runs, and
never by itself. Windows, where Setup does it, comes first; the Mac has no installer, and
[its brain's one-shot does it](#on-the-mac).

```mermaid
sequenceDiagram
  participant S as shell (kumochi.exe)
  participant B as brain one-shot (kumochid.exe --install-update)
  participant U as Setup (/S /UPDATE)
  S->>S: lock held, no brain yet: is a whole download in updates/?
  S->>B: run it and wait for its exit code
  B->>B: profile lock, no erase owed, the switch, the signed offer, tries left
  B->>B: open updates/install.lock, shared with no one
  B->>B: open the file, read its size and SHA-256 from that handle
  B->>B: count the try in config.toml
  B->>U: start Setup from the open file, detached, holding the lock
  B-->>S: exit 81
  S-->>S: exit, so both programs can be replaced
  U->>U: stage every file, wait up to 15 s for both programs to close
  U->>U: run the staged shell and brain with --check: each must exit 82 within 30 s
  U->>U: copy the old pair to Kumochi.previous, then replace by renames
  U->>S: once the old shell has gone: start kumochi.exe --after-update, whatever happened
```

- **The shell's first act** (`startup::installing`) is two looks. Is `updates/install.lock`
  held? Then Setup is at work and opens Kumochi again itself, so this start ends at once,
  in every copy. Does a folder in `updates/` hold `Setup.exe`? If not, nothing else happens,
  so a start with nothing to install costs one open and one directory read. If so, it runs
  the brain beside it with `--install-update` and ends when that exits with 81
  (`UPDATE_INSTALLING`). It waits 30 s (`UPDATE_INSTALL_WAIT`) for that answer, ends a brain
  that is still running then, and opens as usual unless the lock is held. The shell decides
  nothing and has no hashing or signature code. A copy without an update source asks no
  brain. A whole file that can't be installed now (the switch is off, or it was tried
  twice) still costs that one-shot at every start until an answer removes it.
- **The brain's one-shot** (`update::install`) is the moment of use, so it asks everything
  again: no brain has the profile (its lock), no erase is owed, the switch is on unless the
  person pressed Restart to update (`--install-update now`), the signed offer still stands
  (`offered`), the file has the size and SHA-256 it names, read from the handle that stays
  open until Setup runs, and the installer was started for this file fewer than twice. The
  try is saved before Setup starts, so an installer that keeps ending badly can't run at
  every start. Setup is started as `/S /UPDATE /D=<the brain's own folder>`.
- **Delete everything comes first.** While an erase is owed, or its marker can't be read,
  the one-shot starts nothing and counts no try: the start that follows finishes the erase,
  which removes `updates/` with the rest.
- **One owner until Setup ends.** Before it counts the try, the one-shot opens
  `updates/install.lock` for itself alone and hands it to Setup as its input. Setup takes
  the handle out of what its own children inherit, so neither check nor the Kumochi it opens
  again has it, and the lock is held exactly as long as Setup lives, also if Setup crashes
  or is ended while a check hangs. While it is held a second one-shot counts no try and
  starts nothing, a start ends quietly, and the brain's uninstall stops as it does for an
  open Kumochi. Only the new brain's one-shot that Setup runs at its end writes a count
  while the lock is held: it counts its own file as installed, below. A look at the lock (the
  shell's and the uninstall's) takes it for a moment when it is free, and unlocks it before
  closing the file, as every lock's owner does: on the Mac a child started at that moment
  shares the open file until its exec, and would keep the lock past the close.
- **Setup's update mode** (`/UPDATE`) makes no new copy: without this copy's install record
  it stops. It waits up to 15 s for both programs to close, then runs the staged shell and
  the staged brain with `--check`, and each must exit with 82 (`CHECK_OK`) within 30 s. The
  shell answers as soon as it loads, which shows no more than that. The brain also opens the
  profile's store read-only and refuses one whose schema is newer than it knows. Any other
  answer, and nothing is replaced; a program that hasn't answered in time is ended first,
  and Windows shows no box of its own for one that can't load or that crashes. The pair it
  replaces is first copied to `Kumochi.previous` beside the new one, while still in its
  place, so the programs' places are never empty. A link under that name stops the update,
  a link in place of either kept file is removed as itself and never written through, and
  the uninstaller removes the two files and the folder under the same rule. The programs
  are then replaced one at a time, the brain last. If one can't be, Setup puts the shell it
  kept back, so the pair that opens next is one build. Each of these renames is tried for
  3 s, and Setup exits with 3 when the kept shell couldn't be put back ([release.md](release.md)).
  Everything else is Setup's own update ([release.md](release.md)): the Run value, a removed
  shortcut and the profile are left alone.
- **Setup tries to open Kumochi again however it ended**, with `--after-update`, once the
  shell that asked has gone or its 15 s are over: also when Setup stops before it staged
  anything. That start installs nothing, so a version whose install failed is tried again at
  a later start and not in a loop. After two starts of its installer a file is left alone,
  and the next version installs as usual. An update that was refused after the old pair was
  copied leaves that copy in `Kumochi.previous`.
- **An update cut off between the renames**, by a power cut or an ended Setup, can leave a
  new shell beside an old brain, which refuse each other at the handshake
  ([release.md](release.md)). When the automatic install is on and the file has a try left,
  the next start repairs it: the new shell asks the old brain's one-shot, which starts Setup
  again. Otherwise the shell finds that two brains it started itself, one after the other,
  are another build (`Refusal::MixedPair`). Retry would start the same brain, so none is
  offered. Windows' own box says "The last update didn't finish. Run Kumochi Setup again to
  repair it. Your chats and settings stay. Choose OK to open the download page.", and
  Kumochi quits whatever is chosen. The repairing Setup copies the mixed pair over the one
  kept before. So `--install-update`, `now` and 81 never change, and neither do `--check`,
  82 and `--after-update`, which a later version's Setup gives this version's programs.
- **Restart to update** (About, and the tray menu right above Quit, both only while
  `UpdateView::installs`) asks first, every time and whatever Quit's own warning is set
  to: a message that isn't sent won't be kept, and a task that works stops. On Restart it
  sends `ControlToBrain::RestartToUpdate` and then quits as Quit does. The brain keeps the
  request for the Quit that follows on that connection, also when it reads it only as the
  connection ends; a new connection clears it. Once it has quit and the shell has gone, its
  last act starts a fresh shell with `--update-now`, whose first act asks the one-shot with
  `now`. If the install can't start, that shell opens as usual. If that Quit can't be
  settled, Kumochi stays closed and the next start installs.
- **A press that didn't install isn't tried again at once.** With the automatic install on,
  the one-shot leaves the empty file `updates/pressed` before a pressed installer runs and
  removes it once that ran. A start that finds it removes it and installs nothing by itself,
  so one press never uses both tries in a row, and the other try is a later start's.
- **A file that was installed isn't installed again by itself.** A copy of exactly the
  version its offer names is what that file installs, so its one-shot installs nothing and
  uses up the file's tries, with the switch on or off, and also when the person installed
  that version by hand. A copy above the offered version skipped that file and counts
  nothing. On Windows Setup runs the new brain's one-shot once after an update that went
  through, before it opens Kumochi; on the Mac the new app's first start does. The count
  stays while an answer names that file, also in the copy it installed. So when a person
  puts the version before it back by hand, that copy doesn't bring the newer one back at its
  first start: About says it will wait for the next version, and installing the newer one
  again is the person's to do by hand.
- **That count is best effort.** Kumochi opens all the same when the one-shot Setup runs is
  ended at its 30 s, can't take the profile or can't save the count, and nothing makes up
  for it later. The version before it, put back by hand, may then install the file once
  more, with the try that was left.
- **What About says** when a try left this copy as it is: "Kumochi couldn't install 1.1.0.
  You're still on 1.0.0, and nothing of yours was changed.", then "It tries again the next
  time Kumochi starts." after the first try and "It will wait for the next version." after
  the second, when Restart to update is no longer offered.
- **Not built yet:** going back to the copy that was kept, on either system.

### On the Mac

The same first act, the same one-shot with the same checks, tries and 30 s, and the same
`updates/install.lock`. Only the last step differs: no installer runs, the one-shot puts the
new app in the old one's place itself, and the shell that asked opens it.

```mermaid
sequenceDiagram
  participant S as shell (Kumochi.app)
  participant B as brain one-shot (the app's own, --install-update)
  S->>S: no brain yet: is a whole download in updates/?
  S->>B: run it and wait for its exit code
  B->>B: note which folder is at the app's place
  B->>B: the profile's custody, no erase owed, the switch, the signed offer, tries left
  B->>B: open app.zip, read its size and SHA-256 from that handle, count the try
  B->>B: empty .ai.kumochi.shell.update beside the app, unpack into it from the open handle
  B->>B: the copy is sealed by this brain's team and opens on this macOS, and its brain answers --check with 82
  B->>B: the folder at the app's place is still the one noted: exchange the copy and it in one step
  B->>B: keep the old app as .ai.kumochi.shell.previous/app
  B-->>S: exit 81
  S-->>S: open the app again once this process has ended, and exit
```

- **Beside the app, hidden, never `.app`.** The copy is unpacked into `.<identifier>.update`
  in the app's own folder, so the exchange stays on one disk, and the old app is kept in
  `.<identifier>.previous`. The identifier is the edition's shell's (`ai.kumochi.shell`), not
  the app's name, which a person can change. These names and `.<identifier>.probe` are
  Kumochi's: it empties them, and leaves every other folder beside the app alone. In both
  the app is named `app`: under an `.app` name in a folder that shows, macOS would find a
  second Kumochi and could open the old one. Each install first removes what an earlier one
  left in the update folder, so a one-shot that was ended while it unpacked leaves only that
  folder, which nothing else reads.
- **Unpacked from the handle that was hashed.** `ditto` reads the open file as its input
  (`/dev/fd/0`), never a path, so no other file can take its place between the hash and the
  unpacking. On the Mac an open handle doesn't keep a program of the same account from
  changing that file's bytes in that moment; the seal that is checked next keeps other code
  out. The archive must hold one folder and nothing beside it.
- **What may take the app's place.** The unpacked app must be sealed, nested code and every
  architecture included, by the team and the kind of certificate that signed the running
  brain, under the shell's identifier (`AppleSigner::sealed_as_own`, asked without the
  network). Its `LSMinimumSystemVersion` must be there and not above this macOS: macOS
  doesn't open an app below that, though its programs still run when started by path, so
  the next check can't tell. Then its brain must answer `--check` with 82, as on Windows.
  The new shell isn't started for a check: the seal covers it. Unpacking and the check each
  get a third of the 30 s.
- **One step.** `renameatx_np` with `RENAME_SWAP` exchanges the two folders, so the app's
  name always leads to a whole app and nothing is ever written into a signed app. Until that
  step the installed app is untouched, and a try that fails removes what it unpacked. A power
  cut during an install wasn't tried.
- **Only the app it decided for.** Two accounts can share one app and hold different
  downloads, and nothing locks between them. So the one-shot notes the device and number of
  the folder at the app's place as its first act and looks again right before the exchange.
  If another folder is there by then, another install was faster: the try ends, and the app
  that is there stays.
- **Where that can't work, nothing is fetched.** The exchange needs APFS, a folder this
  account can write and an app it may write itself. Before a download the brain asks for
  that right and tries the exchange with two empty folders beside the app (`can_install`). An
  app on another kind of disk, in a folder it can't write, put there by another account, or
  in the read-only place macOS runs a downloaded copy from until it is moved, gets `NoPlace`,
  and About says: "Kumochi can't update itself from this folder. Move it to your
  Applications folder and open it again, or get the latest version below.", with the link to
  the download page under it.
- **Why a try failed** is in the brain's log, which this one-shot opens unless an erase is
  owed: one word for the step it stopped at (`unpack`, `seal`, `system`, `check` or
  `exchange`), and never a path.
- **Opening again is the shell's.** After 81 the shell asks for the app to be opened once this
  process has ended, with the arguments it was started with itself, and exits. The brain
  starts nothing on the Mac.
- **Restart to update** quits as on Windows. Once the Quit has finished and the brain has
  gone, the shell itself runs the one-shot with `now`, and then opens the app again whether
  it was replaced or not. The quit's 15 s would end the shell in the middle of that, so the
  backstop gets a new end when the install begins: the one-shot's 30 s and 2 s more.
- **A start's one-shot that is ended at its 30 s right after the exchange** leaves the new
  app in place and the old shell going on. That shell then starts the new brain, which is
  another build, and says "Can't reach Kumochi's background process." until the person quits
  and opens Kumochi again.
- **Another account's Kumochi** that runs from the same app while it is replaced keeps
  running the old one, and must quit and open again to use the new one.
- **A new app whose shell can't begin its start** never runs the one-shot that counts its
  file as installed. A version before it that a person puts back by hand then installs that
  file once more, as its second try, and stops there.

## What a release owes the copies before it

An answer names one version, and every copy below it is offered that version directly: a copy
that missed 1.1 goes straight to 1.2. The answer has no "only from this version on" field, and
one added later would be ignored by the copies already installed. So the rule is the release's:
from the first beta on, a published release opens the profile of every release that can update
to it, betas included, not only the one before it.

The install's own check is the safety net. Before anything is replaced, the new programs are
started once with `--check`: the new brain refuses a store newer than it knows, and a program
that can't load on a system too old for it gives no answer at all. A copy that is refused
stays as it is.

## Making and checking one

```console
cargo xtask update-answer make <new-file> <version> <serial> <notes-url>
                               (--after <published-answer> | --first) --models <file>
                               [<system>=<file>=<url>]...
cargo xtask update-answer models <new-file> <published-answer> <file>
cargo xtask update-answer make --rehearsal <new-file> <version> <serial> <notes-url>
                               [--after <published-answer>] [--models <file>]
                               [<system>=<file>=<url>]...
cargo xtask update-answer check [--rehearsal] <answer> <running-version> [<system>=<file>]...
cargo xtask update-answer public
cargo xtask update-answer new-half
```

`make` measures each file's size and SHA-256, takes the model IDs from a file with one ID a line,
signs, reads its own answer back as a copy would and writes it as a new file. It prints one
line, `<new-file>: Kumochi <version> serial <n>`. It refuses an address that isn't `https://`
with a host, a system listed twice, an answer over 64 KiB and an output that exists, and a
refusal writes nothing.

**An answer for Kumochi** needs more, because every installed copy acts on it:

- `<version>` matches the checkout, prerelease part included, for `--first` and
  for any offer with files. With `--after` and no files it must instead match the
  authenticated published answer, even if the checkout already has a newer version.
- `<serial>` is one above the serial of `--after <published-answer>`, the answer copies fetch
  now, which a key of Kumochi must have signed. With `--first` it is 1. A serial that went
  out can't be taken back, so the task never accepts another one.
- `--models <file>` is always given. Empty means built-ins only. The release uses
  `.github/release-models.txt`. The brain's catalog test requires each built-in there unless
  explicitly named in `WITHDRAWN` in `connections/anthropic/models_tests.rs`.
- `<system>` is `windows-x86_64` or `macos-aarch64`, and the answer names a file for both or
  for neither, so a system that was forgotten isn't signed without a word.

**Taking a version back** is an answer made from `main` with that version's own number, the
next serial, the published answer's model list and no file. A copy that reads
the withdrawal removes its cached download. Until then it can still install the
download on restart. Copies already on that version stay there until a higher version is out.

**Changing only the models.** `models` takes the published answer, which a key of Kumochi must have
signed, and replaces its list with the one in `<file>`. The serial is the next one, and the version,
page and files stay as they were signed, whatever version the checkout has. It refuses an answer
without files, an empty list and one that names the same models. [How a model is added or
withdrawn](release.md#publish-the-verified-draft).

**The secret key** is 192 lowercase hex digits: the Ed25519 seed, 64 digits, then the SLH-DSA
secret key as FIPS 205 writes one, 128. It is given in `KUMOCHI_UPDATE_KEY` or,
when that isn't set, on the first line of piped input. It is never an argument, which other
programs on the computer can read, and the task never prints it or repeats it in an error.
Without the variable the task reads no terminal, which would show a typed key and keep it
in its scrollback: it stops and says so. A variable that is set wins over piped input, also
when it is empty.

`cargo xtask` builds before it runs, and a build passes its environment to every build script
and macro. So a real key is never given to `cargo`: the task is built first, without the key,
and only the built program gets it.

```console
set +x +a; unset KEY KUMOCHI_UPDATE_KEY
cargo build --locked -p xtask
read -rs KEY; printf '%s\n' "$KEY" | target/debug/xtask update-answer public; unset KEY
```

The first line matters in a shell that was used before: tracing would print the key, a variable
that was exported once stays exported when it is read into again, and a `KUMOCHI_UPDATE_KEY` left
set would reach the build.

The task hides the key from everything it prints. It doesn't erase it from its own memory, which
lasts only until the task ends, right after it has signed or printed.

A workflow does the same in two steps, with the variable set only in the second, which runs
`target/debug/xtask update-answer make …` and compiles nothing.

`public` prints the two public halves of that key, the Ed25519 one and then the SLH-DSA one, as
`constants.rs` lists an update key. Either of Kumochi's keys signs, and the task doesn't know
which is in use. An answer signed with any other key, or with halves of both, is refused before
it is written, since no copy would take it.

`new-half` writes a new SLH-DSA secret key from the system's random numbers, as 128 digits: the
second part of a secret key, after an Ed25519 seed of 32 random bytes. It writes the key nowhere
else, and it stops when its output is a terminal, which would show the key: a pipe or a shell
variable catches it. It can't tell a file or a log from a pipe, so where the output goes is the
caller's care.

**A key is tried when it is loaded.** An SLH-DSA secret key carries its public half in its last
64 digits, and reading it recomputes nothing. One whose first 32 digits changed since it was made
would still name the right half and sign what no copy takes. So the task signs once with the key
it is given and checks the result against that half, and `public` and `make` stop on a key
that fails. The trial shows that the key signs for the half it names, not that every digit is as
it was made: the next 32 digits only vary a signature, and a change there passes. Whether a
saved copy is whole is shown by comparing it with the original, digit for digit.

**Changing from one key to the other.** Losing either half of a key's secret retires that key.

- The key that signed the published answer stays in `constants.rs` until an answer signed by the
  other key is out. `make --after` reads the published answer with the checkout's own keys and
  refuses one whose signer it doesn't list, and the workflow never falls back to `--first`.
- Only a release after that may replace the lost key with a new one. The older key keeps
  signing: a copy from before the change knows only the keys it was built with, and copies skip
  releases.
- With no key left that copies already trust, no copy updates by itself. People install the next
  version by hand from the release page.

**What the task doesn't check** is the release workflow's. It makes no network call and
doesn't look into a file. The workflow reads the published answer from the `updates` branch
at a commit, not through the address, and never falls back to `--first` when that fails. It
sees that each file can be reached, is the build for its system with the answer's version
inside, is no larger than a copy downloads, and is on a host the copies accept.

With `--rehearsal` the answer is for `Kumochi Gate`, signed with the first stand-in key, and
only the first paragraph's rules apply. `--after` works there too, with the next serial.

`check` reads an answer as a fresh profile would: for Kumochi, or for Kumochi Gate with
`--rehearsal`. It prints the version, the serial, the number of models and, for each system,
whether a copy running `<running-version>` would be offered the file. It fails when no key of
that edition signed the answer, and when a file given isn't the one the answer names.

The task is the release's: it is what writes the answer that goes out with a version, and what
the installer check will use to rehearse an update.
