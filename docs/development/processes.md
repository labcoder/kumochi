# Processes, jobs and recovery

Kumochi runs as two processes. On Windows, the brain runs its helpers inside Job Objects so that
nothing in those jobs can outlive it.

Executable names come from `protocol::constants`: `kumochi.exe` and `kumochid.exe` on Windows,
`kumochi` and `kumochid` elsewhere, matching Cargo's native output. Each process resolves the
other beside its own executable, never through PATH. Only the executable names differ;
stored DEV/release namespaces are unchanged. This naming does not implement macOS process,
desktop or authenticated transport support; the lifecycle below describes Windows.

Without a native process adapter, containment and every native launch request return
`Unsupported` before creating a process or its pipes. The supervisor's injected tests still
exercise its request and retirement policy without a native child. No unmanaged child or
inherited environment is a fallback.

The brain's launch mode is a lifetime contract. Windows supports **Detached**, in which the brain
outlives its shell. **ParentBound** means the shell starts the brain with an inherited pair and
owns its lifetime; macOS supports it as the Dev and Release editions
([how they stay apart](mac-dev-bundle.md#how-the-editions-stay-apart)), never as Gate. Linux
supports neither mode. The executable
and the library's brain, parent-bound, bridge, screen and
speech entries check the same platform support table before starting anything. The executable
exits 69 for an unsupported mode without initializing logs, creating a runtime or touching app
data. The detached launcher doesn't observe that status.

Only a first argument of `--parent-bound` selects ParentBound. A macOS Dev debug brain accepts an
optional final `--live-budget=<positive count>`; a `first-light` build can also take `--draw-replay`
before that cap to serve its offline replay. Any other tail, including an empty or non-Unicode
argument, exits 64 before claiming descriptors. The route asks protocol's
`draw_admission`, the one predicate whose table holds each side's drawing rows, and Windows'
detached brain asks it for the draw mode in its environment. The Mac shell adds
`--draw-replay` only when its own `--draw-timing` was admitted
([shell-lifecycle.md](shell-lifecycle.md#the-draw-timing-flag)). In
Detached, the first argument selects the worker or diagnostic; no flag or an unknown flag starts
the normal brain. The bridge consumes one launch argument and ignores the rest; a missing or
invalid launch fails rather than starting the brain. The other workers and diagnostics ignore the
entire tail. Recognized debug diagnostics still exit 10 on a supported release build.

The detached brain logs failures to start scene destruction or the async runtime, and
`brain stopped`, with a fixed `kind` and a numeric `os_code` when available. It does not format
the underlying errors.

A ParentBound start checks, in order, the support table, the edition (Dev or Release;
Gate is refused with 69, since it has no Mac identifiers) and then descriptors 3 and 4. The executable's own platform module (`main/platform.rs`) takes them as
owned handles only when both are open, before anything else in the process can open a
descriptor, and refuses with 76 otherwise; it never closes or scans other descriptors, since the
shell spawns with `POSIX_SPAWN_CLOEXEC_DEFAULT`. The library entry, `run_parent_bound`, takes
those handles as `InheritedFds` and repeats the mode and identity checks before it reads them, so a
refused call drops them unread and the shell sees EOF. Past those checks it starts the admission
clock and hardens the process: `/` as the working folder and core dumps off, soft and hard limits
both 0. Then it adopts the pair, arms the parent watch and runs the parent-bound root
(architecture.md, "Parent-bound startup"). Before admission opens anything, and again at each
stage's fence, it peeks one byte at each pair leg without reading it: an end of stream, or any
error but would-block (an interrupted peek is retried once), means the shell closed that leg and
the start refuses. It returns a typed `ParentBoundError`, and only the
executable maps it to a code:

| Result | Exit |
|---|---|
| A clean, confirmed quit or maintenance handover | 0 |
| `Unsupported`: the mode, the Gate identity, or missing prerequisites | 69 |
| `Incomplete`: a settlement stage short of confirmed | 70 |
| `Busy`: another session holds the instance, another connection holds the history at startup, or the Mac's legacy stop | 75, `BRAIN_EXIT_BUSY`, shared with the shell |
| `Untrusted`: custody didn't admit this edition's data folder, a folder above it or its lock (not this user's, not private, a link) | 78, `BRAIN_EXIT_FOLDER_UNTRUSTED`, shared with the shell |
| `Retired`: the store is missing or empty and an old copy may remain after a purge | 79, `BRAIN_EXIT_STORE_RETIRED` |
| `EraseOwed`: a start that can't enter maintenance finds an owed erase through custody's held folder, or the ordinary open finds one only on its recheck. A Normal, unscoped Mac start that finds it at the initial gate enters maintenance instead. | 80, `BRAIN_EXIT_ERASE_OWED` |
| `Refused`: the descriptors, hardening, the parent, a process not entitled to the instance item, the pair (a leg the shell closed included), the greeting, the commit claim, a root moved from custody's chain, a store that can't be held in custody's folder or whose first open went around the hold, erase markers that can't be read or admitted, a log that can't start, or serving that ended other than by a Quit | 76 |

Detached keeps 75 for a busy profile, exits 78 when the start gate's folder chain isn't trusted, and exits 77, `BRAIN_EXIT_STORE_FULL`, when Credential
Manager refuses to publish the instance capability with os error 8 (`ERROR_NOT_ENOUGH_MEMORY`,
which `CredWriteW` returns for a full store: observed, not documented). Only the shell that started it reads that code. See
[Troubleshooting](../user/troubleshooting.md#kumochi-stops-or-wont-connect). The shell offers the tray's Retry and opens its peek with "No room in
Credential Manager." once its dock is placed. A link that stops before settings placed the dock (the usual case, since
77 only comes at start) first places the dock where it goes by default, and quits only if that placement is refused or
late. While the link is failed, store-full or busy, the dock arms only Retry and Quit: the shortcut, a hold, the peek,
the tray icon and the tray's Open and window items start nothing and show the failure's line again. The keys hear
the shortcut last read from settings, so a shell that never read any hears none ([input.md](input.md)). Off macOS every ParentBound start exits 69 at the
support check, and so does a Gate Mac build. A Dev or Release build with no pair exits 76 and touches nothing; with a pair it
goes through the parent, the item's entitlement, custody (a normal start can reopen a private root; the drawing replay must create one),
the handshake, the commit claim, the legacy preflight (75 when a name may be there)
and the parent-bound prerequisites (architecture.md, "Parent-bound startup").

Two one-shot modes of the brain start nothing and serve no shell ([updates.md](updates.md#the-install)).
`--check` exits with 82 (`CHECK_OK`) when this brain can open this computer's profile: there is
no store yet, or its schema isn't newer than this build knows. It opens the store read-only and
writes nothing into it (SQLite may leave its empty log beside it); anything else exits 1.
`--install-update`, with `now` after it when the person pressed Restart to update, exits with 81
(`UPDATE_INSTALLING`) once it has started Setup for a downloaded version that passed every check
again, or on the Mac has put that version's app in the old one's place itself, and with 0 when
it did neither: also while an erase is owed or another install holds `updates/install.lock`,
and in a copy that has reached the offered version, which only counts the file as installed.

Argument matching uses OS strings without logging them. Non-Unicode input no longer panics: a
non-Unicode first argument falls through like an unknown flag; a non-Unicode bridge launch is
treated as an invalid launch (exit 1 on Windows); and any non-Unicode argument in a tail that was
already ignored is still ignored. The executable name isn't parsed.

The brain's platform module assembles native workers. On Windows it retries pending voice-model
removals before creating the brain Job, then attaches voice and Claude Code before shared startup
starts the screen worker and publishes the capability. Worker assembly refuses, before any removal,
unless the mode's containment is runtime-enabled at Kernel; Group isn't enough, and it never falls
back to uncontained workers.

## The NativeShell shell's exit codes

When the Windows brain observes a shell exit, it logs the hexadecimal code, including for a
relaunch that ends before connecting. The Windows shell can log a brain exit code only for a
brain it starts and sees exit during connection. The Mac shell logs the code or signal when it
reaps its brain. These are observations, not crash diagnoses, and don't create panic records.

`kumochi-nsh` ([shell-nsh.md](shell-nsh.md)) starts or is relaunched by a brain only when it is staged beside one as its shell.

| Exit | When |
|---|---|
| 0 | A start whose first act handed a downloaded version to the brain, which started Setup ([updates.md](updates.md#the-install)); NativeShell's message loop ended with 0, which its one quit causes (a close press, a quit request, the deadline, or a link that failed, ended or never started) and so does its last window closing; or another shell holds this session's lock |
| 1 | The lock's admission, the log, the flags or the lock failed; NativeShell's message loop ended with a nonzero result (its quit message's `wParam`), its main window couldn't be created (after its message box is dismissed), its UI thread couldn't start, or its UI thread started and ended without reporting a result (a panic in a build that unwinds; a release build aborts instead); or the deadline backstop couldn't start |
| 69 | A Gate build on the Mac, and any build on a system other than Windows and the Mac, before the lock or the log |
| 82 | `--check` alone on the line: Setup asks a staged shell whether it loads on this computer, before anything else runs |
| 124 | The backstop ended it: 15 s past `--quit-after-ms`; with no flag, 30 s after start, or after the pump applied `Reconnecting`, with no open connection applied since; or 15 s after a quit was asked, or the flag's limit if that's sooner |

## Containment tiers

`platform::containment(mode)` reports a tier separately from runtime admission. A tier does not
establish custody of any particular process. Each backend states its own answer
(`launch_containment` in `platform/windows` and `platform/macos`; other systems have none), and
`platform::supports(mode)` is true exactly when that answer is runtime-enabled, so no shared file
decides admission by OS. Windows Detached is runtime-enabled at **Kernel**:
helpers join a Job from creation, and closing the last Job handle ends its contents. Existing
Windows jobs, nesting, and bridge peer checks are unchanged.

macOS ParentBound is **Group**, only for the fixed shell-to-brain launch, and runtime-enabled. The shell uses
`posix_spawn` with `POSIX_SPAWN_SETSID` and closed-by-default descriptors. That puts the child
in a private session and process group from creation; the shell holds the exact child, and the
brain watches its original parent. A headless fixture combines both owners: it observes a latched
parent loss, checks that the brain cannot claim admission, and witnesses its cooperative exit.
This tier alone starts no helper: a parent-bound brain starts screen and speech leaves only
through the [helpers' gate](#the-helpers-lock).

On normal exit the shell reaps the exact child without signalling the group. When forced
retirement is needed, it may signal the group once while it still owns the unreaped leader; a
refusal or lost custody cannot become a clean exit. That is not proof the group is empty. Group
does not promise cleanup of descendants after the leader exits or after the owner crashes, and
cannot contain descendants that leave the group. Other modes without an adapter remain unsupported.

The Mac Claude Code host and its bridge stay off behind the same build switch.
The dormant Normal path takes the held profile and uses the Claude lock rather than
waiting for the screen and speech job. It attaches after the last startup fence, before
serving, and closes through the brain's existing lane shutdown. The shell can't reserve a
separate CLI group's number after the brain dies. Putting the CLI in the brain's group
would make Stop kill the brain, so a one-shot guard owns the CLI instead.

The brain starts `kumochid --claude-guard` in its own session, with no environment,
the CLI working directory, a control socket on 0, the account lock on 3 and CLI streams
on 4–6. This role opens no log or profile. The guard watches its parent for exit or exec
and checks the parent before signalling readiness. The brain checks the guard after that
byte. Both check the expected live peer by socket audit token, user, designated requirement
and running code hash, with the [same limits as the bridge](claude-code.md#macos-bridge-stand-ins-only).

Only then does one private control frame carry the pinned image, native arguments and
explicit environment. No question, tool input or credential goes in it. Both ends check
the 64 KiB payload limit before allocating a frame. The brain keeps the call's cancellation
and deadline; the guard allows five seconds for admission. With umask 077 it starts the CLI
suspended in another new session, passing only the three standard streams and the lock on 3.

```mermaid
sequenceDiagram
    participant B as Brain
    participant G as Guard
    participant C as CLI stand-in
    G->>B: Ready after parent check
    B->>G: Launch record after guard check
    G->>C: Start suspended
    G->>B: Audit token and leader PID, or nothing started
    B->>B: Watch guard and leader; recheck guard token, CLI code hash and file identity
    B->>G: Grant until continuous-clock deadline, or close
    G->>G: Check suspended image and file identity again
    alt Same image and parent, live control and time left
        G->>C: Resume
        G->>B: Started
    else Refused
        G->>B: Not started
    end
    G->>C: Signal the group before reaping its leader
    G->>B: Raw leader status
```

The install check requires the Apple Developer ID chain, Anthropic team and CLI identifier.
It uses `kumochi-process` to read the verified image's code hash for the suspended CLI check.
Tests use the test image instead. A changed install needs discovery again, not a version list.
Before granting resume the brain registers for exit and exec of the guard and suspended leader.
Only a positive acknowledgement admits the [bridge](claude-code.md#macos-bridge-stand-ins-only)
to check membership. An event or a failed check rules out the run, even if a PID still matches.

Stop closes the brain's write side. On close, deadline, parent loss or root exit, the guard
repeats the group kill to catch a member that was forking. On macOS a group containing
only the dead leader can return `EPERM`. The guard checks for an exit, not a stop, and
reaps the leader within the same five-second limit. Only the guard owns the group number;
a restart never signals a saved PID. The lock is one open file description: close each
copy, never explicitly unlock it. A held lock still blocks a new lane and erase.

Only the guard takes the suspended leader's audit token, while it still owns the child.
If the guard dies before acknowledging resume, the brain reaps the guard, drains any
unread acknowledgement and, without one, can signal that exact execution using
`proc_signal_with_audittoken`. It never signals a saved number or claims a lost guard
confirmed retirement. Even successful recovery leaves the lane closed until Kumochi
restarts; the freed lock helps the next brain. If the guard dies after acknowledging
resume, nothing enforces the deadline. A hung CLI keeps the lock for as long as it lives.

macOS 14.0 and 14.1 lack this call. The adapter looks it up at runtime and skips only
this recovery when it's absent. A suspended child can then hold the lock until the Mac
restarts. The same limit applies if both brain and guard die, or the guard dies before
it can send the token.

The macOS `Job` keeps custody of leaf workers, the speech and screen workers, which start no
descendants. It isn't a kernel tier. Outside test builds only the helpers' job, made
under the edition's helpers lock (below), starts workers, and only the brain's own image with one
argument naming a leaf role (`LeafRole`); anything else returns `Unsupported`. A voice worker also
gets a job of its own (`Job::own`): both jobs hold the same child, so either can end it, and ending
the voice's leaves the other workers alone. macOS can't cap how many processes run in a job, so
unlike Windows' one-process job this one only ends its worker and confirms the exit. `Job::limited`
still refuses on the Mac. Worker assembly
asks each mode's tier whether it holds what the worker needs (`ContainmentTier::holds`): Kernel
holds Group, Group holds only Group. The detached startup still needs Kernel. The Mac's
parent-bound screen and speech starts need Group and use the helpers' gate below.
`platform::DISPLAY_CAPTURE` is on, so the screen worker starts, and `platform::MAC_SPEECH` starts
speech input's worker and the other languages' voice.
A drawing replay opens no gate, so no screen worker starts under it: its pictures are
generated, and a real worker there would capture the real screen. A
spawn takes `platform::spawn_lock` and the locks of its jobs, refuses once one of them refuses
workers or unless SIGCHLD has its default disposition without `SA_NOCLDWAIT`, then `posix_spawn`s
`[exe, arg]`. The worker gets the two pipes on 0 and 1, `/dev/null` on 2, an empty
environment, `/` as its folder and the brain's process group. A test's job passes no other
descriptor; the helpers' job also passes an admission socket on 3 and the helpers lock on 4.
The process is
made with the job's lock free, so a retirement or a join never waits on a slow spawn; the job
counts spawns in flight, and `all_reaped` answers `WouldBlock` while one is. `refuse` sets a
flag without taking either lock, so teardown can call it on the dispatcher while a launch holds
the spawn lock. A spawn reads the flag under the job's lock before it makes the process and again
when it registers the child: one refused before is never made, and one made across the refusal
is ended at its registration and stays registered for the join and the reaper.

The job holds each child by its exact pid until a `waitpid` sees an exit or a fatal signal. A
stop isn't a reap, and a failed wait latches `Lost`, which is never signalled and never counts
as an exit. Every wait and signal for one pid runs under that child's lock, and a kill is sent
only while the child is unreaped, after a fresh wait and the SIGCHLD check. Dropping a
`Helper` leaves the reap with the job. `Job::new` starts the job's reaper thread before any
child can exist, and fails if the thread can't start. When the last `Job` handle drops, the
reaper kills every child still running once and watches every pid on each pass until each is
reaped or lost, so one child that survives its kill never holds up another's reap. Each spawn
first reaps children that exited after their `Helper` was dropped. Exact-pid custody holds
only while nothing else in the brain waits on these children or changes SIGCHLD.
`retire_by` kills every running child and waits for their reaps until a deadline; `terminate`
refuses new workers for good, then is it with five seconds, and reports any child
that couldn't be killed or wasn't reaped, never an empty job. `shut_down`, which ends a voice's own
job, also waits for a start under way inside those five seconds: once it succeeds, nothing appears
after it. If it fails, that start may still make a worker, which is ended as it registers.
`all_reaped` takes one fresh look and succeeds only once every registered child has been seen reaped.

A Mac leaf must earn a `Seat` before it serves (`platform/macos/leaf.rs`). It checks the
descriptor set and the watched parent's session and process group, sends a fresh random nonce,
then requires the peer audit token to name that parent before checking its running code against
the leaf's designated requirement. The token names the last process to use the peer socket.
The reply must echo the nonce and match the requested role and build. The job takes the
launch ID from the brain's committed incarnation. Immediately
before acknowledging, the leaf checks the peer's PID and PID version again and polls its own
exit/exec queue without waiting on its lifetime watcher. A recorded exit or exec ends it with
70; other refusals exit unserved with 76. The lifetime watch keeps running after admission.

The initial spawn belongs to the helpers gate's thread; replacements use the supervisor's
blocking pool. The exchange starts only after the child is registered and both spawn locks
are released. Partial I/O shares one two-second deadline. The leaf's monitor enforces that
deadline through completion of the ACK, including a stalled code check. Each helper's admission
can be attempted only once. An admission failure goes through the usual abandon-and-reap path:
only a confirmed exit permits a replacement, and retirement can end a child during the exchange.
When Darwin refuses a receive-timeout change after the peer closes, a nonblocking read can still
take the queued ACK or observe EOF without extending the deadline.
The admission socket closes before the first request, so the framing pipes keep their EOF
behavior. Windows continues to admit workers through its Job Object. A stopped leaf still
cannot run its watch.

The executable takes descriptor 3 before anything else in the process can own it. `--screen`
earns a `LeafRole::Screen` seat (role tag 2). An enabled `--speech` takes no other arguments
and earns a `LeafRole::Speech` seat (tag 1). Before checking the parent code, speech checks
that the [helper's signing files](voice-natives.md#signed-mac-speech-package) are local.
Only then can a seated worker serve its pipes. Neither leaf opens a log.

The [optional Dev speech fixture](mac-dev-bundle.md#speech-libraries-and-the-speech-leaf-check) watches its
actual driver, takes the one commit claim and consumes it into a fresh `LeafLaunch`. It uses
the same helpers gate and job restricted to its own image, but only takes a new lock file
under a private, held scratch folder. It never opens the profile, inherited shell pair or
credential store. The one-shot control refuses further launches. The optional model loop
uses normal supervised replacement after confirmed exit, but only generation zero can
complete the check. The executable takes fd 3 only; the platform retains the seat while
serving, and the inherited lock stays on fd 4. Success requires typed replies and a
confirmed reap after the gate stops. Every seat retains the audit token sampled at admission,
not just a PID. After a valid first `Unload` or `Load` the signed package variant checks that
guest and itself against the sealed helper, including live, non-debugged status.
It [checks and loads the pinned pair](voice-natives.md#signed-mac-speech-package)
before replying. A malformed or unsupported first request triggers neither check nor
load. The real-pair test separately compares the greeting's reserved incarnation to
the launch returned by the normal root.

### The helpers lock

Inside one brain the job holds its leaves; across brains nothing did, since a leaf is the brain's
child and the shell can't wait on it. So a macOS brain makes its helpers' job only while it holds
the edition's helpers lock, and every leaf it starts holds the lock too. The lock is exclusion
among Kumochi's own processes, not proof that one exited: a busy lock means helpers are
unavailable, not that a leaf is alive.

- **Where.** `<DATA_DIR>.helpers.lock` (for example `Kumochi Dev.helpers.lock`) in the Support
  folder custody admitted, beside the product folder rather than in it, so moving or recreating
  the product folder leaves every brain of that edition meeting the same file. Storage opens it
  through custody's held chain as a private regular file with no link followed
  (`AdmittedLock::open_edition_lock`); it creates the file empty and never writes it, but
  doesn't check the length of one already there. Erase and uninstall leave it alone.
- **What it binds.** A held lock binds the file's inode, not its name. Something outside
  Kumochi that unlinks or replaces the file in the same Support folder splits the edition onto
  two inodes, each lockable; nothing in Kumochi removes it, and any later removal (G11) waits
  until no holder is left and no brain is still trying to take it.
- **How it's held.** An exclusive, non-blocking `flock`. The held descriptor (`HelpersLock`)
  sits above 4 and every leaf inherits it on 4; a duplicated descriptor is another reference to
  the same lock, so it frees only when the last holder closes it. Nothing ever unlocks it, since
  an unlock by any holder would free it for all of them. So it stays held while a brain with a
  job, or any of its leaves, exists: running or stopped, with the brain gone.
  The crash fixtures record the leaf PID in their private scratch directory, independently of
  the Rust test harness's stdout, and check the leaf and lock after the stand-in exits.
- **The gate.** Under ParentBound, when the mode's tier holds Group, the brain opens a
  `HelpersGate` (`startup/parent_bound/gate.rs`) after its stages start. Its own thread runs
  inside the brain's Tokio runtime, tries the lock at once and then every two seconds while it's
  busy, and once it holds it makes the job and runs each start registered with `when_open`,
  claiming one at a time. A busy lock doesn't stop the brain: chat works, helpers are
  unavailable, and the log says the lock is held. Only a busy lock is retried: any other failure
  to take or keep it closes the file, which frees the lock, leaves helpers unavailable for this
  start, and drops every registered start unrun. Drawing replay opens no gate.
  `HoldClient::start_when_open`, behind `DISPLAY_CAPTURE`, hands the screen worker's client to the brain's seat
  (`Brain::screen_seat`); the connection's loop attaches it and sends the screen offer again,
  since the first offer can go out before the gate opens.
  The one voice start registers only after ordinary admission, never during erase
  maintenance or drawing replay. It brings English spoken replies, which run in the brain.
  `platform::MAC_SPEECH` says which speech workers it also starts, from the job's own admitted
  image. The gate hands its result to the
  [existing brain](voice.md#the-installer), not to the connection that happened to be open.
- **Teardown.** Settlement stops the gate, waiting for no lock but the gate's own: the job
  refuses new workers, so a start already running can start none, and no new start is claimed.
  Those not yet claimed are dropped unrun on the gate's thread, never on the dispatcher. It then retires the leaves off the dispatcher beside the runtime's drains, until
  `HELPER_TARGET` (2.5 s, inside the shell's 3 s quit grace) from teardown's start. The join
  looks once with `all_reaped`: Confirmed when every leaf was seen reaped, even after the
  target, and Failed otherwise, which makes the exit Incomplete.

The Darwin parent watch supplies the exit evidence of a parent-bound session: a macOS
Dev start arms it on the shell before admission (above). It registers just the original parent, verifies the kernel's receipt and checks lineage again
before arming. Only that registration's `NOTE_EXIT` proves exit. If lineage changes without
that note, the watcher polls once more and reports unconfirmed loss if no exit note arrives.
It blocks in the kernel between one-second lineage checks, and a stop pipe lets an abandoned
in-process attempt wake and join it. `ShellProcess::loss()` gives a receiver for the retained
verdict on Mac and no receiver on Windows or Linux. The commit claim, the verdict and the fence
are one shared machine (`crate::shell_process`); each platform supplies only a `ShellOwner`
that reports its gate, verdict, receiver and exit: Darwin's parent watch, Windows' process
handle with no watch, and nothing elsewhere. Transport EOF doesn't change the verdict.

Use copied verdicts and release all watch borrows before teardown, especially before dropping
the last `ShellProcess`. A borrow holds the watch read lock and can
block publication while teardown joins the publisher. Keep that join off the async dispatcher
and deadline-critical paths, and test retirement racing with publication.

For [verified key entry](accounts.md), `kumochi-process` checks both Windows
process tokens at admission using the peer handle from the image check. It retains only
the same-logon verdict. The shell drops the process handle; the brain still needs its
shell handle to watch for exit. This adds no handshake or authority over the peer.

Each process starts its scene dropper before accepting scene data and fails startup if the
thread cannot start. Retirement never joins that thread from the shell's UI.

```mermaid
flowchart LR
  Shell["kumochi.exe (no job)"]
  subgraph BrainJob["brain job (kill on close)"]
    Screen["kumochid --screen"]
    Speech["kumochid --speech"]
    subgraph RunJob["run job, one per run"]
      Child["a run's helper"]
    end
  end
  Brain["kumochid.exe (holds the job handles)"]
  Shell <-->|pipes| Brain
  Brain -.->|owns| BrainJob
```

The job, `AppContainer` and piped-start primitives (`Job`, `Helper`, `Container`, the environment
block and `spawn_lock`) live in the `kumochi-process` crate, so the shell can start a contained
worker the same way; the brain's `platform` re-exports them, and the launch policy below stays the
brain's. A profile is per user, so `Container::open` serializes a process's own opens and deletes,
and takes a file lock so that only one process makes or finds the profile at a time. Without it a
second process could be told the profile exists, and even be given its folder, before Windows had
finished it, and the worker's start then failed with "file not found". An open tries again every
50 ms for up to 2 s while another process has the lock, and when creating the profile or finding
its folder fails, as it can during a delete. A half-made profile has answered with at least six
codes, so any failure at those steps counts; one that outlasts the 2 s logs the step and code, and
nothing else. An open `Container` also holds
`%LOCALAPPDATA%\<profile name>.in-use`, an empty file, before it makes or opens the profile, and a
worker started in it inherits that handle, so Windows keeps the file in use until the worker's
process has ended, however its starter ended. `Container::delete` needs the file alone. It waits up
to 2 s for the last use, then fails with a sharing violation and touches nothing; while it has the
file no start gets in, and the file goes with the profile. This holds between processes and between
sessions of one user, which a shell's or a brain's own locks don't. `Container::open_until` and `Job::spawn_contained_until`
wait for that lock, a half-made profile and the spawn lock only while a caller's time is left,
and are `Interrupted` after.

- **The brain job** has `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, and only the brain holds its handle.
  When the brain exits or is killed, Windows ends everything in it.
- **A run job** nests inside the brain job. A helper is created with
  `PROC_THREAD_ATTRIBUTE_JOB_LIST` naming both jobs, so it's inside from its first instruction.
  `Job::spawn_contained` adds `PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES` for a worker in an
  AppContainer, with only the environment it's given; the GPU voice worker is the one
  ([voice.md](voice.md#the-gpu-voice-worker)). Ending a run terminates its run job and waits
  until the job is empty, which ends that run's processes and nothing else. An empty job doesn't mean
  their files are closed: only a wait on the process itself shows that. A terminated job
  refuses every later start, so what comes next gets a new job: for some milliseconds Windows
  itself fails a start into a job it has just terminated, even one that reads empty, with access
  denied.
- **The screen worker** sits in the brain job directly, so ending a run never touches it.
  Its [supervisor](screen.md) owns its pipes, deadlines and respawns. It waits up to 2 s for a lost
  worker's process to exit before it reports the loss, and replaces it only when the exit was seen.
- **The speech worker** sits there too, under the same supervisor. Only speech workers
  call the engine linked into the Windows brain (see [voice.md](voice.md#the-speech-worker)).
  A second one, for Supertonic's
  voice, runs in a one-process job of its own nested in the brain job. The Mac's job for it has no
  such limit.
- **The GPU voice worker**, `kumochid --voice`, is the only process that loads llama.cpp. It
  runs only once the user installs that voice. A kind can set a process limit, and this one's is 1:
  the supervisor starts it in its own job, nested in the brain job, with an active-process limit of 1, so nothing it starts can
  run. Closing that job ends the worker too (see [voice.md](voice.md#the-gpu-voice-worker)).
- **Ending a worker** asks Windows to terminate it, and only a wait shows that it ended. At quit
  the brain ends its job while each supervisor, seeing its command lane close, drops its worker's
  pipes and then terminates it. Either can start the worker's exit first, and Windows refuses
  `TerminateProcess` on a process that is already exiting with access denied, so
  `Helper::terminate` counts that refusal as a request already under way. Exit is still proved by
  a wait. The supervisor waits 2 s, and a worker still running then is reported as `worker exit
  unconfirmed` and never replaced. So is a replacement whose reader or writer thread didn't start:
  its process is terminated and waited for the same way before anything respawns. At quit the
  brain may exit before that wait ends, so the report can be only the job's:
  `couldn't end the helpers; closing the job ends them`, with kind `timeout` if the job isn't
  empty after 5 s, or `io` for other I/O failures. The event includes an OS code if available,
  never the error text. A failed join logs `cancelled` or `panic` without the panic payload.
  The join can report a panic only in builds that unwind; release logs the panic location and
  aborts first. Closing the job ends the worker when the brain exits. Quit
  shuts the job down: it marks the job refusing under `platform::spawn_lock()`, which every start
  into a job holds until its process exists, and only then terminates it. So a respawn that loses
  the race to quit fails at once instead of landing in the job, and its supervisor stops without
  an error. `Job::terminate` alone waits for no lock, so a start already under way when it's called
  can still land in the job.
- Helpers inherit no handles except each worker's two explicit stdin/stdout handles and, for a
  contained worker, its profile's `.in-use` file (above). A worker's stderr is disconnected.
  Nothing secret is ever on their command lines.
- **Starting a helper with an explicit launch** (`platform::spawn`, for Claude Code) takes an
  argument vector, a working folder and the whole environment: nothing is inherited from the
  brain. Arguments are quoted by the rules `CommandLineToArgvW` reads, so an empty argument
  survives. An executable or working folder that isn't absolute, a NUL in either or in an
  argument (it would cut the string short), a command line over 32,767 UTF-16 units, or an
  environment name that's empty, holds `=`, or repeats another without regard to case, is
  refused before anything starts. The block
  is sorted by ordinal uppercase, and an empty environment is passed as an empty block, never a
  null pointer, which would inherit the brain's. A `Launch` prints counts, never argument or
  environment values. It holds `platform::spawn_lock()` from marking its handles inheritable
  until they're closed, as every other process start in the brain does.
- **Its standard handles** are one of three:
  - `Piped`: three anonymous pipes, no window. The brain gets blocking ends; the async bridge
    belongs to the supervisor that owns a run's lifetime.
  - `Null`: the `NUL` device, no window.
  - `Console`: a new visible console with its own handles, for a sign-in the user must be able to
    answer. The brain gets no pipe and sees none of it.
- **Why Win32 and not std:** std's `Command` can't place a process in a job from its first
  instruction. The staged macOS Group adapter above covers only the
  shell's brain child, not this helper launch.
- **Job membership as a check** (`Job::contains`, `IsProcessInJob`): the bridge listener
  serves only a client inside its launch's own run job, which a run's children inherit. It proves
  where a process came from, not which one of the run's processes it is (see
  [claude-code.md](claude-code.md), "The listener"). The Mac stand-in requires the process
  named by the peer token to share both the CLI's session and its group. A child leaving
  that group is beyond the guard's reach and fails the membership check.
- **The shell** isn't in any job, so a brain crash doesn't take the window with it. Each process
  starts the other detached and, where the starting job allows it, outside that job.

### Reading a picked file

The shell holds a picked image's bytes, and later its sealed JPEG, in `kumochi_process::ExcludedBytes`:
one exact allocation, registered on Windows for dump exclusion as screen.md describes before
anything is written to it. Dropping it, on every exit, wipes the bytes before the exclusion
ends and the allocation is freed. Mac has the wipe but no dump exclusion.

`shell-core::attach::seal_file` reads the file the user picked and seals it in the worker below.
It blocks, so it runs off the UI thread:

- On Windows it opens one handle, read-only and sharing only reading, so nobody writes the file
  while it's open, and never follows a link at the path's end. It refuses a directory, a link or
  other reparse point, a device, an offline or cloud placeholder, anything that isn't on a disk,
  and a file on a network share or mapped drive: the device under the handle must not mark itself
  remote, and a failed device query is refused too.
  Attributes are read before the open through a handle with no data access, so the open can't
  fetch a placeholder's content, and checked again on the handle, whose checks also refuse a
  device. The length comes from that handle.
- The Mac reader checks the same build and OS requirements as the worker before any file access. Kumochi
  doesn't download or read an online-only or network file, but macOS itself may contact a
  server while looking up a path the person picked. The short-lived reader thread disables
  automatic downloads and verifies the setting before looking up the path. It uses
  the local video's no-link open and checks the handle for a local volume, a regular file,
  one name and downloaded content. It takes the length from that handle. A Mac open can't
  exclude writers like Windows' share mode: at EOF it checks the name without following links
  and checks the same handle's identity, length, flags, link count and change and modification
  times again. A mismatch or failed check discards the bytes as `Changed`. There is no second
  data open. This detects observed changes, not a snapshot guarantee.
- A length over 25 MiB is `InputTooLarge`, and an empty file `UnsupportedFormat`, before anything
  is read. It reads exactly that many bytes, 64 KiB at a time, into one `ExcludedBytes` buffer,
  checking the deadline between reads, then reads once more. A file that ends early, or has more
  below the cap, changed while it was read and is `Unreadable(Changed)`; more at the cap is
  `InputTooLarge`.
- The open and the reads run on their own thread, which opens nothing once the deadline has
  passed or the seal was cancelled, and the caller waits for it only until then. Then that
  thread's blocking open or read is cancelled on Windows (`CancelSynchronousIo`), again every
  10 ms for up to 50 ms until the thread ends, since a cancel between two calls finds nothing,
  and the caller gets `TimedOut` or `Cancelled`. A `SealCancel` from any thread wakes that wait, and the
  worker's watchdog below, at once.
  Mac has no matching cancellation call. An open or read the OS can't cancel ends
  on its own later; what it read is zeroed then. Until it ends, another intake is `Busy`
  and starts no thread, so stalled readers don't pile up. The deadline also bounds the seal,
  the worker's start included.
- A refused or failed open or read says why, as `Unreadable` with an `Unread` reason the composer
  can turn into advice: `Missing`, `NotHere` (a placeholder, an offline file, a share or mapped
  drive, or an unreachable server or share, Windows errors 53 and 67), `NotAFile` (a folder,
  device or Windows link), `Linked` (a Mac image with a second name or a link in the path),
  `InUse` (another app is writing it, or has locked a range a read met, 32 and
  33), `Denied`, `Changed` or `Failed`. The reason carries no path.
- Elsewhere the open fails closed, as `Unavailable`.

### The sealing worker

The shell starts its own child with `--seal-worker`: the brain executable on Windows and
[the nested picture helper](#the-mac-picture-helper) on Mac. The image
stays with the shell until Send. `shell-core::attach::seal_in_worker` blocks, so it runs
off the UI thread. On Windows:

- It starts the worker with `Job::spawn_contained_until` in the edition's `SEAL_CONTAINER`
  profile (a test passes its own through `SealWorker::in_profile`), an AppContainer with no
  capabilities, granted read and run on `kumochid.exe` where its DACL can change, once per profile
  in each shell process and never two grants at once there. A worker that then fails to start marks
  every recorded grant stale, and the next start forgets them all and grants again, so a grant lost
  to a replaced file or another process's rewrite is made again on the next try without a new wait. The waits for the profile, the grant and the spawn lock count
  toward the caller's deadline, each checked again after its waits. The last check is when the
  spawn lock is taken: a deadline or cancel that comes while the pipes and the launch are made
  still starts the worker, and the watchdog below ends it at once. The worker inherits only its stdin, stdout and
  its profile's `.in-use` file, and its environment is only the
  Windows folder and its profile's own folder, as for every contained worker, which also starts in
  the system folder and not in whichever folder the shell is.
- The worker's job, made with `Job::capped`, ends it when its last handle closes (so the shell's
  death ends it too), runs at most one process and caps what it commits at 512 MiB, so an
  allocation past that fails inside the worker. On the reference machine the largest images
  our tests make peaked at 187 MiB: the ignored test
  `the_largest_admitted_images_peak_under_the_worker_cap` in `crates/brain/tests/seal_worker.rs`
  seals valid images of every admitted format at the pixel limit, the 8192-pixel side and nearly
  the 25 MiB of input, each in a job with the same cap, and prints each peak. Progressive JPEG and
  lossy WebP aren't in it, since none of our encoders writes them.
- The request is the fit, a length and the input; the reply is a sealed JPEG with its size, or
  one refusal code. The shell reads the JPEG into an `ExcludedBytes` buffer once its length is
  checked, before its first byte, and holds it as an `Attachment` until Send. Each side bounds every length before reading it, the client refuses a size
  outside the fit it asked for and anything after the reply, and it never decodes the JPEG
  (`kumochi-attach-seal`'s `worker` module).
- Before it reads anything, a contained worker asks Windows Error Reporting not to report its crash,
  and to leave the heap out of any report it makes (`platform::quiet_failures`, as the speech and
  voice workers do). These are requests, not proof that no report ever holds the picture: the stack
  isn't covered, nor is a dump an administrator's `LocalDumps` setting, a debugger or another tool
  takes.
- `Job::capped` also denies its processes the desktop, with every restriction a job has: they can't
  read or set the clipboard, reach another process's windows or global atoms, or change a desktop,
  display or system setting. The container alone isn't enough: on Windows Server 2025 a contained
  process was refused the clipboard until it put a window of its own in front, and then read it. On
  GitHub's Windows 11 ARM runner (build 26200), an emulated, unoptimized x64 test build read it
  without a window too.
  The restrictions hold when Kumochi itself runs in a job, such as a terminal's. When that outer
  job restricts the desktop too, Windows refuses the start, and there is no unrestricted fallback.
- An input over the 25 MiB cap is refused before any worker starts.
- A watchdog thread ends the job at the caller's deadline or cancel, and stays armed until both
  the read of the reply and the write of the request are over, so a worker that replies but never
  reads can't hold the call. A broken reply ends the worker at once. After a whole reply the
  worker gets 2 s to exit before its job ends it, and the call returns only after that. A worker
  that crashes, runs out of memory or breaks the exchange is `Lost`; one past its deadline is
  `TimedOut`, and one cancelled is `Cancelled`.
- `--seal-worker` serves nothing unless its own token is an AppContainer with no capabilities,
  and takes no other argument. It logs nothing. A scoped Gate brain takes it too. Its only
  others are its one shell's, the drawing worker's and `--forget-containers`, which cleans up after the pair
  ([gate-identity.md](gate-identity.md)).
- Erase deletes the seal and drawing profiles with the voice one, each only once nothing uses it
  (`Container::delete`, above). A worker still running, in any session's shell, leaves the erase
  incomplete, and Try again finishes it. The composer that starts seals will still cancel its own
  before an erase, so that one doesn't wait on it.
- The shell's own starts (the brain, Gate) take `kumochi_process::spawn_lock` too, so the brain
  can't inherit a worker's pipe ends while they're inheritable. shell-core's and shell-nsh's
  `clippy.toml` ban an unlocked `Command::spawn`, `output` or `status`, as the brain's does.

Where the contained worker isn't enabled, sealing fails closed with `Unavailable`. There
is no in-process fallback.

### The drawing worker

The shell draws an SVG that [the check](svg-check.md) passed, a model's own or one written from a
Mermaid flowchart, in the same executable as sealing with `--svg-worker`, through
`shell-core::svg_draw::draw_in_worker`. Chat calls it only while `DIAGRAM_PICTURES` is on
([shell-nsh.md](shell-nsh.md)). It starts, contains and
ends its worker as sealing does (`shell-core::worker`). On Windows:

- Its profile is the edition's `SVG_CONTAINER`, and its job commits at most 256 MiB.
- One worker runs at a time in the whole shell. Its slot is taken before the start and freed only
  once the process has exited, even after the call has returned; until then a drawing is `Busy`.
- One 2 s deadline covers the start, the request, the reply and the exit. Chat draws once more after
  a `TimedOut`, with a new deadline, since a first start can be slow. A picture counts only
  when the worker then exited by itself, with success. A worker that has replied whole and
  lingers gives `TimedOut`, never its picture, but its refusal stands, and so does a start's own
  failure however late. The deadline bounds what counts, not when the call returns: a start the OS
  holds up can run past it, and ending the worker can take up to 5 s more. Never call it on a
  thread that can't wait that long.
- If ending the job fails, or it isn't empty after those 5 s, the shell closes the job's only
  handle instead, so Windows ends the worker and its pipes let go. A worker that survived even that
  would keep the calling thread waiting and the slot taken.
- The request is the box to fit, a scale and the source, at most 256 KiB. The shell refuses a
  picture that is empty, outside the box, over 2,048 pixels a side or over 2,000,000 in all
  before it reads a pixel, then takes exactly four bytes a pixel and the end of the stream.
- `kumochi-svg-draw`'s `draw` feature holds the renderer (resvg, on the CPU), and only the brain package
  turns it on; `cargo xtask check-core` keeps it out of `shell-core`. Both image lookups answer
  nothing. The worker loads Segoe UI and Consolas from the Windows fonts folder before it reads
  the request; any other family falls back to Segoe UI.
- The renderer reports most of what it leaves out as a warning. The worker counts them, never
  formatting one, since they quote the source, and refuses the drawing on any. A character
  neither font has is one, so Japanese text keeps a drawing as code for now.

A refusal, a crash and a broken reply all leave the source as code.

### The Mac picture helper

The brain package's `picture-helper` feature builds `kumochi-picture`, not another mode of
the Keychain-enabled brain. The [bundle task](mac-dev-bundle.md#picture-helper-container)
requires it in Dev and Release but never launches it. The shell starts a new helper for
each image or drawing.

Before reading stdin the helper checks its live code against the edition's picture identifier
from `AppleIds::admitted` (exit 75 on refusal). It requires App Sandbox on the task and exactly
`com.apple.security.app-sandbox = true` in the signature (76), then tries to bind a TCP
listener on `127.0.0.1:0`. Only `EPERM` passes this live check (77 on any other result).
App Sandbox alone allows children. The helper refuses a real or effective root user, sets its
own soft and hard `RLIMIT_NPROC` to zero and reads both back (78 on any failure). macOS checks
the user's process count against the caller's limit when it forks or spawns. This doesn't
lower the limit for other apps. It also sets and verifies both `RLIMIT_CPU` limits: 2 CPU
seconds for a drawing, 15 for sealing. It requires the default, unblocked `SIGXCPU` (79 on
failure). This ended a busy decoder computing in user mode. On macOS 26.5.1 it didn't
stop code that ignored the signal or stayed in system calls. It can't time a blocked pipe.
The shell's deadline bounds the exchange.

It registers `NOTE_EXIT` for `getppid()` and checks again. PID 1, a changed parent or a failed
watch means refusal (80). A watch error can also end a request in progress (80).
Parent exit ends the helper (81), even mid-decode.

On refusal the helper exits without reading or replying. Otherwise it serves one existing
pipe exchange: `--svg-worker` with system Helvetica and Menlo, or `--seal-worker`.
`picture/entry.rs` shares admission before input and dispatch with Windows `kumochid`.
Each supplies its own checks and fonts. If fonts are missing, Windows can still draw
shapes; the Mac helper refuses the drawing.

The picker, file reader and both worker starts share `picture_identity`: Dev and Release
on macOS 14 or later, never Gate, first-light, tests or `test-support`. This isn't a
signature check. The shell looks up the fixed nested helper in its own bundle and starts it in a new
session with an empty environment, two one-way sockets, null stderr and a read-only lock on
descriptor 4. Only this spawn restores `SIGXCPU` to default and unblocks it.

Before handing out either socket the shell checks both live processes without network access.
Each must be valid and not debugged, with its own edition's identifier, the shell's team
and the same certificate class: Apple Development for Dev, Developer ID Application for
Release. The child must have the hardened runtime alone, exactly the sandbox grant and
an admitted footprint. A missing or refused helper gets no request. The image can't be
sent and the words wait for a choice; a failed drawing stays code. Neither falls back
to the brain or an in-process codec.

For a live admission refusal the shell logs the rule, not the path, team or name:
`lookup`, `certificate` (including team), `identifier`, `status`, `debugged`, `runtime`,
`grants` or `footprint`. The certificate and identifier share one requirement. Only
after it fails does the shell compare the signed identifier to diagnose a mismatch.
The word can be about the shell itself or the helper; `certificate` is every failed
signature check that isn't an identifier mismatch, and `footprint` also covers a helper
that had already exited.

A refusal after spawn needs a confirmed reap. Suspending the child could strand
it if the shell died before resume. Instead, that program has run without picture data at refusal.
Checking the live image can't prove no earlier program passed on a pipe if the install was replaced.

The `picture_worker` test in `macos.yml` needs a fresh GitHub-hosted Mac: launching the ad-hoc
signed helper can create a protected container. Copies with no entitlement, an extra grant
or a different identifier must leave both requests unread. The admitted copy must serve
both codecs. A debug `test-support` action checks for `EPERM` on read, write and creation in
a private folder outside the container and on a loopback connection, and `EAGAIN` on `fork`
and `posix_spawn`. All six must succeed in the ordinary parent. The helper must also get
`EPERM` when it tries to raise its hard process limit. A disposable parent observes a
nonzero physical footprint during a partial seal request. The test kills only that parent,
keeps the request writer open and checks the exact helper's exit and release of an inherited
read-only shared lock. Repeated real drawings must end with `SIGXCPU`.

**The Mac boundary is weaker than the Windows job.** The CPU limit and parent watch run
inside the helper. Code that takes it over can outlive the shell, still sandboxed and
holding any inherited lock. Windows ends the job from outside and also blocks clipboard and
desktop access. Mac App Sandbox lets the helper find the clipboard, Services, window server
and settings services. Finding a service doesn't establish what it will let the caller do.
We found no supported way to deny these lookups. Some decoder dependencies use unsafe Rust.

#### What the Mac sandbox allows

Both editions accept these two limits for 1.0. A compromised helper could do either of
the following. These limits come from **inspection
of the macOS 26.5.1 App Sandbox profile, not measurement**. Other privacy and file
permissions can still deny access:

- Ask macOS to open an app, file or address. An app opened this way runs outside the
  helper's limits. No network and no new processes cover only what the helper does itself.
- Read, write and delete files under `~/Library/Keychains` except in UUID-named
  subfolders. The base App Sandbox profile allows this for every app using that
  profile. It doesn't grant access to Keychain items.

The profile also permits reading any file's details, such as size and dates, and
reading and writing the Trash.

After format limits, one owner watches physical footprint about every millisecond, killing on a
failed sample or above 256 MiB for drawing or 512 MiB for sealing. This is a watch, not a hard
cap. Zero during teardown stops sampling, not polling for exit. The caller's deadline and exit
grace still apply. Only a timely reply and clean exit count. Ending wakes both sockets.
If the Mac shell loses custody of the child, can't start its owner thread and still can't
confirm exit after 2 s, or can't start the slot's exit waiter, it keeps the drawing slot
until restart. Further diagrams stay as code.

#### Picture work and Delete everything

The Mac reader and its caller share a read-only lock on `<DATA_DIR>.pictures.lock` in
Application Support. The reader keeps its share through a late read and the caller through
sealing. Every drawing or sealing child inherits its own shared lock at spawn. Last close
releases it, not cancellation, the caller's deadline or the death of the shell.

On startup and Try again, the brain needs the exclusive lock before either a sweep or a
retry of marker removal. A stopped orphan that never exits keeps deletion incomplete until
it exits or the Mac shuts down. No attempt waits for a worker or signals an old PID.
Like the helpers lock, the empty file stays after deletion so overlapping opens always meet
at one file. The lock coordinates cooperating processes. It can't stop another writer
replacing the file between launches or a compromised helper closing its share early.
Taking the lock doesn't prove the helper has exited.
[Container removal](mac-dev-bundle.md#picture-helper-container) is separate.

### Resource command receipts

Resource owners can opt into a per-command dispatch receipt without changing other callers.
The supervisor records `Dispatched(generation)` before handing the body to a writer; only
discarding a command that was never handed off records `NotDispatched`. A caller timeout or a
closed notification channel is not a discard receipt. [Speech input](voice.md#the-speech-worker)
uses these facts with matching confirmed exits to keep removal from deleting a live model.

Resource commands also retain an armed completion through the actual one-shot reply. Sending
the reply does not transfer ownership: dropping an unconsumed reply, rejecting its typed result
or consuming it at or after the original deadline requests retirement of its worker generation.
Only a timely, valid synchronous handoff disarms the completion. Ordinary single and streamed
replies keep their existing payloads and do not allocate a per-request control channel.

Each supervisor has one synchronized, coalesced retirement watermark, initially absent rather
than generation zero. A newer generation supersedes older intents. An exact current match wakes
the existing terminate/confirm-exit path even with no pending request; stale intents cannot
retire a replacement. Replacement waits for physical exit confirmation, and generation exhaustion
stops without spawning or reusing an identity. Closing the ordinary command lane also confirms
the final worker. The retirement receiver remains alive until its final exit is published;
closing that lane is unavailability, never an exit receipt.

## The shell's brain child (ParentBound)

Under ParentBound the shell starts the brain as its own child and owns its lifetime. The
custody rules live in shared code (`shell-core/platform/child.rs`), so every platform tests them
against a scripted child; macOS supplies the system calls (`platform/unix/child.rs`):
`posix_spawn` with an empty environment, an exact-pid `waitpid(WNOHANG)`, SIGKILL, and a read of
SIGCHLD's disposition. On macOS the link's attempts go through `platform::connect` to
`connect_pair` (`platform/connect/pair.rs`), which returns the child's owner with the connection;
Windows and Linux keep the detached route's `connect_brain` and get no owner. On macOS only the
Dev NativeShell build links, so only it starts a child.

- **What the child inherits.** `start_brain` makes the two socket pairs (`platform/unix/pair.rs`)
  and spawns the brain with `--parent-bound`, followed by the draw flag and explicit live cap only
  when requested. It passes an empty environment and uses
  `POSIX_SPAWN_CLOEXEC_DEFAULT`, so the child gets only what the file actions name: the control
  end on descriptor 3, the data end on 4 and `/dev/null` on 0 to 2. Both ends first move above
  4 and then down, so they land right even when they start on 3 and 4 swapped; a move that
  wouldn't fit under the open-descriptor limit refuses the spawn. The shell's copies of the
  child's ends close as soon as the spawn returns, whether or not it made a child, so the
  shell sees EOF when the brain exits. Rust marks a new socket close-on-exec only after
  creating it, and Darwin has no flag to do it at creation, so a process started elsewhere in
  the shell at that instant could inherit an end. It would see lengths and timing and could
  disrupt delivery or delay EOF, but not read content: the session handshake needs the
  instance secret.
- **Retirement waits** are the link's Quit timeout, 3 s, before the kill and again after it.
  `start_brain` hands the shell its ends only after the owner reports its one spawn attempt,
  and waits 5 s for that report. A refusal means no child; a report that's late is **Pending**,
  not a refusal: a child may still start, but its owner is gone, so the owner retires it, and
  the spawn claim stays taken until it's reaped. Either way all four ends are closed before
  `start_brain` returns.

- **One owner.** A `ChildOwner` thread exists before the spawn, spawns on itself and is the only
  code in the shell that waits on, signals or reaps the brain. The UI never blocks on it. Between
  deadlines it sleeps until something happens: `retire`, Quit, or the child's exit. Right after the
  spawn the platform adapter hands it an exit watch, a blocking wait that never reaps (`EVFILT_PROC`
  with `NOTE_EXIT` on macOS, `WaitForMultipleObjects` with a cloned process handle on Windows),
  run on a thread of its own that wakes the owner when it returns; the owner then polls, and its
  poll stays the only reap. An adapter with no watch, or a watch that has returned, leaves the
  owner polling every 20 ms, in retirement too, a poll period, not a scheduling bound: Darwin can
  report the exit to the watch a moment before a wait can reap it, and a spent watch never wakes
  it again. Retirement's grace and kill waits wake at their deadlines, and each deadline is
  acted on at the first poll at or after it. The kill is `killpg` on the private session the spawn created, after
  an exact-pid `waitid(P_PID, WEXITED | WNOHANG | WNOWAIT)` peek that reaps nothing
  (`platform/unix/brain_group.rs`), not a plain SIGKILL to the pid.
- **What a wait means.** Only an exit or a signal is a reap. Any other status, such as a traced
  stop, which Darwin can report without `WUNTRACED`, counts as alive. An interrupted wait is
  retried. Any other error is **Lost**: custody is gone, never success, and the child is never
  signalled again. The owner drops the adapter when it stops waiting, and after the outcome is
  published, so a process handle it holds still pins the child's pid while custody counts as
  open; dropping it wakes the exit watch
  even if the child is still alive: `EVFILT_USER` on macOS, a manual-reset event on Windows.
  The watch keeps its wait resources open until it returns; the owner never closes them out
  from under the wait or joins the watch.
- **Quit against spawn.** One atomic word holds SPAWN and QUIT, and the process has only one:
  every link it prepares claims against the same word. The owner claims it right before the spawn,
  only while both bits are clear, and `LinkHandle::begin_quit` sets QUIT on it. Quit first means
  no child from any link. Claim first means the owner holds whatever the spawn made, is woken by
  QUIT and retires it. Setting QUIT wakes each owner and arms its watchdog through two short
  locks, the listener list's and custody's, whose holders never block or wait while holding them,
  so `begin_quit` stays safe on the UI thread. SPAWN is cleared only when the spawn made no child or the child
  was reaped, so each replacement needs a fresh claim. QUIT is never cleared.
- **Retirement.** On Quit, on `retire` (link loss, or startup cancelled before readiness) or when
  the link drops the owner, the owner waits for the child to exit, then sends one SIGKILL and
  waits once more. A failed kill isn't retried. A child still unreaped after that is
  **Unsettled**: it's reported once, the claim stays taken so nothing replaces it, and the owner
  keeps reaping it quietly while the shell lives. A kill is admitted only while custody has no
  outcome, the watchdog's Unsettled included. Only the admission is checked, right before the
  signal, so a kill admitted before Unsettled can still land after it, on the same retained PID.
  The owner never holds the shell's ends of the
  pair, only the child's until the spawn: the link closes its own ends when the connection ends
  (aborted for Legacy, dropped for Queued), so the brain sees EOF before it's retired.
- **Settling.** `ChildOwner::settle` retires the child and waits for how custody ended, no longer
  than the owner's two waits and two polls plus 1 s; no answer by then, or an owner thread that's
  gone, is **Unsettled**. The link settles a child once its connection ends, and a failed attempt
  settles before it returns, so the next attempt runs only after that. Only a reap frees the spawn
  claim, so a replacement starts only after its predecessor is reaped, and after Lost or
  Unsettled every later attempt, Retry included, is refused before any spawn.
- **Busy.** A brain whose instance another session of this user holds exits with
  `BRAIN_EXIT_BUSY` (75) before READY, and so does one whose history another connection holds when
  its store opens, which on macOS is after READY. An attempt whose
  child exits that way is `Busy`, on either launch route. The shell never signals another
  session's brain. The ordinary link shows `LinkState::Busy`, which says the history is open
  elsewhere, then waits for the user's Retry, one spawn per attempt. A Windows pipe that another
  client holds (`PipeBusy`) is a different error: it's retried until the deadline, then shows
  Failed.
- **Folder refused.** A brain whose custody didn't admit the data folder exits with
  `BRAIN_EXIT_FOLDER_UNTRUSTED` (78) before READY, and the attempt is `FolderUntrusted`, its own
  `Refusal`. The Mac's NativeShell, ending with nothing admitted, writes one stderr line
  naming the code, its meaning and the folder's name; it's a developer's diagnostic, so it isn't in
  `locales/en/`. On Windows the brain's start gate exits the same way when the chain down to the
  data folder isn't trusted. The link then walks that chain once more itself
  (`platform::named_refusal`, on its own thread) and keeps the folder it stops at beside the
  reason (`LinkHandle::failure`): the peek names that folder, as a link when it is a junction or
  link and otherwise as one whose permissions need checking. The shell's log gets the folder's
  place in the chain and the check that refused, never its path, which names the person's
  account. If the chain holds on that second look, the attempt is a plain `Connect` failure.
  A scoped Gate build, which only tests run, ends without 78: its own admission refuses a chain
  first, with 76, and its link doesn't read the exit code of a child that ended.
- **Profile recovery.** After READY but before `ShellTuning`, a missing or empty store beside a possible
  old copy (79) or a possible pending erase (80) also gets its own refusal and stderr line.
  If Quit arrives during settlement the link keeps that reason alongside the Quit receipt.
  Only a reaped exit code identifies these failures. An incomplete settlement still exits 70;
  neither 70 nor 76 implies a remedy, and no child exit replaces a refused first touch.
- **Preconditions.** Before the spawn and before the signal the owner checks that SIGCHLD isn't
  ignored and `SA_NOCLDWAIT` isn't set, and refuses otherwise. It never changes a process-wide
  disposition, and nothing else in the shell may wait on children (`wait`, `waitpid(-1)`,
  `waitid(P_ALL)`); review enforces that, since a check can't exclude a change racing it. The
  review grep (`waitpid|waitid|wait4|wait3|SIGCHLD|sigaction|libc::signal|try_wait|.wait()|Command::new`
  over `shell-nsh` and `shell-core`, tests aside) allows only the owner's exact-pid `waitpid` and
  disposition read, the exact-pid `waitid` WNOWAIT peek before the kill, and Windows' detached
  launch. It doesn't cover dependencies such as NativeShell or cpal, which could install a SIGCHLD
  handler or wait on their own children; nothing checks them yet.
- **A clean Quit** is `Quitting` written whole to an attempt's pair and that same attempt's
  child reaped with exit code 0. Each attempt carries its own write receipt, set by its control
  writer only after the frame is written (or by the parked Quit on a queued pair), never when
  Quit is queued. When the link ends on Quit it joins that receipt to that attempt's settlement
  as a `QuitEnd`: the attempt's generation, set only once Connected went out, and a
  `QuitOutcome` of `Clean`, `Reaped` with the exit, `Lost` or `Unsettled`. An attempt that
  fails before Connected carries its child's state out with its error, so Quit there gives no
  generation and `NotSpawned`, `SpawnPending`, or the spawned child's own settlement.
  `LinkHandle::quit_end` reads it after `finish_quit`: `Pending` while the link thread still
  runs, as when the native item read outlasts Quit's wait (socket shutdown can't release it, so it
  isn't cancelled), and `Ended` once it returns, with the settlement that followed. `Ended` holds
  None when Quit came between attempts or the attempt owned no child, as for a detached brain.
- **Terminal custody ends the pair.** Once the owner reaps, loses or gives up on the child, the
  attempt's hook aborts both legs, so the link stops serving a pair whose peer may still hold
  its ends open, without waiting for EOF. Custody that ends after the handoff but before
  Connected goes out is read under custody's lock as Connected is enqueued, so no Connected or
  generation follows it (ipc.md). A watchdog beside the owner bounds only a confirmed
  child: it starts once the owner has sent `Spawned`, and ends quietly on a refused spawn, so a
  refusal stays `NotSpawned` and a spawn still pending is never called `Unsettled`. It's armed
  from the caller's side, by `retire`, by the owner handle being dropped or by Quit on the word,
  never by the owner, and sleeps until one of those or the end of custody wakes it. At retirement's bound, counted from when it was armed and the child
  confirmed, it ends custody as `Unsettled` even while the owner is stuck in a poll or a kill. Owner, watchdog and `settle` end custody through one lock, so
  the first ending wins and a later one returns it. Only a winning reap frees the claim, so
  after `Unsettled` it stays taken for good. Neither the hook nor the watchdog signals or reaps; that
  stays on the owner thread, which may still reap later without reporting or freeing a claim.
  An owner thread that ends without its spawn report leaves the spawn pending, never proven
  absent.

```mermaid
stateDiagram-v2
  [*] --> Claimed: claim (SPAWN and QUIT clear)
  [*] --> NotSpawned: Quit or another claim first
  Claimed --> NotSpawned: SIGCHLD auto-reaps, or spawn fails (SPAWN cleared)
  Claimed --> Alive: spawned
  Alive --> Reaped: exit or signal (SPAWN cleared)
  Alive --> Lost: wait error
  Alive --> Grace: Quit, retire or owner dropped
  Grace --> Reaped: exits in time
  Grace --> Killed: deadline, one SIGKILL
  Killed --> Reaped: reaped in time
  Killed --> Unsettled: deadline
```

## Recovery

| What happens | What the other process does |
|---|---|
| The shell dies | On Windows the detached brain relaunches it after 0.2 s, then 1 s, then 5 s, then stops: a fourth crash within a minute isn't relaunched. A shell that dies before connecting counts. A debug brain that has either live key budget (`KUMOCHI_LIVE_KEY_CATALOG_BUDGET`, `KUMOCHI_LIVE_KEY_MESSAGES_BUDGET`) relaunches it with both at 0, so a brain that shell starts gets no key requests. On macOS the parent-bound brain exits and the user starts Kumochi again |
| The shell's connection to the detached brain ends without `Quitting` (Windows) | The brain watches the shell's process, checking every 0.1 s, and keeps accepting its reconnect. A relaunch still in its backoff is skipped when a shell connected meanwhile. A shell that exits with code 0, such as a Quit from Retry, isn't relaunched. One that exits with `SHELL_EXIT_RESTART` is relaunched at once, with no crash count, backoff or drawing clear (ipc.md, "Delete everything"). Any other exit, or a process that can't be checked, is handled as dying |
| The brain dies | Its helpers end with it. The shell restarts it once; a second loss within a minute shows Retry. On the Mac the shell owns the brain as a child: it reaps it before any replacement and runs first touch again at the new brain's READY. Uncapped Normal relaunches the same way; Draw and capped starts never relaunch |
| No shell for 30 s, and none being relaunched or still running (Windows) | The detached brain exits with its helpers, so a shell that gave up on a slow brain or quit before it was up leaves nothing behind. The next shell starts a new brain |
| A Claude Code launch's process ends or the brain crashes | Windows terminates the run job and confirms it empty, or the kill-on-close brain job ends it. The next lane call sweeps its folder under the account lock ([claude-code.md](claude-code.md), "Launches"). The Mac guard (host off) ends the run's group, not a descendant that leaves it. Built-in tools are off. A dead or stopped guard can leave the CLI running; a free lock proves only that no holder remains |
| A shell is started by hand | On Windows it finds any running brain through the pipes and the capability. On macOS it starts a new child brain |
| Quit | The shell sends `Quitting`. The brain clears the visible scenes (below), cancels any pending shell relaunch, ends its jobs, deletes the instance capability and exits, then the shell exits. A shell still connecting starts no brain, and tells one it already started once it connects |

## The visible scenes

The visible set is the newest four scenes, by `SceneId`, that belong to a live thread and have
no `scene_cleared` event. Every way a scene leaves the set writes that event, so the brain reads
back at start the set it held in memory:

- the user clears it (`ClearDrawing`);
- a new typed drawing replaces its thread's other drawings, unless its header says `keep`;
- a fifth surviving scene begins: the oldest leaves. Typed replacement/cap victims clear in
  the new first-step transaction, as labelled placeholders already do for their cap eviction;
- a Stop keeps none of a scene's steps: a labelled scene clears with the run's outcome;
  a typed scene's zero cut commits before its acknowledgement, followed by its clear;
- the user quits.

So only a crash, or a shell that restarts, brings drawings back. A scene's id leaves the brain
only once its first step has committed; the run's later steps wait for it without blocking the
core loop. shortcut: on the staged labelled path, a crash between Stop and its outcome loses
which steps Stop kept; typed v1 cuts are already durable before acknowledgement.

```mermaid
sequenceDiagram
  participant S as Shell
  participant B as Brain
  participant DB as Store
  S->>B: Stop, ClearDrawing, Quitting
  Note over B: Quitting latches the quit, whichever pipe ends first
  B->>B: apply the controls already read, in order
  B->>B: end the current run as shell loss
  B->>DB: drain every accepted write
  B->>DB: one ClearScenes: the visible set and every clear not yet durable
  DB-->>B: committed
  B->>DB: close
  Note over B: one deadline, 2 s after Quit was accepted [guess]
```

- **Accepting Quit.** The control reader latches the quit when it reads `Quitting`. If another
  pipe ended first, the same read carries on for up to 250 ms [guess], still applying the
  controls it forwards, so a `Quitting` already in the pipe, even one partly read, is accepted.
- **Windows session end.** Windows ends processes from higher levels to lower, not in two
  passes. `kumochi-process` puts the [shell](shell-nsh.md) at 0x27F and the detached brain
  and its screen, speech and GPU voice workers at 0x27E. Ordinary applications (0x280)
  can refuse before the shell quits or a voice loses its worker. Each process sets its
  own level; refusal is logged, not fatal. The shell runs `finish_quit_by` off the engine
  thread with a 200 ms deadline. This limits its wait; it doesn't extend the time Windows
  gives the brain.
- **One deadline.** Ending the run, draining the writes, the clear and closing the store all use
  the same absolute deadline, and none restarts a budget. Shell loss cancels issue filing;
  Quit clears the drawings before joining that work, still before closing the store.
  Only a committed clear is a complete quit. A timeout or a failed write is logged, without
  content, as incomplete: the scenes come back at the next start, as after a crash. The shell
  isn't relaunched either way.
- **Typed work.** Quit drains in-flight typed lookups, steps and cuts even after their run
  ended. A failed cut has no reply to wait for: clear-all supersedes that debt and Quit waits
  for the resulting durable clear instead. A clear that is not acknowledged is incomplete.

The peek is transient: closing it isn't Quit. Quit lives in the tray and in Settings and follows the same bounded, idempotent link shutdown. See [presence](presence.md).
