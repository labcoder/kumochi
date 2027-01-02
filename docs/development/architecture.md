# Architecture

How Kumochi works inside. This page is the map. Each module has its own page under `docs/development/` with the detail. The full design record lives outside the repo.

The [glossary](glossary.md) maps user-facing words to code and protocol terms.

## The two processes

Kumochi is a **shell** built on NativeShell and a headless **brain**. The shell owns everything you touch, see and hear. The brain owns history, models and authority. The brain keeps its helpers in a Windows Job Object, so a brain crash never leaves them running.

```mermaid
flowchart LR
  subgraph Shell["kumochi.exe (NativeShell)"]
    In["Shortcut and Esc<br/>Raw Input"]
    Au["Mic and speakers<br/>played-sample clock"]
    Co["Conductor"]
    Pr["Overlay, panels<br/>2D and 3D presenter"]
  end
  subgraph Brain["kumochid.exe (headless, tokio)"]
    Core["Core loop"]
    Disp["Dispatcher and ledger"]
    Store[("SQLite + FTS5")]
    Voice["Parakeet, Phonon"]
    Conn["Connections"]
  end
  subgraph Job["Job Object"]
    Scr["kumochid --screen"]
    CC["claude (one per question,<br/>in its own run job)"]
    Br["kumochid --mcp-bridge"]
  end
  Shell <-->|"control pipe + data pipe"| Brain
  Core --> Scr
  Core --> CC
  CC --> Br
  Br -->|"run-bound capability"| Disp
  Conn -->|HTTPS| Cloud["ChatGPT, Anthropic, GitHub"]
```

| Process | Owns |
|---|---|
| Shell | The shortcut, Esc, microphone, speakers and their clock, the overlay and panels, scene layout and painting |
| Brain | Runs, the tool dispatcher, connections and credentials, the store, scene validation, local text recognition for named marks, voice models, the Job Object |
| Screen worker | Screen capture, UI Automation and image encoding. It's killable, because a stuck UIA provider can't be stopped any other way |
| Claude Code | The user's own Claude Code, started fresh for each question in its own nested run job, restricted to Kumochi's tools. Ending a question terminates that run job only |

Both processes log through `tracing` to the `Kumochi\logs` folder in the local application data root (`Kumochi Dev` for debug builds), one file per process per day, kept for seven days. Content is never logged. Each process may also keep one [fatal panic record](logging.md). A shell started by hand finds a running brain through a rotating instance capability in Windows Credential Manager.

Each crate resolves its data folder behind its own `platform` interface, and on Windows the
shell and the brain ask one resolver in `kumochi-storage`. An ordinary release build keeps each
row's route: the store, logs, voice models, session lock, settings and the shell read
`LOCALAPPDATA` or `APPDATA` and require an absolute path, so missing, empty or relative values
never put data under the working directory, and the Claude Code base reads the
Known Folder. It never reads the override variables.

Gate-identity and debug builds take one root pair from one source, so a run can't land in the
real profile by accident:

```mermaid
flowchart TD
    A{KUMOCHI_GATE_LOCALAPPDATA and KUMOCHI_GATE_APPDATA} -->|both set| B[Each half exists on a drive, strictly below the canonical Local AppData, halves apart]
    A -->|one set| X[Refused: InvalidOverride]
    A -->|neither| C{LOCALAPPDATA or APPDATA set and unlike its Known Folder?}
    C -->|yes| Y[Refused: OldDriver]
    C -->|no| K[Both Known Folders]
    B -->|no| X
    B -->|yes| D[Hold both roots' chains for the process's life]
    D --> E[Checked create of the product folders and logs, each existing one held to the product-folder check]
    E --> F[Refuse a linked, hard-linked or non-file store, authority, SQLite side file, session.lock, config.toml or log]
    F --> G[Writers open the admitted paths]
```

With the pair set, `LOCALAPPDATA` and `APPDATA` are ignored. The canonical containment check is
only an early refusal; admission holds the chain of each half as spelled, so a junction or link
on it refuses at its own component, and nothing is created at its target. The first row a
process resolves admits the pair, which in every process is the log folder, before its first
write. The shell checks its instance lock the same way before it opens it. The Claude Code
folder and the voice models use checked creation under a held parent; the Claude Code base
holds its parent's chain while it creates the product folder, in every build.
An existing local or roaming product folder, and the
logs folder, must also be a folder and pass the product-folder check below: no one untrusted may add to them or
inherit write on what's made in them. Both halves pass before the logs folder is made under the
local one. A refusal ends startup with the fixed data-root error.

The chain check itself (`hold_chain`, the checked create and the checks they're built from)
lives in `kumochi-storage`'s Windows module, shared by the shell and the brain, beside the
markers, private trees, deletion and model storage built on it. It refuses a folder whose
integrity label is below medium or lacks no-write-up. The handle's final path must match
the requested drive path. Only the plain requested path treats `/` like `\`; Windows' verbatim
result does not. The brain's session lock uses the same local data root. It is the profile's one
writer lock: the brain takes it before it opens the store and holds it for its whole run.

A folder on the chain is also refused when anyone but this user, SYSTEM, Administrators or
`TrustedInstaller` may rename or delete it, add files to it, delete what's in it, write its
attributes or change its permissions or owner. A volume's root answers to a shorter list: only
deleting what's in it, changing its permissions and taking its ownership refuse. Every caller's
promise rests on each name staying bound to the folder that was checked, and at a root the other
rights can't rebind one: a root can't be renamed or removed, a new entry takes nothing from one
already there, and a junction, a symbolic link or case sensitivity needs an empty folder. Windows
Sandbox's `C:\` gives signed-in users Modify on its root, so such a root passes for every caller
alike. A root others fully control still refuses, and so does a folder below the root that
inherits its rights: that one can be renamed. The root's owner, label, reparse point and final
path are checked like any other folder's. When the start gate's chain refuses, the detached
brain exits 78 and the shell names the folder it stops at ([processes.md](processes.md), "Folder
refused").

The ordinary shell asks its instance-lock owner to acquire the lock. Windows holds one lock
per session until exit, named `<SHELL_LOCK>-<session id>.lock` in the existing data folder.

macOS has no Windows-style session ID. Its lock is per user and product identity:
`~/Library/Application Support/<DATA_DIR>/<SHELL_LOCK>.lock` (`kumochi-dev-shell.lock` for Dev).
The file is mode `0600` and is locked exclusively without waiting. The file stays in place:
dropping the lock owner unlocks before closing, so the lock is free when the drop returns even
while a forked child still holds a copy of the descriptor, and exiting the process releases it
too. Platforms without an
admitted lock target still refuse before opening a file, with no fallback location.

Every first write to a product folder goes through one check: the Shell's instance lock and
log, every Brain process's log and lock, the Claude Code folder, and the
settings folder, which settings also check before they're read. It creates any missing parent as
an ordinary folder, then the product folder owner-only. An existing folder is checked, not
repaired. On Windows, it must be a plain folder with a trusted owner and no write access for
untrusted principals, including inheritable write access. On Unix, creation requests mode
`0700` and the final component is opened without following links. The held directory must
belong to the effective user or root and lack group or other write bits. macOS also applies
its existing ACL inspection; Linux requires the default POSIX ACL to be absent. The Unix
check doesn't hold the parent chain or set the permissions of files made inside the folder.

Detached brain startup acquires both pipes before touching the store. It takes the profile's
writer lock, then opens and recovers the store, loads settings, starts accounts, and builds the Brain. It retries any interrupted
voice model removals before creating the helpers' Job Object, then starts the optional workers.
The mode check before the removal pass and the Claude Code setting read the running mode, so a
mode without containment removes nothing. Startup crosses four checkpoints: after the opened
state, after accounts, after the Brain and after the Job. Detached passes a no-op at each. A
parent-bound start makes one commit claim and then passes a fence at each
checkpoint. The watch thread latches the parent's loss in an atomic gate before it publishes,
so a claim that comes after a loss fails, and a fence refuses once a loss or a closed watch is
visible. Each passed checkpoint admits the work up to the next one; the fences owed inside the
helpers' Job and worker starts come with containment. A loss during admitted work lets it
finish, and the next fence refuses with the same unwind as an error there.
Both modes run the stages through one owner of what has started. Started accounts stay there
until the Brain takes them, and a failed `Brain::new` hands them back. Detached drops whatever
started, as before. The parent-bound root settles it instead. With no Brain, it
closes the accounts, which waits for the credential thread to let the vault go, then drops the
raw store, recorded Unconfirmed because no receipt confirms that drop; so is a store an open
acquired before it failed. A refused or panicked startup load returns only after the credential
thread has let the vault go, so no worker outlives a failed start unseen. Then it settles the
instance attempt, drops custody, and only then ends the process services that its injected
prerequisites start after the claim. This build's prerequisites are never ready.
Only then does it publish the instance capability and serve the shell. The lifecycle owner
keeps the pipes alive through teardown. Before capability publication, a failure drops the
resources that started without entering graceful shutdown. The store and credential workers
each keep a reference to the writer lock until they finish, and so does each settings write,
including one the removal pass starts, until its blocking write returns or panics. So neither a
failed start nor a close that stopped waiting releases it while a writer still runs. After
serving, it quits or closes the Brain, shuts down the Job off the async thread, and deletes the
capability in that order. Quit and close each box their shutdown future once so the Brain's
owned state does not enlarge every caller's async frame.

Each of those steps reports what it was seen to do: Confirmed when an explicit success was
observed before its deadline, Late when it was observed at or after it, Failed on an error, a
refusal, a panic or a closed sender, and Outstanding when the deadline passed first. Success is
timed by when it's observed, because a wait that was already ready returns it even past the
deadline. The Brain reports the store's close receipt (SQLite closed, not its helpers joined or
the lock released); the settings writes owed from the start of shutdown, graded by their last
save, where a later save cannot clear a refusal; Claude Code's lane; and the accounts,
whose credential job is still waited for past the deadline and then reads Late, and which are
Failed when an issued set was held after a refused save or a GitHub save or rotation was left
unfinished or ended in an error while closing.
The Job's shutdown and the capability's deletion have no deadline, so they're only Confirmed or
Failed. Nothing reads these yet: Detached keeps the result of serving as its exit status, so an
incomplete Quit or any stage short of Confirmed doesn't change it. A parent-bound exit requires
every stage Confirmed after a complete Quit (see below).

### Parent-bound startup

`run_parent_bound` takes one 10-second admission clock before its first bootstrap action, then
hardens the process, adopts the inherited pair and arms the parent watch. Admission, the stages
and serving run on one current-thread runtime through one `Root`, which owns the stages, the
instance attempt and the process services. The parent watch drops only after that runtime has.

Admission checks this process's own entitlements before it takes custody, in every start mode. A
build that isn't signed for this edition's instance item, as an unsigned or ad hoc one, is
`Refused` (76) without looking up, making or locking a folder, even while another brain holds
custody. The shell checks its own the same way before it starts a brain ([ipc](ipc.md)).

Custody is the profile's one writer lock for a parent-bound start. On macOS, acquiring it admits
the Support folder, opens or privately creates the product folder, locks `session.lock` on the
descriptor it opened, and only then makes the held lock, which carries the absolute product path
it walked, so nothing resolves Application Support a second time and no lock pairs with another
folder. Only custody lends that lock: a lent `SessionLock` shares it and takes its data folder and
its authority from the lock's own path. `open` runs on
the loan and takes no lock of its own, which would be Busy against custody's. The store, the
settings and the authority all come from that path, with Detached's existing-or-create store
handling, a missing authority created, and the same conservative `acquired` marking. The stages
and their workers hold loans, and the instance attempt holds custody itself, so the lock releases
only after the stages have dropped and the item has settled. On macOS `open` first holds the
store in that folder ("The held store", below), so the store follows the folder custody holds,
not its pathname, if the folder is moved or replaced. A fixture's token custody lends nothing, so
its fixture opens a scratch profile instead.

Normal custody reopens any product folder of this edition that storage admits, an earlier run's or
one it creates, as Windows does (OSC-1639, reversing r3's fresh-only rule). Admission is the
same whoever made the folder, including one raced in between the lookup and `mkdirat`: this
user's, private, no access-granting ACL, not a link, on the anchor's volume, and never repaired. A refusal there
is `CustodyError::Untrusted`, which the brain exits with as 78 (`BRAIN_EXIT_FOLDER_UNTRUSTED`), not
the general refusal's 76, so the shell can say why; it comes before any lock leaf is opened and
before the item is published. The lock is the only liveness signal: a live holder is `Busy`, and
a leftover lock file whose holder is gone means nothing. What's inside belongs to the store, the
authority and the settings: a newer schema or a mid-purge store refuses through the open, a crash
recovers, settings that don't parse fall back to read-only defaults, and credentials stay fenced by
the authority's custody tag. A copy with different custody keeps its history but can't use the
original credentials. Moving the same authority back under the same anchor isn't a copy.

The isolated parent-bound recovery test exits its fixture child after committing an active run
and a pending generation, without dropping either SQLite connection. The next normal open must
keep the committed event, fail the run with `crash`, and retire the pending generation. This
tests process loss, not power loss; the credential store and instance item are fakes.

A same-user writer between runs isn't detected, as on Windows. Custody's held chain is its record
of the root for the run: `open` and settlement inspect each held folder again by its descriptor,
the way the acquisition's walk did (the same object, named by its name in its parent with no link,
the private ones still private), whichever run made it. A same-user window stays between `mkdirat`
and the `openat` that holds the new folder: the held descriptor is what's checked from then on,
and what the store opens through.

### The held store

On macOS a parent-bound brain's store lives in the folder whose lock custody holds, for the life of
the process, even if that folder is moved or another is made at its name
(`brain/src/platform/macos/held_store.rs`). Storage lends the brain a duplicate of the product
folder's descriptor (`AdmittedLock::lend_product`), and `open` binds it before SQLite's first call.
One resolver serves two funnels:

- **SQLite's call table.** The bundled SQLite (3.54.1) reaches files through a process-wide table
  of replaceable calls. The binding replaces `open`, `access`, `stat`, `lstat`, `unlink`,
  `openDirectory`, `readlink`, `mkdir` and `rmdir`, and makes `unix-posix` the default VFS, which
  picks its locks without a pathname `statfs`. So every connection that names no VFS is held,
  side connections and the authority's included, and so are `-journal`, `-wal` and `-shm`. A folder
  sync after a create or delete gets a duplicate of the held folder.
- **The store's own file operations**, the `platform` functions the store calls for presence,
  length, removal (the background leftover sweep included), adoption's exclusive create,
  publish, flush and confirm, and the purge's link, flush, rename, removal and WAL check.
  The [purge](store.md) also measures space through the held folder. The store thread checks
  custody before swapping so a changed folder defers replacement. A move racing that check
  can never redirect file operations into another profile.

Both resolve a path only if its folder is exactly the product path custody walked and its last
name is one the store or the authority uses (`store::held_names`, built from the purge's own
list): then they act on that name in the held folder and follow no link. Any other path refuses
and makes nothing; `/dev/urandom` and `/dev/null` pass through. There's no pathname fallback.
SQLite `lstat`s the folders above the product folder as it canonicalizes a path; those pass
through read-only, and a link among them makes the path refuse. The store makes no folder under
a hold, and the authority's custody requires its folder to be the held one. SQLite's temp files
refuse too, so every connection keeps its temp store in memory, and a statement that would spill
works there instead of failing.

The install is all or nothing: a different SQLite version or call table, a call that doesn't set
or read back, or a default that isn't `unix-posix` puts back the prior calls and default VFS, and
the start refuses. After the store's first open, `open` checks that the `open` hook served the
store's file and that it is still the held folder's: that shows the hold is live for that open,
not for every operation, which each have their own test. A process binds once: a second binding
refuses, and only tests, which start twice on one folder, may bind the same folder again. None
of the store's own operations opens and closes a file a connection has open, since on macOS that
drops every lock the process holds on it; a test keeps another process locked out after them.
Each bound test runs in its own process.
On Windows the purge's routing changes two things: its clean copy is flushed with `flush_file`,
which waits out a scanner's hold for up to about a second, and its WAL check reads the entry
itself, so a link at the WAL name, even a dangling one, blocks the swap.

```mermaid
flowchart TD
  admit["admit: fence, entitlement, custody, marker probe, fence, item, READY,<br/>handshake, greeting, fence, claim"]
  stage["stage: fence, ready, fence, erase gate,<br/>preflight, live check, log, fence, open, accounts, Brain, containment"]
  serve["serve: ShellTuning, then both legs"]
  settle["settle: quit or close, the helpers, the legs,<br/>the item, custody, then the log off the dispatcher"]
  admit --> stage --> serve --> settle
  admit -- refused --> settle
  stage -- refused --> settle
```

Once the pair is authenticated and the claim committed, and before anything opens, the stage
driver runs the prerequisites' preflight with a `live` check: the parent's fence, the admission
clock, and the session's own cell, set once the live session sees either leg end or refuse. The
preflight asks it before each native call; once it says no, no further call is made, and an OS
call already in flight may finish. The driver asks it again when the preflight returns, whatever
it answered, so a session the cell records as ended during the last call, or while a latched
answer made none, is `Refused` before the next effect. The cell is the session's recorded
verdict, not a socket probe, and nothing reads the legs while the stages run. So a raw close
while the parent lives and the clock has time isn't cancellation: the scan can finish and local
state can start, and the close is first seen when serving reads the leg.

The stage driver fences and checks the clock on entry, asks the prerequisites whether they're
ready, and fences again before anything starts; each checkpoint fences too. It never starts
voice: this mode builds no models, so held speech answers NotLoaded, and only what the
prerequisites' containment allows would start. Serving writes ShellTuning only while the parent
and the same clock both pass, checked right before every poll of the writer, preferred over a
writer that is ready at the same time, and checked again after it. It then lends both legs to the runtime with
a terminal that watches the pair's cell and the parent. The root keeps the pair through
settlement and drops it after the Brain and its helpers, before the item, so the shell sees EOF
only once the Brain has settled. A refused admission, or a fatal end of serving, drops it at
once, before any cleanup is awaited. A failed tuning ends with the fatal cause the pair's cell or
the parent already holds, such as a cancelled write's refusal, and as lost only without one.
Settlement has no
admission deadline. The 5-second handshake caps sit inside the admission clock.

`AdmissionPair` is the seam between that shared driver and the platform's pair: it keys,
admits, exposes the pair's cell and serves the ordinary or maintenance connection. macOS implements it on the inherited pair; other
platforms have no pair to make one, and the tests drive the same root with a fake.

| Served, then settled | Result |
|---|---|
| Any stage short of Confirmed, a root custody no longer holds, or an incomplete Quit | `Incomplete`, over every other row |
| An authenticated Quit that completed, or a maintenance quit or handover | `Ok` |
| Lost, Fatal, Broken or Unavailable, even after a clean close | `Refused` |
| A refusal before serving | that refusal: `Unsupported`, `Busy`, `Untrusted`, `Retired`, `EraseOwed` or `Refused` |

The production prerequisites, `Ordinary`, are ready only where the support table admits
parent-bound: macOS. Everywhere else they refuse at `ready`, and the support table refuses before
that anyway. The edition is a separate, earlier check: the entry admits only the Dev and
Release identities (`admits_parent_bound`, by the one rule in `AppleIds::admitted`), so a Gate brain
exits 69 before it takes its descriptors.
On the Mac:

- `preflight` checks the names earlier builds wrote are absent from the Keychain, only after
  authentication, so an unverified caller learns nothing of the brain's credential group
  ([accounts](accounts.md)). A name that may be there answers `Busy` (75), the refusal code
  r2-r2 gives the legacy stop; it's `ParentBoundError::Busy`, never the vault's Busy. No store
  admitted answers `Refused`. Custody's root, its lock and the item exist by then, and
  settlement deletes the item; no store, authority, settings file or vault has opened. Every other
  build refuses at `ready` first.
- `clear` is the erase gate, for the product folder custody holds. A root moved from custody's
  chain refuses before any ordinary stage; if it moves after admission, settlement also fails
  the instance (70). Before READY, the initial probe reads markers through custody's held
  chain (`AdmittedLock::marker_len`), with no pathname and no descriptor lent. Under custody
  the root can't be missing. After commit the gate checks that custody is still intact.
  An owed marker sends a Normal, unscoped start into maintenance before ordinary Keychain preflight
  or the brain log. Custody lends its held folder to the worker, which has its own vault admission
  and uses the shared erase. Draw and Scoped starts refuse an owed erase with `EraseOwed` (80).
  A read that fails, a marker it can't admit, or markers for both model choices are `Refused` (76),
  never owed and never nothing owed.
- `log` installs the panic hook and starts deferred scene destruction on the calling thread, so
  the scene service runs before `open` and any intake. Then it makes or admits `logs` through the
  held chain (`AdmittedLock::open_logs`), which refuses a moved root, a link or anything unsafe
  there. It returns the logger's blocking start, which the root runs under `spawn_blocking`: it
  installs the shared admitted logger ([logging](logging.md)) as the process's subscriber and
  writes `brain started` with the build, identity and edition, as the Windows brain does. A
  refused `logs` or a logger that won't install is `Refused` (76), and nothing opens. The fence
  runs again after it, so a slow start opens no state for a shell that's gone. The root keeps the
  logger until settlement and closes it after custody, off the dispatcher, since its close joins
  the writer thread. A start whose wait was dropped closes its logger off the dispatcher too, but
  with no ordering against custody: an abandoned run never settles. Production runs the root to
  settlement.
  The shell's first touch has made its own `logs` by then, so a start refused at `clear` with
  `EraseOwed` can leave that folder and the shell's line recording 80.
- `open` runs once per process. Custody's held chain must still pass; a root moved from it, or a
  second `open`, refuses before SQLite opens. It reads the erase markers again through custody's
  loan, the same held read and the same answer as `clear`. This recheck comes after the log
  started, so an erase confirmed only here (a marker made since `clear`) ends 80 with the start
  line written. On a normal start the store, authority and settings open
  what an earlier run left. Authority admission precedes `Store::recover`. The store thread
  resumes any [history cleanup](store.md) left pending after recovery.
  Before SQLite's first call it holds the store in custody's folder (below); a store that can't be
  held, or whose first open didn't go through the hold, refuses as 76. A possible pending erase (`EraseOwed`) or a missing or zero-byte store whose old copy may remain
  (`Retired`) stops the start before SQLite, so neither leaves a store to confirm at settlement.
- `--draw-replay` refuses an existing product folder, even one raced in before exclusive creation.
  Before opening the replay or the store it also checks for both databases, their sidecars, purge
  files, settings and temporary settings. Any of those files stops the replay. The replay has
  a receipt of its own: one model request, stamped on the brain's clock and written nowhere.
  The root holds no settings file, so no model is chosen at open: the shell chooses the replay's
  model (`draw-replay`, Low, ChatGPT) with its `SetDefaultModel` settings op and sends its first
  turn once the brain answers it; until the brain has saved it, a turn finds no model and starts
  no run.
  The replay is compiled in where the brain's build script sets `cfg(draw_replay)`: a Windows
  debug or `gate-draw-replay` build, or the macOS `first-light` debug build; a const assert in
  the crate pins the alias to that rule.
- `accounts` takes the admitted authority once, without reopening it. The vault sees the
  preflight's latched answer. A valid legacy authority admits history only, not a vault.
- `containment` opens the helpers gate ([processes.md](processes.md), "The helpers lock")
  for screen and speech. The separate Claude Code host remains off. Its Normal start takes
  the profile already held by the brain, the account worker's live vault flag and the run's
  budget. It uses its own lock and guard, never the helpers' job or the Kernel-only startup.
- The engine sends within the budget the prerequisites are given. An approved Mac live check can
  pass `--live-budget=<count>` to the shell. The owned pair launch passes the validated count to
  the parent-bound brain in its arguments, not its environment, which stays empty. Responses
  and Anthropic Messages share the allowance. The dormant Claude Code host uses that same
  counter at question send, not at discovery or launch. The brain's start log records the cap, and the
  shell does not relaunch or offer Retry for a capped brain:
  a fresh brain would reset the count. An ordinary Mac launch has no cap. The detached Windows
  path still reads `KUMOCHI_LIVE_BUDGET` in debug builds. OAuth, catalog calls and local inference
  don't draw on the model-send budget. The draw replay's single run comes from its own receipt,
  not from this budget.

## Crates

```mermaid
flowchart TD
  protocol["protocol<br/>messages, ids, constants"]
  scene["scene<br/>drawing format, validator,<br/>layout, 3D geometry"]
  brain["brain<br/>bin kumochid"]
  core["shell-core<br/>what the shell knows<br/>and decides"]
  shell["shell-nsh<br/>bin kumochi-nsh"]
  render["render<br/>drawing renderer"]
  xtask["xtask<br/>bench, eval, fixtures"]
  brain --> protocol
  brain --> scene
  shell --> protocol
  shell --> scene
  shell --> core
  shell --> render
  core --> protocol
  xtask --> protocol
  xtask --> scene
  protocol --> scene
```

`scene` has no UI framework and no tokio. The shell gives it text measurement through a small trait.

`shell-nsh` (bin `kumochi-nsh`) is the app, installed as `kumochi.exe`: [shell-nsh.md](shell-nsh.md).

`render` (`kumochi-render`) is the drawing renderer the shell hosts: it builds a view's
mesh once, writes each frame as records and draws them with wgpu on Direct3D 12 into an image.
Its page: [render.md](render.md). `cargo xtask check-core` lists its
dependencies and keeps UI frameworks out of its tree, the way it holds `shell-core`; it bans a
list of other GPU crate names, checks the wgpu features it lists on Windows and Linux, and keeps
`wgpu` spelled only on the stage side; `shell-core`'s tree has none. It also lints the
renderer's stage side for paths to the scene, the presenter or the owner side; it reads
spellings, so it catches a slip and proves nothing.

`shell-core` holds what the shell knows and decides, apart from how it is drawn. No UI
framework is in its dependency tree, dev-dependencies included, so nothing in it can name
one; the shell is the crate that does. `cargo xtask check-core` holds that in CI: the core's
direct dependencies are a list in `xtask/src/check_core.rs`, so a new one is a reviewed line,
and the whole tree is searched for a framework's name.

`kumochi-svg-draw` draws a checked SVG from an answer to bounded pixels. The shell never decodes an
answer's SVG in its own process: `shell-core::svg_draw` hands the source to the
[drawing worker](processes.md#the-drawing-worker) and checks what comes back. Only SVGs shipped
with the app may be decoded in the shell: today that is the Mac menu bar icon.

`kumochi-attach-seal` is the file-to-JPEG boundary for chat attachments. It has no shell
runtime, accounts or UI, and the shell never runs it in its own process:
`shell-core::attach::seal_file` reads the picked file through one checked handle (see
[processes.md](processes.md#reading-a-picked-file)), and `seal_in_worker` hands the bytes to the
sealing worker and re-exports only what its reply carries.
It takes bytes, not paths, and the call blocks, so it never runs on the UI thread. It admits PNG, JPEG, GIF and WebP by
content, checks the 25 MiB input limit, then the 8192-pixel side limit and the 16-million-pixel
area limit on the canvas the header declares, before decoding pixels, and takes one
still: the first frame, or an animated PNG's default image, which its animation may leave out.
It composites transparency onto white, applies orientation and fits within 1568 pixels per side
(1280×720 for the Claude Code seed). It re-encodes at quality 85, with one lower-quality
retry if needed to fit 2 MiB. The result is a new JPEG in a zeroizing buffer:
source metadata (EXIF, GPS, XMP, comments) and decoder diagnostics do not leave this boundary,
and an embedded ICC profile is dropped, so the pixels are read as sRGB.

What this layer does not guarantee on its own, which is why it runs only in the sealing worker:

- **WebP lossless is not bounded by our limits.** `image-webp` builds every Huffman group an
  entropy image names, and the allocation limit does not reach it. A small file can allocate
  far beyond the limits above (an estimate from reading the source, not a measurement: about
  10 MiB of input for several GB). The same decoder runs for lossy WebP alpha. The WebP
  preflight checks only the coded VP8 sizes against the frame.
- **A codec panic or failed allocation ends the process that runs it**, so the worker, never
  the shell. Release builds use `panic = "abort"`,
  so `catch_unwind` cannot contain a panic in the codecs, and an allocation that fails aborts
  the process. Memory safety rests on the codecs, including `zune-jpeg`'s `unsafe` SIMD code.
- **Only the output is zeroized.** The decoder's copy of the input (with its EXIF), the decoded
  pixels and the resize buffers are freed without zeroing, and the worker excludes none of them
  from dumps. The shell wipes its own copies, the picked bytes and the sealed JPEG, on both
  systems and [excludes them from dumps on Windows](processes.md#reading-a-picked-file).
- **The transient memory peak is larger than the 160 MiB allocation limit.** That limit reaches
  PNG and GIF only, and PNG keeps its own 160 MiB budget besides. A 16-million-pixel 16-bit
  RGBA PNG holds the 25 MiB input, up to 160 MiB of PNG buffers and the 128 MiB decoded image,
  then an 8-bit copy, the flattened RGB copy and the resize buffers. Expect roughly 0.3 to
  0.45 GiB at the peak. This is an estimate from the codec sources, not a measurement.
- **A GIF's first frame is bounded by the allocation limit, not the area limit.** The limits
  apply to the logical screen; a first frame larger than the screen is refused only when its
  buffer exceeds the remaining allocation budget (roughly 40 million pixels).
- **A truncated JPEG is sealed as a partial picture.** The decoder runs in non-strict mode, so
  a file cut short comes out with the missing part gray instead of being refused.

On Windows the sealing worker's job caps committed memory at 512 MiB. The largest images
its test makes peaked at 187 MiB on the reference machine. The `shortcut:` comment on
`seal_to_fit` names the WebP gap the cap covers. On Mac the shell kills the
[picture helper](processes.md#the-mac-picture-helper) if its physical footprint goes over
512 MiB. It can exceed that between samples; there is no hard cap.

`kumochi-storage` groups its non-Windows code by OS family. `platform/unix/` holds POSIX
helpers the macOS adapter shares: descriptor-relative opens and looks that never follow links,
and the owner, mode and link-count checks. `platform/macos/` keeps what only Darwin has (ACLs,
the APFS volume policy, dataless files, `sysdir` and the Keychain) and the policy built on both.
Its operations build only for Windows and macOS; other systems get just its refusal,
`Untrusted`, which every target shares.

The brain groups its own platform code the same way. `platform/unix/` holds the POSIX code
that needs no Darwin call: ordinary file operations (publication, durability, free space),
`posix_spawn` process custody, the inherited pair's descriptors and hardening, and the socket
pair with its record stream (Darwin's SIGPIPE socket option is the one call behind a
`target_os` check). `platform/macos/` keeps what only Darwin has: kqueue's parent watch, the
held store's SQLite call table, ScreenCaptureKit capture, Mach-O install checks, the Keychain,
Security-framework credentials and TLS, `os_log`, the Mach clock and `sysdir` folders. Process
custody and the entry stay compiled only on the Mac: the shared `unsupported` stubs serve the
other Unix targets until a non-Mac adapter exists.

`kumochi-shell-core` groups its platform code the same way: `platform/unix/` builds on every
Unix target and holds the POSIX pieces (the capture ring, the core-dump limit and the socket
pair so far), with Darwin-only modules gated inside it - process custody, the link and the
instance adapter stay Mac-only until their Darwin calls split - while `platform/macos/` keeps
what only Darwin has (the event tap, CoreAudio capture, privacy links and VoiceOver).

The brain's `platform/protected.rs` forwards folder checks, plain holds, markers and deletion
to `kumochi-storage` on Windows and macOS. Mac model operations use storage's anchored checks
(OSC-1509). Only Windows needs `private_dir` after opening a folder; the Mac checks privacy
in `owner_only_dir`. `platform/claude.rs` adds the Mac lane's local-chain and private-tree
checks before a start. Every target refuses with storage's one `Untrusted`. Its `Unsupported` variant exists
only off Windows, for an operation with no admitted adapter, and `Untrusted::is_unsupported` asks
for it, so shared code needs no OS branch. A marker is a
`Marker` on both systems, read with `len` and deleted with `unmark`. Deletion and marker
durability still differ: macOS flushes the folder after an unmark or a deleted tree, checks the
tree's own parent chain, and stops 32 folders deep, while Windows relies on the caller's held
parent and has no bound (OSC-1506). On Windows a marker or plain file that `mark_len` or
`hold_or_create_plain` makes and whose check refuses is deleted through the handle that made it;
one already there stays.

On macOS, shell and brain use the same Application Support lookup in `kumochi-storage`.
It asks Darwin for the user-domain path, resolving any home-relative result through the
OS account, not `HOME`. The dormant Claude Code finder uses that same `account_home`
lookup for the installer location. The lookup opens and creates nothing. Callers append
or admit the product folder separately; a candidate does not authorize a write.

`kumochi_storage::admit_support` holds and inspects that folder the way `open_shell_storage`
does, creating nothing. On the held anchor, `Support::product_folder` looks up this edition's
product folder: only `ENOENT` from opening that exact name in the held folder is `Missing`, and a
folder there must pass the same private-folder checks. `open_shell_storage` starts with
`admit_support`; the product-folder lookup has no caller yet.

Linux is a build and test host for `shell-core`, not a supported runtime. Its native
IPC, process launch, credential storage, file logging, and audio entry points return
`Unsupported`. The shared tests use scripted audio and need ALSA development headers
to compile CPAL, not an audio device. The voice-stop tests can drive the real brain
coordinator in-process without native IPC or a device. Real Windows pipe and device
tests stay on Windows.

The shell's tests build the core as a dependency, without `cfg(test)`. So a test double in
the core is gated on `any(test, feature = "test-support")`, and only a dev-dependency may
turn that feature on. `check-core` fails on any other spelling of a test gate that could
switch behaviour, and when the feature reaches a normal dependency anywhere in the
workspace. One build is outside its reach: `cargo build --all-targets` resolves features
once for the whole command, so the `kumochi.exe` it writes carries the core's test support.
That has to fail safe, so test support only ever takes something away: a device becomes a
stub that reports itself unavailable, never the other way round.

Storage's test support can't fail safe that way: its pause hooks stall a protected walk or write,
and the Mac's model anchor moves where models live. With test support on, the Mac's model anchor
is only the one a test sets: before that, finding the anchor refuses `Io` rather than falling back
to the user's real Application Support, and setting it refuses a root that shares a folder with
that Support folder, resolved through links. Neither can the vendored NativeShell crates':
nsh-engine's hooks remove a Direct3D 12 device or fail a shader visual's waits, and
nsh-platform-windows's turns them on. So `kumochi-storage`, `nsh-engine` and `nsh-platform-windows` refuse
to compile `test-support` without debug assertions, and no release build can carry them, whatever
targets it selects: `cargo build --release --all-targets` fails to compile, while plain release
builds, packaging and release clippy (`--lib --bins`) select no test targets. A profile override
could turn debug assertions back on for one crate alone, so `package-windows` and `mac-bundle` also
refuse test, bench and example target selectors, read the resolved features of what they build
first, and refuse when any of those crates' `test-support` is on.
In an arm64 Mac beta, `kumochi-protocol` also checks at compile time that the
speech library feature and the running edition's speech admission agree.
The edition of the task building the bundle is not evidence about the app.

Tests that need files use the shared scratch guard in `tests/support/scratch.rs`. It creates
a new child of Temp (or of an existing trusted root for fixtures that need one), skips
occupied names, and removes its recorded child path on return or unwind. It does not
sweep old folders or follow symbolic links in the scratch tree, but removal by path
cannot distinguish a directory swapped into that path during a test. Speech fixtures
leave scratch in place if they cannot confirm child teardown.

Dev and test builds compile ten dependencies at opt-level 2: image, zune-jpeg, libsqlite3-sys,
rusqlite, serde_json, sha2, ring, memchr, postcard and base64, every version of each
(`[profile.dev.package]` in the root `Cargo.toml`). The brain's tests spend most of their CPU in
them. The workspace crates and every other dependency stay at 0, and release builds are
unchanged. CI alone runs the tests four at a time (`RUST_TEST_THREADS: 4`), because they mostly
wait on processes, pipes and deadlines; elsewhere libtest uses one thread per core. A dev or test
measurement pair whose two commits sit on either side of the commit that added that table
compares two different builds of those crates, so build both sides with the same table.

CI runs two jobs side by side. `lint` runs fmt, cargo-deny for dependency or CI configuration
changes and on every scheduled or manual run, `check-vendor`, `check-core`, `check-platform-cfg`,
clippy on the core alone without test support, and clippy on the workspace. `test` runs the workspace tests and the
vsync test. Each job restores its own cache, and only runs on main save one. The test job points
`TEMP` and `TMP` at the runner's work disk: the tests' scratch stores make many durable writes,
and the profile's temp folder on C: takes them seven to ten times slower.

`cargo xtask check-platform-cfg` keeps plain OS predicates out of product code outside
`platform.rs` and `platform/`. It scans Rust source under `crates/*/src`, skipping conventionally
named test and fixture files and items gated on tests or `test-support`. A plain predicate uses
only OS selectors (`windows`, `unix`, `target_os`, or `target_family`), not feature, debug,
or test gates. This includes plain predicates applied by a product-reachable `cfg_attr`.
The baseline counts occurrences of each predicate per file; line changes and relocating an
identical predicate within the same file do not change that count. Delete an entry when removing
its site (use `--list` to see the current inventory). CI compares against the PR base or current
`origin/main` for batch pushes so the baseline cannot grow to admit a new site.

## The brain is a game loop

The brain has a small **core loop**: a coordinator that takes events and returns effects, with no I/O of its own. Everything else is a **system** that does I/O and reports back as events.

```mermaid
flowchart LR
  subgraph Systems
    E["engines<br/>responses, anthropic, claude_code"]
    D["dispatch"]
    S["store"]
    V["voice"]
    W["screen"]
    C["connections"]
    X["context"]
    I["ipc"]
  end
  Core(("core<br/>runs, ids, budgets"))
  Systems -- "events (run id, deletion generation)" --> Core
  Core -- "effects" --> Systems
```

Every event carries its run id and the thread's deletion generation. The core drops stale ones, so a late result from a stopped run or a deleted thread changes nothing. Because the core does no I/O, the order of Esc, interruptions and deletion is tested as plain unit tests.

## A voice question, end to end (direct route: ChatGPT or the Anthropic key)

```mermaid
sequenceDiagram
  participant U as You
  participant Sh as Shell
  participant Br as Brain
  participant Sw as Screen worker
  participant M as Model
  U->>Sh: hold the shortcut
  Sh->>Sh: Listening in the same frame, mic opens
  Sh->>Br: ScreenHoldRecognized (after 300 ms)
  U->>Sh: release
  Sh->>Br: ScreenRelease, last audio, KeyUp
  Br->>Sw: capture the display under the pointer
  Sw-->>Br: one picture, the pointer's path painted on it
  Br->>Br: Parakeet transcribes on the CPU
  Br->>M: request (context, overview and optional focus crop from one capture)
  M-->>Br: text and draw-tool stream
  Br->>Br: each closed step enters the dispatcher, validates, commits
  Br->>Sh: StepCommit + speech PCM
  Sh->>Sh: prepare the step (speech plays only once it's prepared)
  Sh->>Sh: step activates on its first played sample, visible next frame
```

- **Capture happens only on a recognized hold or Include screen.** A tap or double tap never captures. The screen worker refuses any request without a ticket, and no tool can mint one.
- **Screenshots go only to the model you chose.** Kumochi holds each screenshot in memory until the reply ends and never saves it. The thread records only the send outcome, which can indicate that a screenshot may have been sent, not the screenshot itself.

## Drawings

A drawing is one tool call holding `begin`, a list of `step` records, and `end`. Each step is a sentence plus a few shapes.

Direct route shown. On Claude Code, the whole call arrives at once and its valid steps commit in order.

```mermaid
flowchart LR
  A["step closes in the stream"] --> B{"valid?"}
  B -- yes --> C["commit to the thread"]
  C --> P{"prepared within 250 ms?"}
  P -- yes --> E["speak it, show it on its first played sample"]
  P -- no --> G["mark failed, drop that drawing's queued speech"]
  B -- no --> F["stop the call, keep committed steps,<br/>mark the drawing incomplete,<br/>tell the model what was drawn"]
```

- **ChatGPT and the Anthropic key:** steps commit one by one as they stream.
- **Claude Code:** the MCP call is the authority. When it arrives, its valid steps commit in order up to the first invalid one, then play in order.
- **Nothing from an unclosed step is shown**, and speech only describes steps that already validated.
- **Speech waits for its picture.** A step's sentence plays only once the shell has prepared the step, after a wait of up to 250 ms. A step that isn't prepared by then shows as failed and is never spoken, and the rest of that drawing's queued speech is dropped.
- **Caps** are checked on expanded work before anything is allocated, and nothing is silently truncated.

A committed replacement removes its victims durably. The shell can keep only their frozen
presentation owners for up to 250 ms while preparing the successor, then select its first
nonempty sample on the same shown host. Capacity pressure releases this visual hold instead
of refusing an otherwise-fitting successor. Expiry and late failure do not restore old scenes;
fixed original-thread feedback reports when a replacement failed after removing them.

Single-card dismissal ends that overlay scene, not its run. The brain checks the selected
scene's commit and cut revisions before retiring it and releasing its paint charges. History keeps
the original drawing; further work can start a visible card with a fresh scene name.

**3D** uses a CPU depth-buffered raster into a BGRA image. No shell host paints it yet. Opaque solids write per-sample depth;
translucent polygons follow in centroid order without writing depth, which can blend intersecting
translucent geometry in the wrong order (OSC-242). Rest frames supersample edges. The scene frame
stage transforms indexed source geometry at the sampled, attachment-composed pose, culls back
faces, clips near and guard planes in f64, projects, snaps and shades into reserved raster scratch.
Every source face shares one reciprocal-depth plane across its triangles. Camera defaults target
the 3D bounds' centre; authored cameras can enter geometry, and clipping rather than a distance
clamp handles that case. The near plane includes a world-coordinate precision floor. These scene
primitives exist and scene admission charges 3D steps, but the brain refuses them at its ingress
until the shell host lands. Scene picking reads an
owned `DisplayedFrame`: ids, camera, sampled poses, geometry revision, solid-to-part handles and
the frozen logical destination/DPI/exact integer raster dimensions. Each pointer axis maps
independently; labelled geometry returns a part, unlabelled geometry blocks and background misses.
An edge neighbourhood of one internal texel can differ from an exact ray; translucent ids follow
the approximate painted order. The later host must publish the image and this entire snapshot
together at accepted paint, never on worker completion alone. A worker writes only the other
owned id buffer; failed, skipped or superseded paints leave the displayed pair unchanged.

## Esc

The shell stops first, with no round trip to the brain.

```mermaid
sequenceDiagram
  participant K as Esc
  participant Sh as Shell
  participant Br as Brain
  participant E as Engine
  K->>Sh: first Esc
  Sh->>Sh: fence the run, silence audio,<br/>keep objects that finished entering,<br/>remove objects still entering and anything not shown
  Sh->>Br: Stop (control pipe)
  Br->>Br: revoke run and its capability
  Br->>E: drop stream / kill Claude Code
  K->>Sh: second Esc
  Sh->>Sh: clear the drawing (the thread keeps it)
```

Kumochi holds Esc from other apps only while it's speaking or a drawing is on screen.

## Tools and authority

Every tool call from every engine goes through one dispatcher. A Claude Code call arrives through the stdio bridge with a capability bound to one run, and that run is fixed the moment the request arrives. A retried request with the same id is answered from the ledger and never runs twice. Filing an issue needs a complete call and your confirmation of the exact content. If GitHub's reply is lost, the action stays "unknown" unless a lookup finds exactly one match.

| Tool | Effect |
|---|---|
| `draw` | Screen |
| `search_history`, `read_history` | Read |
| `list_tasks` | Read (Kumo only) |
| `draft_issue` | Outside write, after confirmation |

## The pipes

Each connection has two owner-only named pipes on Windows or two authenticated socket pairs on
macOS, with `postcard` frames and caps checked before allocation.

| Pipe | Carries |
|---|---|
| Control | Esc and Stop, shortcut edges, run state, consent, errors, handshake |
| Data | Steps, speech audio, chat text, images and pages, under receiver credits |

The run id is the epoch. The shell drops any message from a revoked run when it applies the message, not when it arrives.

## Deleting a thread

```mermaid
flowchart LR
  A["mark deleting,<br/>generation + 1"] --> B["revoke runs,<br/>cancel jobs,<br/>kill Claude Code"]
  B --> C["delete rows, FTS,<br/>media in one transaction"]
  C --> D["checkpoint WAL"]
  D --> E["delete Claude Code's<br/>owned temp folder"]
  E --> F["done<br/>(retried until it is)"]
```

Deletion covers every copy Kumochi controls. It can't reach issues already filed or what providers keep under their own terms, and the delete dialog says so.

## Claude Code

Each question starts a fresh process:

```text
claude -p --restricted --strict-mcp-config --mcp-config <owned>
       --disable-slash-commands --tools "" --no-session-persistence ...
```

It runs with an allowlisted environment, telemetry opt-outs, and a working folder and temp folder that Kumochi owns. Its first `system:init` must list Kumochi's MCP server as connected with every tool the launch allows before any Kumochi tool can run; otherwise the question fails with one plain error. Everything else Claude Code reports may change between versions. Hooks, memory, skills and plugins rest on restricted mode and launch settings, not on that check. Kumochi never reads Claude Code's credentials.

## Rules that protect you

- Kumochi itself sends no telemetry. Network calls are limited to the accounts you set up,
  model downloads you authorize, the update check and download below, and a link preview you ask
  for by clicking "Load preview" on a link, which fetches only that page's Open Graph title and
  description from a public http(s) address. During those HTTPS handshakes, including setup, Windows and macOS may fetch
  missing certificates and trust lists. macOS may also fetch certificate status. An OS trust evaluation admitted
  before refusal or cancellation may still make those lookups without receiving credentials
  or application data from Kumochi. See [Checked HTTP and roots](accounts.md#checked-http-and-roots).
- **Update checks:** Kumochi normally asks its update address once a day whether there is a
  newer version, and also when you choose **Check for updates**. It downloads a newer version
  from GitHub's release servers. The check is the same from every copy; the download's address
  names the system. **Settings → About → Update automatically** switches both off. Copies
  built before automatic updates were turned on, and Dev or Gate builds, make no such check.
  See [Privacy](../user/privacy.md#when-kumochi-goes-online).
- Claude Code is your own program. Kumochi asks it to switch telemetry off, shows what it reports, and runs it either way.
- Secrets live only in Windows Credential Manager or the macOS Keychain, never in logs, arguments or files. The one exception: Claude Code's own files that hold its sign-in (such as `.credentials.json`, `.claude.json` and its profile store) may exist only inside Kumochi's Claude Code folder, readable by the user and SYSTEM only. Kumochi never reads, copies or relays their contents, and Disconnect and the erase remove them with the folder without invoking remote logout. On the Mac, Claude Code keeps that sign-in in the login keychain under names made from Kumochi's Claude Code folder: Kumochi checks only whether those exact entries exist, deletes them on Disconnect and erase, and never reads the secret or touches another entry.
- Prompts, transcripts and screenshots are never logged.

## Where to read next

`processes.md`, `ipc.md`, `settings.md`, [frame-rate.md](frame-rate.md), `scene.md`, [engines.md](engines.md), `store.md`, [accounts.md](accounts.md), [voice.md](voice.md), `screen.md`, [claude-code.md](claude-code.md), [onboarding.md](onboarding.md), [buttons.md](buttons.md), [permissions.md](permissions.md), [updates.md](updates.md), each added with its module.
