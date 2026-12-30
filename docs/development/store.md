# The store

The brain keeps threads, their events and runs in one SQLite file,
`<product>\history.db` in the local application data root (`LOCALAPPDATA` in a release build, the
admitted override or the Known Folder in Gate and debug builds; see [architecture](architecture.md)), through `rusqlite` with SQLite and FTS5 built in. Only the
brain opens it. The code is `crates/brain/src/store/`.

Outside SQLite, these go through functions the brain's `platform` module exports on every host:
the store's presence checks, its empty-store check, and its removals (leftovers, and an
unfinished adoption's copy), and the purge's link, flush, removal and WAL check. Adoption's
publish, flush and confirm already did. Each host keeps
its own bodies, so a host can hold these to the profile's folder without touching the store.
Presence never follows a link at the name: a link whose target is missing counts as there, so it
is opened, not created, and adoption opens the old name without letting SQLite create it, so a
link there whose target is missing fails the adoption and makes nothing. Only the empty-store
check follows a link, except in a held store. The
store's folder is created by pathname unless the store is held. On a parent-bound Mac these
functions, and SQLite's own file calls, act only on the store's names in custody's folder ("The
held store" in [architecture](architecture.md)).

Store errors format as fixed messages and include the extended SQLite code when available.
The typed SQLite error stays available for handling, but isn't exposed through the error chain.
Warnings name the failed operation without including record IDs or SQLite's text, which can quote
private data. Direct purge I/O warnings keep only the error kind and OS code. The shell receives typed
failure replies, not database diagnostics.

NativeShell's own storage is not the brain's store: `window-state/storage.json` in the product
folder keeps the shell's window placement and web storage, and a profile erase removes it with
the folder. It used to sit outside the profile, under the shell's app id in Application Support
(or `%APPDATA%` on Windows), where a throwaway profile didn't isolate it (OSC-1805).

The [panic record check](logging.md) never creates a profile, `logs` or a file. Windows
holds the directory chain and refuses competing writers to the same file, but shares
delete access so a new panic can replace it. On Mac the lookup is relative to admitted
directories and a nonblocking exclusive lock serializes checks.
Neither adapter follows a link or accepts a file with another name.

On macOS the default path is `<Application Support>/<product>/history.db`, beside the
configuration file. The shared OS lookup ignores `HOME` and refuses if it can't provide an
absolute path. Computing it doesn't open the database or create the folder. The native
runtime and direct file-logging startup remain refused.

Only Linux and macOS **tests** may swap at an unbound scratch path. Uncertain publication there
stops the test process before reopen or alias cleanup. A Mac brain measures space and replaces
the store only through custody's held product folder. There's no fallback to the pathname.
On Linux, direct file-logging startup returns `NativeRuntime` before resolving a data path.

## macOS shell-file admission

On macOS the shell's instance lock and file logger use these primitives: startup takes the lock
in the admitted product folder, then starts the logger in the same storage. The owner lives in
shell-core (`platform::macos::Admitted`), so either shell can start it; the logger is
`crates/logging` ([the Mac file logger](logging.md)).

A lock that holds only the product folder's chain, as the parent-bound brain's custody does, reaches
the rest of the folder through that chain without growing it:

- `AdmittedLock::open_logs` makes or admits `logs` under the product folder on descriptors of its
  own, and returns the storage the logger writes to. It checks the chain first, so a product folder
  moved since locking gets no `logs`. A link or unsafe object at `logs` is refused, never repaired.
  For a product-only lock, a later fault at `logs` fails that storage, not the lock's `check`.
- `AdmittedLock::marker_len` reads the length of one plain file directly in the product folder,
  admitted as `marker` admits an erase marker: `None` only when nothing has the name, after the
  product folder is flushed so the absence is durable. A link, a folder, a second name, an invalid
  name or a moved product folder is an error, never `None`. It lends no descriptor.

The macOS shell-file primitives admit an OS-discovered Support candidate without
creating its ancestors. The read-only anchor walk independently requires local, ownership-enforced
APFS volumes; product/log directories and private files cannot cross the Support volume. Legacy
`hold_chain` still refuses every device crossing. A name recheck compares a folder's identity,
owner and mode but not its link count, which moves as subfolders come and go. Private directories require current UID/0700;
lock and log files require current UID/0600, one link, the same ACL/identity inspection, and checked
no-follow/nontruncating relative acquisition. An erase marker isn't held to 0600: `marker` and
`marker_len` take any plain file with one name that only this user may change. Opaque lock/log owners retain their admitted
ancestors, expose no file/descriptor/path escape, and logs support shared-reference append writes.
Creation/open I/O errors are distinct from failed privacy/type/ACL/identity admission.

Retention consumes at most 256 total entries, isolates an exact prefix/date namespace, excludes
the supplied current log by identity, and reports skips/removals/incomplete scans. It checks
each Darwin record's bounds before reading its name and terminator from the held stream.
Ancestor admission failures propagate separately from candidate skips in both retention phases.
Concurrent missing/busy/unsafe/replaced candidates are skipped, without a rotation lock or mandatory new
Darwin unlink flags. Held-directory deletion remains name-based with a check-to-unlink race under
the trusted OS/owning-UID boundary. Neither seven-file retention nor latency is guaranteed.
These primitives do not certify the real anchor or native races, make kernel operations cancelable, or establish a deployment floor or durable flush guarantee.

## Settings

| Pragma | Why |
|---|---|
| `journal_mode=WAL` | Readers don't block the writer, so a purge can copy the file while it serves. A store that refuses WAL doesn't open |
| `synchronous=FULL` | Every commit is durable, so "saved" means the transaction committed |
| `foreign_keys=ON` | Rows can't point at a missing thread or run |
| `secure_delete=ON` | Deleted rows are overwritten with zeros, not left in freeblocks or free pages. Stale cell copies in the gaps a page rebuild leaves are out of its reach, so the purge replaces the file (see below) |
| `temp_store=MEMORY` | Statement journals, which hold the pages a delete removes, never spill to `%TEMP%`. Every connection to the store's files sets it, the authority's, the helper's and the purge's included, since a held store refuses temp files |
| `wal_autocheckpoint=0` | A commit never copies the WAL into the file itself; the checkpoint helper does that off the store thread (see [Page reads and checkpoints](#page-reads-and-checkpoints)) |

## Tables

| Table | Holds |
|---|---|
| `threads` | Title, timestamps, `state` (`live` or `deleting`), `deletion_generation`, `kind` (`main` or `thread`), `title_source` (`words`, `model` or `user`), and the nullable `model` and `effort`. `AUTOINCREMENT`, so a deleted thread's id never comes back for a new thread that late work could be mistaken for |
| `runs` | One per user turn: thread, `state` (`active`, `done`, `interrupted`, `failed`), reason, timestamps. `AUTOINCREMENT`, so a run id is never issued twice, even after the thread holding the highest one is deleted. Since version 6, a spoken run's heard point ([voice](voice.md#a-spoken-run)): `heard_segment`, `heard_sample` and `heard_text`, all NULL (unknown) or all set. Since version 8, `screen` records only a screen hold's outcome, never picture bytes or the recipient. A held picture starts as `pending_attached` (window), `pending_screen` (screen) or `pending_image` (an image the user attached to a typed message). None shows a mark, even in an ended run. Before the first send carrying that picture gets a transport grant, the store commits the corresponding `granted_*` class and the coordinator rechecks admission. A write attempt settles it as `attached`, `screen` or `image`; those marks never change. A send proved unsent restores pending if the same picture may still go, or records `unsent` when no request carried it, or the applicable omission (`withdrawn` or `model_cant_see`). Other omissions (`not_ready`, `nothing_there`, `cant_share`, `unreadable`, `too_large`, `changed`, `mirrored`, `not_permitted`) are written with the turn. If an authorization is still unsettled, terminal history shows a conservative mark and recovery converts it to the sent class. Recovery clears all pending classes instead. This can over-report if Kumochi exits after the authorization commits but before the first write or its unsent settlement commits. Unknown or NULL values show no mark; older builds also don't recognize the new authorization classes. An older build shows no mark for any of the three `image` values and leaves a pending or granted one for a newer build's recovery. `unsent` shows no mark and no picture line, and an older build reads it as no screen at all, with the ordinary retry. Since version 10, `protected`: set in the transaction of each scene step the run writes, 1 once a step came from a run whose request carried a picture or a protected digest, 0 while every step was public. NULL for a run that wrote no step and every older run; NULL and 1 keep its scenes from every model after a restart |
| `runs`, since version 19 | `repeats`, the failed user event a run's turn repeats, and `repeat`, how (`try_again` or `ask_again`): both set or both NULL, NULL for every other run and every older one. A unique partial index lets an event be repeated by one run at most ([Repeats](#repeats)). |
| `runs`, since version 21 | `cloud` (1 when every cloud model may read the turn), `local_tag` (the local server it was stored for) and `sent_on` (`connection/model`: the cloud model the user sent words for a local one on to, until they reach it). At most one is set, and none means nobody knows who it was for ([Who a run is for](#who-a-run-is-for)). |
| `runs`, since version 23 | `written`: 1 when the person typed or spoke the turn's words, 0 for words Kumochi composed ([an ask about a drawing's part](runs.md#asking-about-a-part)) and for every older run, since nothing says who wrote those. A repeat copies it. Chat offers to play a video only for a path in a turn marked 1 |
| `threads`, since version 22 | `app`: the name of the app a task was started from ([the app a task is linked to](#the-app-a-task-is-linked-to)). NULL for Kumo's thread, every task started another way and every older one |
| `events` | Thread, run, kind (`user`, `assistant_text`, `scene_step`, `revealed`, `scene_begin`, `scene_cleared`, `scene_cut`, `task_deleted`, `model_changed`, `turns_left_out`, `older_left_out`, `fell_back`, and a model round's `output_item` and `tool_result`, whose JSON `body` holds the native item with its connection, or the call id and its result, with no searchable text), searchable `text`, JSON `body`. A trigger refuses updates. An event's run must be an active run of the same thread, so a late completion after a run ends is refused; scene clears, v1 cuts and the `revealed` of a late Stop are written without one. A `task_deleted` note goes in Kumo's thread with no run and no text: it keeps no title, so a deleted task's name still leaves the files with it. Its `body` is `{"hidden":true}` when the task was kept from Kumo's requests whole ([who a run is for](#who-a-run-is-for)); that note is only for the page, and no request reads it. A `model_changed` line has no run and no text; its `body` holds the choice's stored model, effort and connection, or nothing when a task went back to the default. A task's goes in with its choice, in the same transaction. Kumo's default lives in the settings file, so its line goes into Kumo's thread after that file commits: a failed insert leaves the setting standing with no line, since the line is a note and the settings are the authority. Only the user's own change writes one; the brain's repair of a withdrawn default doesn't. A `task_stopped` note goes in Kumo's thread with no run and no text, in the same transaction as the outcome of the run it stopped: for a turn that replaces a task's run directly, the user's turn names that run (`replaced` on `BeginTurn`) and the note is written with the turn; for a repeat admitted behind the run, it follows that run's `EndRun`. Its `body` holds only the task's thread and stopped run ids (`{"thread":…,"run":…}`, at most 64 bytes, read strictly or the page fails). The store writes the note only when that exact run is stored ended as replaced, sent or not, in a task and the turn is in Kumo's thread. Nothing is inferred from run ids, which a restart can issue again when a replacing turn never committed. A brain with the page-kind filter skips the kind; an older one fails the page. A `turns_left_out` line has no run, text or body: it's written in a turn's own transaction, just before the turn, when the thread's newest run is one that turn's model isn't sent ([who a run is for](#who-a-run-is-for)). An `older_left_out` line is as bare: it's written once for [an admitted request missing unsummarized older turns](engines.md#compaction), unless the run cancelled its own thread's summary. Only a `model_changed` line lets it repeat. A run whose turn is older than the thread's newest `model_changed` line writes none. A `fell_back` line belongs to its run and sits between the turn and its answer; its `body` holds only the reason, the cloud connection and the local model's display name (at most 512 bytes, read strictly or the page fails). Every build that knows version 21 filters page kinds, so an older one skips it and the version stays |
| `events_fts` | FTS5 over `events.text`, kept by triggers, with FTS5's `secure-delete` on so a deleted row's entries leave the index at once. A deleted term can still survive whole as an `events_fts_idx` separator key until the purge rebuilds the index (see below) |
| `purge_pending` | One row while deleted contents owe a purge, written with the content removal and cleared in the clean copy. Leftover files still count as owed cleanup after the swap |
| `summaries` | Compaction's summaries: thread, `first_event`, `last_event`, `text`, the nullable `model` (none for the fixture), `created_ms`. Derived, so no full-text index: search finds the raw events, which stay. Inserted only while the thread is live in the deletion generation the summary was read in, so a delete during compaction stores nothing; the builder reads the newest. A deleted task's summaries go in the deletion's second transaction, and the purge clears their leftover copies like the events'. Version 4 |
| `tool_calls` | The tool-call ledger ([tools](tools.md)): one row per committed call, keyed by run, `route` (`model`, or `mcp:` and the launch id) and the caller's id, with the tool, a SHA-256 of the parsed arguments and the tagged result, capped at 65,536 bytes (not characters). Written in the same transaction as the call's own write, and only while the run's thread is live. A history result holds references, never text, and nothing here is indexed. A deleted task's rows go in the deletion's second transaction. Version 5 |
| `actions` | Issue actions ([issues](issues.md)): thread, `version`, the `stage` as JSON tagged by `kind`, the bound `repo`, `account_id` (canonical decimal text) and `account_login`, the exact `title` and `body`, the offered `approval`, the last `consumed` revision, `uncertain` and `created_ms`. `AUTOINCREMENT`, so a draft id is never issued twice. A deleted thread's actions go in the deletion's second transaction. Version 7 |
| `approval_mark` | One row: the highest approval revision ever issued. Deletion and purges never touch it, so no revision is issued twice. Version 7 |
| `task_attention` | Sparse index of live task IDs, the priority of their saved mark, and last real activity; no titles, run results, or age state. Version 17 |

On a `ChatGPT` output item, `public_draw: true` in the stored round envelope means the writer
recognized ordinary overlay records and the run had received no protected screen context.
Without that marker, a draw may be protected regardless of its surface. Old native rows still
decode, but their draw pairs require image capability because they lack this provenance. The
marker is not part of the provider item.

The coordinator issues thread and run ids itself, above `high_water()` (the highest ids in
`sqlite_sequence`, deleted ones included), and the store refuses any id that isn't new. A whole
user turn (a new thread when there is one, the run, and the user's text) is one transaction.
`create_task` reserves its id first, raising the threads row of `sqlite_sequence` in a commit of
its own, so the id is issued before its task exists; a purge's copy keeps `sqlite_sequence`, so
a reservation with no row behind it outlives a purge and a restart ([tools](tools.md)).

Later slices add assets, sends and cleanup jobs, each as a
new migration. Migrations are numbered by `PRAGMA user_version` and run forward only, and a
brain refuses a file whose version is newer than it knows.

The ordinary open migrates to version 23, all pending migrations in one transaction, so a crash
leaves the file at the version it had. Version 23 adds `runs.written`. Version 22 adds `threads.app`. Version 21 adds `runs.cloud`, `runs.local_tag` and
`runs.sent_on` (see below). Version 20 adds the `local_tags` table (see below), so
builds that know 19 refuse a file that may hold a tag's identity. Version 17 adds the Done acknowledgement and task attention
index (see below). Version 16 changes no tables: older builds refuse a store
that can contain `note` events. Version 15 adds `threads.local_tag` (see below), so builds that
know 14 refuse a file that may hold a bound local task. Version 14 adds
`threads.model_choice_rev` (see below). Version 12 adds the `chatgpt_recovery_context` table, and
13 changes no schema: builds from before the profile's writer lock know at most 12, so they
refuse the file instead of writing history without the lock. A file at 12 moves through 13 to 23
in that one transaction. Nothing writes or reads that table, so it stays empty; a row an older file holds (a tag
and two IDs, no conversation content) is kept and changes nothing. A compile-time assert keeps
the current version above 12.

Version 13 stops an earlier build from opening the store, not one that already has it open. An
old Brain still running in another Windows session without the lock (its vault had not opened
yet), or one paused inside its purge, acts on its store's fixed names whenever it resumes, even
after the new Brain has exited: it can write beside the store, move a stale purge copy over it,
or delete the snapshot a purge is reading. So the store moved from `kumochi.db` to `history.db`,
a name no such build knows, and the old names are never read again:

- **Adoption, once.** Only a create-capable open (`Store::open`) of a file named `history.db`
  adopts; `open_existing` and a store under any other name never touch the old name. Such an
  open that finds no `history.db` opens `kumochi.db`, creating it empty when it's missing, with
  `locking_mode = EXCLUSIVE`, no busy wait and no checkpoint at close, and runs
  `BEGIN EXCLUSIVE; COMMIT` before copying it with `VACUUM INTO history.db.adopting`. In exclusive
  locking mode that lock outlives the transaction, in rollback mode (an old build's purge leaves
  its new copy there until it reopens it) as in WAL mode, so a reader or writer already in the old
  file refuses the copy (`Shared`), and the brain exits as `ProfileBusy`, exit code 75, the same
  refusal as when another session holds the profile lock; one that arrives later finds the file
  busy until the copy is published. That covers a missing old file too: an old build that creates
  it first is copied, and one that comes later can't commit there before `history.db` exists.
  An old file the start made itself, with an exclusive create, is removed as soon as the copy is
  confirmed, so a fresh profile is left with no old name even when the start exits before the
  store thread sweeps; one another process made first is found, and kept for the sweep. The
  copy reads the old file's WAL, so commits a crash left only there are carried. The copy is
  synced, then renamed to `history.db` without replacing a file already there (`MoveFileExW`
  without `MOVEFILE_REPLACE_EXISTING` on Windows, `renameat` with `RENAME_NOREPLACE`, or
  `RENAME_EXCL` on macOS), and confirmed: written through on Windows, then the file flushed,
  which is how Win32 documents storing a file's metadata changes (it documents no folder flush);
  a full flush of the folder on Unix (`F_FULLFSYNC` on macOS). Unix never opens the file to
  confirm it, since its contents were flushed before the rename and closing any handle on it would
  drop the POSIX locks this process holds there, SQLite's included. Windows can: SQLite's locks
  there are `LockFileEx` ranges on its own handle, which another handle's close leaves alone. On
  Windows a sharing violation, such as a scanner reading the new file, is retried for about a
  second each before the copy's flush, the move or the confirm refuses. A volume with no no-replace rename
  (SMB, NFS, FAT or exFAT) refuses as `Adopt`; a hard-link fallback would help only NFS, so none
  is taken. The ordinary open,
  migration included, goes on from there. Its old schema version moves forward as any other
  file's.
- **Every interruption starts over, and nothing is swept unconfirmed.** Until the rename the old
  file is unchanged and the next start copies again, first removing any partial
  `history.db.adopting` and any `-journal`, `-wal` or `-shm` left beside the missing `history.db`,
  which SQLite would otherwise replay into the published copy. `SQLITE_FULL` during the copy, or a full volume while flushing or
  publishing it, refuses as `AdoptNoRoom`; any other failure as `Adopt` or the SQLite error, each
  leaving the old file as it was. A failure, or a crash, after the rename can leave `history.db`
  in place but unproven on disk, so every start that finds both `history.db` and `kumochi.db`
  confirms `history.db` again before the store opens, and refuses as `Adopt` while that fails:
  a found old file is removed only by a store that opened, so only after a start confirmed the copy. A
  purge an old build left mid-swap (`kumochi.db.purge-old` beside a missing or empty `kumochi.db`)
  refuses as `Retired` before anything is created, as for the store itself.
- **The old names are swept at every start.** `kumochi.db`, its `-wal`, `-shm` and `-journal`,
  its purge files and an unpublished `history.db.adopting` and its side files count as the
  purge's leftovers, so the store thread removes them as soon as it starts, and again at each
  start, since a late old build can make them again; while one still holds them, the removal and
  with it any owed purge is retried later. A database file that can't be removed keeps its
  journal and WAL until a later sweep removes it first, so an old build can never reopen it
  without its newest commits, such as a purge's deletion. Erase counts all three names as history,
  and the drawing replay's untouched check refuses a folder with any of them.
- **Builds from before the move** find a `kumochi.db` that's empty or gone and start with empty
  history once the sweep has run; whatever they write there is removed by the next start of this
  build and never read. Until the sweep succeeds, after a crash or while another process holds the
  old file, an old build still finds the history as it was before the move, and a deletion made
  there isn't carried to `history.db`, nor one made in `history.db` back to it. Going back means
  restoring the whole profile.

Any migration also runs on a connection in exclusive locking mode with no busy wait, so a tool
holding `history.db` open refuses an upgrade as `ProfileBusy` rather than migrating beside it; a
file busy at any step of the open is refused the same way. Every later attach checks the version:
a swap's reopen and `reconnect` refuse an older file (`Replaced`) or a newer one
(`NewerSchema`), and the store stays unavailable, as after a failed reopen. This doesn't recover
writes an overlap lost before the move, or guard against SQL or file copies from outside Kumochi.

**Scenes** are events, so they need no migration. A run's first step writes `scene_begin`, whose
event id is the `SceneId`; `AUTOINCREMENT` keeps it unique even after a deletion, and a
rolled-back id is never seen because no id leaves the brain before its commit. Each `scene_step`
body names its `scene`, `index` and `label`, and `scene_cleared`'s body names its `scene`. A
clear is one immediate transaction, so a busy store makes it wait rather than fail. At start,
after the recovery scan, one read rebuilds the visible set (see [processes](processes.md)) from
live threads only: a step that doesn't decode is skipped and logged without its row ID or
content. The threads panel's pages leave `scene_begin` and `scene_cleared` out.

Search takes the user's words as one quoted phrase, so FTS5 query syntax in them is plain text,
and never returns a thread being deleted.

### Typed v1 drawings

`store/drawing.rs` keeps typed drawings separate from the staged labelled placeholders above.
A typed `scene_begin` stores the immutable header and layout version in `body`; its first
`scene_step` and its selected `scene_cleared` rows are in the same immediate transaction.
Each clear uses its victim's own thread. Any failed insertion or commit rolls back all rows;
a commit whose reply is lost is reconciled by recovery, never by retrying the call. The dying
memory/shell need not match the committed set before disconnect. Later steps carry the scene id, lifetime revision,
layout version and original typed step. A screen scene's steps are stored without their boxes,
under its stamped header ([tools](tools.md), screen scenes). An effective `scene_cut` stores the authoritative
activated bound and finished handles. Identical cut retries are idempotent. All these rows
have NULL `text`: drawing content never enters FTS or a page's text, and pages omit cut metadata.
Every drawing SQL or JSON failure becomes a fixed, source-free error, never a parser diagnostic.

The drawing write doesn't append reply text. Round and outcome writes keep drawing narration
in order with surrounding assistant text. Model draw narration uses the existing
`assistant_text` kind; its `body` can carry the provider call ID for native replay.

Repair `note` events use the text column but aren't part of the answer. A legacy step commit,
round write or outcome writes them in order with reply and narration. Native Responses replay
uses the provider's own items, not a second copy of their notes. Anthropic key replay puts notes
beside their calls; text fallback keeps them as separate assistant items. A local task's context
refuses a run containing a note. Event pages return notes as a distinct kind; they are not copied
as reply text or returned by search, recall or compaction. Their rendered bytes count toward
the history budget when replayed.

A `tool_call` event records a settled call's run-local number, tool category and outcome in
its body, with no text. It is not the result used for model replay or the `tool_calls` ledger
that prevents re-execution. Model rounds commit activity with their results. MCP activity
waits for the coordinator to settle an answer under the live launch's authority, then buffers
until the next flush or run outcome. An MCP result can commit before an interruption, but if
its acknowledgement comes too late to settle an answer, it creates no activity row. This does
not prove the child consumed the answer. Pages show the order of
stored events, which can differ from delivery order around drawing and MCP writes. Version 18
adds no DDL; it keeps earlier page readers from opening a store containing the new kind.

The canonical reducer is the single writer and validates admission and cuts. The store checks
run/thread membership, first-step name reservation, the encoded-body cap and retry identity
by scene/revision; appends and cuts do not reload or replay earlier drawing content. A new
scene's first step waits for every earlier typed clear to commit, including a failed user
clear and one that came while the step was being laid out: a step ready to write waits in the
pending slot, and a Stop, user clear or delete ends it there. A step its layout refuses has nothing
to write, so it ends at once. Replacement/cap eviction itself is atomic with the first step, so
recovery never has to hide an uncleared visible scene to fit the cap.

Turn context doesn't read drawings from the store. When a build starts, the coordinator asks
the drawing reducer for the thread's `Drawings on screen` line and passes it with the build,
so headers and objects come from one place at one moment: a step still in the store isn't
listed, and a cleared scene leaves the line at once. A committed step the shell then can't
prepare stays listed until its failure cut arrives. Each visible scene of the thread, oldest
first, gives its complete begin header and its surviving objects as `[id, kind]` in put
order, never step content, positions or labels. The pairs of every scene share one 8 KiB cap,
a comma each. Scenes take room newest first, each from its newest object back to the first
pair that doesn't fit, so an older scene may still list small pairs after a newer one ran out.
A scene that lists fewer than it holds adds `"more"`, the count left out. The reducer renders
a public line and a line per recipient of a stamped scene, each with its own cap. A scene is
stamped, whatever its surface, when a run whose request carried a picture or a protected
digest drew it. Once the build knows the turn's model, it chooses a stamped line only for the
exact route, sign-in generation and model slug the material was sent to, and only with a
positive image fact. An unknown or mixed scene recipient gets no metadata. A scene restored
after a restart is public only when every run that began it or wrote a step into it has
`protected = 0`. This does not filter user or
assistant prose, including screen-step narration re-read by recall or compaction, or same-account
native ChatGPT replay, whose stored arguments can retain object ids and whose size-error result
can contain picture dimensions. The line goes after Local time in the
current user item, and the empty `[]` line overrides stale references after
Esc. The complete rendered item, including outer JSON escaping, counts against the ordinary
request bound; the line's `Debug` shows only its length, and it is never logged.

History reads one scene back on the page reader, in one snapshot, to show it again
([IPC](ipc.md#a-stored-scene-for-history)). It answers only for a live thread's settled scene:
one with a later `scene_cleared`, a typed overlay `scene_begin` at the current layout version,
and a full ordered log within recovery's caps that replays as recovery replays it, final budgets
included, and leaves something to show: a zero cut, or one revealing no object, doesn't. Anything
else, including a row in the thread naming no scene that began before it, reads as nothing to
show, so a damaged cut can't bring back the steps it discarded. It never clears or writes; a
failed history read leaves the scene as it is.

Recovery reads the newest four uncleared scenes of live threads and their full ordered logs,
then replays the survivors together against one global budget. A corrupt, oversized,
unsupported or invalid scene is omitted whole, logged by row id only and cleared durably;
other scenes still recover and drawing recovery never prevents the brain from starting.
If the query itself fails, typed intake stays unavailable until restart and Quit reports
incomplete: the brain cannot claim it cleared a visible set it never read.
A row whose scene id cannot be read affects only candidate scenes in its own thread that
began before it. A durable zero cut excludes its
scene even if a crash prevented the following clear transaction. Names remain reserved in
the thread's history after a clear or eviction. Reads cap each body at 8 MiB, each lifetime
log at 128 entries and its aggregate bodies at 32 MiB. SQLite's `octet_length` checks a stored
body's byte length before materializing it for JSON checks or copying it into Rust. Typed storage is
decoded directly rather than through the model's 32 KiB record parser: canonical JSON can
expand a legal record. Numeric decoding preserves exact f64 round trips.

## The main thread, titles and model choices

Schema 3 adds four `threads` columns, each with `ADD COLUMN`, so no table is rebuilt and older
rows read as `thread` and `words` with no model:

| Column | Holds |
|---|---|
| `kind` | `main` for Kumo's thread, `thread` for a task. A unique partial index allows one `main`. It keeps these two values for good: changing a `CHECK` rebuilds the table, so later facts (origin, parent, archive) get their own nullable columns |
| `title_source` | Who wrote the title: `words` (the first turn's first line, from `BeginTurn`), `model` or `user` |
| `model`, `effort`, `connection` | The saved route, model and effort. Version 9 adds `connection` and backfills selected older rows as ChatGPT. Only three unset fields mean no choice; a partial row, invalid slug or unknown connection fails the read rather than falling back to another model. Pages retain the saved route/model independently of sign-in and catalogs; an unknown effort displays Medium without changing the saved row. An unknown connection fails the whole thread list and search read, so a new connection kind needs a schema version that older builds refuse. The spellings `chatgpt`, `anthropic_key`, `claude_code` and `local_chat` come from the kind's [facts](runs.md#connection-facts), which round bodies' `kind` shares. The choice of a local model is saved only while its server is ready and serves it. A turn whose route is local and that arrived with no local server saved fails as `LocalOff` before its text, title or thread is stored; while the switch is off, none counts as saved. One to a saved server that isn't ready is stored, then [waits for its check](engines.md#the-local-servers-check). So does one in a thread with no saved route while the default may name a local model but can't be used (an unreadable settings file, or a malformed local default), as `ConfigUnreadable`. These refusals keep nothing, so the shell returns the typed text to an empty composer. A thread with no saved route follows the default the settings hold as the turn is written; with none saved and no ChatGPT account, that's the model of the saved local server. Any live thread's choice may change, whatever turns it holds. A task that follows a local default is set to that model by its first local turn, so a later cloud default, such as after a sign-in, never moves it to a cloud model by itself; only the person's own change does. Kumo's chat keeps following the default. |
| `local_tag` | Version 15. No longer written or read: it named the one local server a task was tied to. Version 21 gave each of that task's runs the tag, and the run is what says who a turn is for |

A turn for a local server (`Store::begin_routed_turn`) needs a live thread whose choice, its own or the
default's, is `local_chat` with an effort this build can run and the arriving server's own name. It's
refused with nothing written for the zero tag, for another server than the choice names, for a screen
the coordinator didn't take for that server while it takes pictures, or when no local server was saved
as it arrived. That server needn't be ready. A screen it did take goes in the run's row as a held
turn's does.

`local_tags` (version 20) records each local tag's identity: `tag`, the eight bytes a run's
`local_tag` holds, with the `endpoint` and `model` it named. `bind_local` reads it in the turn's
transaction. A row that differs from the arrival's endpoint and model refuses the turn as moved;
a missing row refuses too when any run still names the tag, since a turn from before version 20 has
an unknown server and is never adopted by a new endpoint; otherwise the bind writes the row.
The row goes when the last run naming its tag is removed, in the same transaction as that
delete, so the table returns to zero with them. The check's probe keeps no memory of
tags: a reused tag can become ready again, and this row and the engine's admission against
the run's frozen arrival identity are what refuse the send.

### Who a run is for

A cloud model is never sent what was said to a model on this computer, or what that model said,
drew or was told by a tool. A local model may read what was said to cloud ones, as text, but not
another local server's words. The store decides it from the run, not from the thread's choice now:
each run records who its turn was stored for, and `Reader` names who asks.

| Run | A cloud request reads it | A request to local server *t* reads it |
|---|---|---|
| `cloud = 1` | whole | its messages, without rounds or notes |
| `local_tag = t` | never | whole |
| `sent_on = m` | only a request of model *m* that answers this very run | its messages |
| another server's tag | never | never |
| none (unknown) | never | never |

Version 21 marked older runs `cloud`, except in a task saved on the local route, whose runs took
the task's tag, or stay unknown when it has none. A writer that doesn't say leaves its run unknown.

- **Words sent on.** Words written for a local model that the user sent on to a cloud model by name are
  stored with `sent_on`, not as the cloud's. `Store::reached_cloud` is the only thing that ever makes a
  stored run `cloud`: the coordinator queues it (`StoreOp::ReachedCloud`) once a request that carries
  the words may have written any of itself, and it applies only to the model `sent_on` names. The send
  says so (`SendWrote`): Claude Code's as its seed's first chunk is admitted, a ChatGPT or Anthropic key's as
  its upload ends or is cut. What the round says proves nothing: Claude Code can speak and stop before
  any of its seed is let through. A summary's rewrite doesn't carry them, so it doesn't count. Words sent on
  with a screenshot or an attached image follow the same rule. A turn refused, stopped, replaced or
  lost with nothing written stays local for good, and so does one whose mark couldn't be written or
  whose brain ended before it heard of the write. When the mark lands after the run ended, the
  thread's page is announced again.
  Until then other threads aren't told of that turn, or of the whole task when it's the first, and the
  task's own cloud requests leave that run out.
- **Kumo's chat and a task** can each hold both kinds, so `Snapshot::conversation` filters their runs,
  and `first_ask`, `uncovered` and `span` make a title and a summary from the cloud's alone. Nothing
  ties a thread to a model: its next turn goes to whichever its choice names then.
- **A turn keeps its model.** A change of the thread's choice doesn't touch a run under way, whose later
  requests keep the model it started on. While the first build of a turn that arrived with a local
  server saved hasn't read its model, the change waits for that (`Coordinator::turn_waits`), so the turn
  isn't read as another model's. It never waits for the server to load that model. A turn sent after the
  change is stored after it, so it goes to the new model. A picture already on its way when the change is
  asked for goes to the model it was sent to, or to none: its message is refused when the change is stored
  before its model is read, and its run fails when the first build finds another model picked. While the
  change is unanswered the shell sends no other picture.
- **What Kumo's cloud requests are told of a task**, by search, `read_history`, the task list and
  quoted results, is worked out from its cloud runs alone (`CLOUD_EVENT`, `CLOUD_USE`): the hits and
  whether there are more, the events and where a range goes on, the last use and so the list's order,
  whether it's working and how it ended. The whole task is left out, title included, when its first
  run isn't the cloud's, since its title may be those words, when its choice is local now, or when it
  holds words no run wrote (`LOCAL_THREAD`), and its deletion note is shown to the user alone. A first
  run that fell back was meant for a cloud model, so it hides the task only while `title_source` is
  `words`: a title from an eligible cloud connection's background job or one the user typed brings
  the task back, without that run. A task `create_task` made has the title source `model`
  from the start, so it shows at once after its first turn falls back. Asked for by id, in a read, a
  search or a `focus`, a hidden task answers what an id with no task does. That includes the task's own cloud requests, since
  a read shows the title. While no stored run is anyone but the cloud's, a query looks no run up row by
  row. A title the user typed can reach a cloud model, as any task's can, whatever the task holds.
- **Repeats.** A turn is sent again only to a reader that may read it. One that isn't the cloud's goes to
  a cloud model only when the user sent it on to that model by name, and the repeat is stored with
  `sent_on` like any other such turn; without the name it's `Unasked`.
- **A turn that fell back** ([runs.md](runs.md#falling-back)) was stored as the cloud's. `Store::fall_back`
  gives its active run the local server's tag and writes the `fell_back` line in one transaction, so no
  cloud request reads it from then on, whatever the cloud was already sent. It takes only a live
  run in a live thread that isn't a local server's yet, under a tag that names that same server, and
  otherwise writes nothing. A `turns_left_out` line the turn was stored with goes when it's about turns
  this server does read. The turn's page kind on failure is `FailedLocal`, and since its words were
  typed for a cloud model, they may go to one again, when the user names it.
- **Drawings** carry who drew them ([the local engine](engines.md#the-local-engine)).

The chat shows the `turns_left_out` line where a turn's model isn't sent the ones just before it.

`StoredChoice` separates structural decoding from admission. Page display never contacts a provider.
An unknown effort is refused for execution, as the by-id read calls it unavailable, rather than
running the page's placeholder or a default; catalog membership is checked by the coordinator. Context, background-job and hold reads return the
saved or default selection on any connection, and admission decides whether that connection can
answer (runs.md, "Availability"), so nothing on another connection reaches the ChatGPT engine. A
ChatGPT catalog refresh
also preserves an explicit default on another connection. Missing/deleted threads are errors,
not an unset selection. This replaces the old unknown-effort-to-default-model fallback.

- **The main thread** is created by the recovery scan when it's missing, after unfinished
  deletions and before `high_water()` is read, as one statement of its own. A start cut short
  before it commits leaves no row, and the next start creates it. `Store::main_thread()` reads its
  id, which the coordinator and every `SettingsView` carry. Its stored title stays empty: the shell
  labels its row from the assistant's name in the settings it received, so one name lives in one
  place. Nothing deletes it.
- **Titles.** `SetTitle` changes only a live task, never the main thread. A user title replaces
  any title. A model title applies only while `title_source` is still `words` and the deletion
  generation is the one it names, so a model title that arrives after a rename, a hide or a
  removal changes nothing. `SetTitle` answers `TitleSet` with whether it changed the row. The
  title job reads a task's first ask with `Snapshot::first_ask`, which finds nothing once the
  title isn't first words. A later `BeginTurn` on an existing thread never touches its title or
  source. Neither a rename nor a model choice moves the thread in the list.
- **Model choice.** `SetModel` stores a live thread's `connection`, `model` and `effort`, or clears
  all three to NULL so each later run uses the global default current when it starts, never a copy
  of today's. Kumo's main chat takes it like a task. Version 14 adds `model_choice_rev`, 0 for every
  older row, saved choices included; each Set or Clear reads it and writes the choice with the next
  revision in one immediate transaction, refusing with nothing written once it can't advance. The
  worker answers `ModelSet` with the committed `ChoiceRead` only after the write: `Found` with the
  written choice and revision, `Missing` for a hidden, missing or unrepresentable id, `Failed` for a
  failed write or an operation refused before the store. `Snapshot::model_choice` is the by-id read.
  A change waits for a turn of its thread that isn't in the store yet, and for one sent on to a cloud
  model by name, or that arrived with a local server saved, until its first build has read its model.
  An unknown effort reads as `Unavailable` and a run refuses it, matching that read; a list row still
  shows it as Medium. Neither write touches ordering, activity or history. Write failures log only
  fixed text.
- **Deletion and the purge.** The four columns live in the `threads` row, so deleting a task's row
  removes them with it, and the purge's `VACUUM INTO` copy carries the kept rows' columns over
  unchanged. No table is added, so `store::delete`'s table list and the remnants scan need nothing
  new. A test plants a renamed title and a model slug, deletes, purges, scans every file's bytes
  and restarts: neither survives, and a kept task keeps its choice.

### The app a task is linked to

A task started from an app keeps that app's name in `threads.app`, and nothing else about it: never
a window's title, a path or an id. The name is only a label. It grants no capture, control or
microphone access, and Kumochi looks nothing up with it.

- **Written once.** `Store::begin_linked_turn` writes it in the transaction that creates the task.
  Nothing changes it later, and it leaves the files with the task's row.
- **Read by the task alone.** `Snapshot::linked_app` gives it to the task's own requests, which say
  it in one line of the current turn. The app chose the name, so it's quoted as one JSON string and
  the line says it is never an instruction. Kumo's chat, other tasks, titles, summaries, search and the
  task list never read it.
- **Shown to the user.** Each task row of a page carries the name for the open task's head. The bar's
  notice row leaves it out.
- **It follows the first message.** A model is told the name only if it may read the message that
  brought it, or a repeat of that message ([who a run is for](#who-a-run-is-for)). Words for a
  model on this computer that never reached a cloud one keep the name local too.

## Page reads and checkpoints

The [threads panel](panels.md) reads bounded thread, ranked search, and newest-first event pages
on the page reader: a thread beside the store thread with its own read-only, query-only
connection (`temp_store=MEMORY` too). So a long search never holds up a write queued behind
it. Each read uses one snapshot transaction, finished before returning, so no snapshot outlives it.
Reads neither stop the purge's copy nor postpone it: a page request never reaches the store
thread's queue, so it doesn't reset the quiet deadline an owed purge waits for.

An event page selects only the stored kinds it shows, listed once in `PAGE_KINDS` with how each
reads (`store/pages.rs`). A kind a newer brain wrote is skipped, so an older brain still reads the
rest of that thread; a shown row whose fields are malformed still fails the page. A new shown kind
joins with one line in that list.

A task page's search materializes at most `SEARCH_HITS + 1` (200,001) ranked hits before the
join and grouping, counting hits in notes and tool calls that it doesn't list. It answers
`Narrow` when the extra hit is present. This bounds the rows handed to the join and grouping,
not all FTS5 work: BM25 computes document frequencies over all matches for each query phrase,
including matches beyond the cap. The existing 1.5 s read budget (the 2 s lease less
`PAGE_ANSWER`) still covers the wait behind earlier store work and SQL.

On the reference machine, `measure_task_pages` kept the cap at 200,000 for these cases. It used
an opt-level 3 test build (release builds refuse the test hooks) and 10 reads per case, with no
other builds and roughly 20–25% CPU load before the run. Memory is the largest sampled rise in
private process bytes over the sample just before the read window. It includes SQLite's temporary
work but is not an isolated SQLite allocator peak.

| Matching events | Matching tasks | Result | Mean read | Sampled private rise |
|---|---:|---|---:|---:|
| 200,000 | 20,000 | Window | 227 ms | 15 MiB |
| 500,000 | 50,000 | Narrow | 278 ms | 16 MiB |
| 1,000,000 | 100,000 | Narrow | 357 ms | 16 MiB |
| 200,000 | 200,000 | Window | 488 ms | 19 MiB |
| 1,000,000 | 1,000,000 | Narrow | 516 ms | 18 MiB |

The reads stayed below the 1.5 s budget on average in these fixtures. With the same cap, more
phrase matches still cost time, and wider task fan-out adds grouping and per-task work. These
are measurements of the SQL read, not guarantees for a cold store or a contended page lease.

The plain task list and ranked search attach task facts after selecting their rows. In the same
snapshot, an indexed lookup reads each selected task's latest run by ID. Activity is the latest
of the stored thread update, run start and real terminal time; the time written by crash recovery
is excluded. A task falls asleep strictly after five days without real activity. Reading a page,
renaming a task, or acknowledging Done does not change activity or the list's ordering keys.
Each listed task also carries `last_line`: the first non-blank line within the first 800 bytes of
its latest non-empty user or assistant text, read as GFM markdown and kept as plain text: no
heading, emphasis, list, quote or fence markers. A link keeps its text and an image its alt text;
HTML stays as written, as the reply view shows it, and so does a reference link defined past those
bytes. The line is trimmed and cut to 200 bytes at a character boundary.
A latest reply of only spaces gives an empty line. The read seeks the `(thread, id)` event index. It's user content, so `ThreadRow`'s Debug leaves it out. Kumo's chat and the
bar's row carry none. The Tasks tab's counts come from one aggregate over the same facts.

Pages and the saved bar candidate use the same facts. The latest interruption or failure needs
attention, as does a filing review with an offered approval on a Draft or Failed action. The filing
lookup uses a partial index by thread, so old and in-flight issue actions don't take part. Otherwise
the latest completed run is Done until the thread's `opened_done_run` matches it. A single update
compares that acknowledgement to the exact latest Done run of a live task; it never changes the
saved outcome. Kumo's chat has no task fact or saved mark.

Version 17 builds the bar index once from existing tasks. Writes that can change a mark refresh its
index entry in the same transaction; hiding a task removes the entry before deleting its history.
Reconnect and other bar refreshes seek the top awake Needs You task, then Done if none qualifies,
breaking ties by most recent activity and highest thread ID. Both seeks constrain priority and
activity before taking one row, so neither expired marks nor unrelated history have to be scanned.
The winner's current title is read in the same statement and capped at the thread-title limit.
A new completion can briefly take the bar ahead of that saved ordering. Its read targets the
exact committed run and returns nothing if that run is no longer the latest awake Done.

A page marks a user event as failed only if that event's own run is stored as failed, or was
stopped or replaced before anything could carry it. A message recorded as not sent or not accepted
loses that mark once a later turn may have carried it (below).
The existing run-end transaction can save a closed connection cause and delivery proof
in `runs.reason` along with the last events, as `connection/{cause}/{delivery}`. It
distinguishes a request that never left the app, an explicit rejection before any answer or
effect, an answer that broke off, and a known cause with no delivery proof (`unproven`).
An unknown cause name with a recognized delivery reads as `Refused` with that delivery;
an unknown fallback reason gives the generic unavailable line. An older build
decodes a reason it doesn't know as no recorded cause, so it reads an `unproven` turn as a generic
failure that offers Ask again. A turn whose run the brain refused with a generic `Engine` failure
before any grant that could carry this user turn is saved as `connection/refused/not_sent`, so it
reads Not sent and offers Try again; a specific cause keeps its own code, the model on this computer's
(`local_not_answering` and the five after it) included. An older build's store
decoder reads that reason as a generic failure that offers Ask again, as every such refusal read
before.

A turn never sent because its provider couldn't be reached is saved as
`connection/chatgpt_unreachable/not_sent` or `connection/anthropic_unreachable/not_sent`. An older
build reads either as a generic failure that offers Ask again, which is how it reads its own. A run
saved before these reasons keeps `engine`, which doesn't say why, so it still reads as generic.

A turn its provider refused whole with a 4xx that names no cause is saved as
`connection/refused/not_accepted`, so it reads Not delivered and offers Try again. A build from before
that reason reads Not delivered with no button. A run saved as `engine` still reads as generic.

A run that the user stopped, or a newer turn replaced, before that grant stays `interrupted`, with
the reason `connection/stopped/not_sent` or `connection/replaced/not_sent`, and offers Try again. A
run stopped or replaced after its grant keeps the reason `stop` or `replaced` and makes no claim. An
older build reads a reason it doesn't know on an interrupted run as no claim too.

The model's context sends a thread's earlier messages with its next turn, undelivered ones
included. So, whatever the cause, a message whose reason ends in `not_sent` reads Not sent only
while every later run that could have read it is recorded as not sent too, and one whose reason ends
in `not_accepted` reads Not delivered only while every such run is recorded as either
(`shown_failed`): a rejected request did leave the app, but it delivered nothing. Once a later one
is working, answered, stopped or failed with any other record, the message reads as an ordinary
one, with no cause. A later run could have read it only if its model may
([Who a run is for](#who-a-run-is-for)): cloud turns never clear the label of a message for a local
model, or of one sent on that never reached its cloud model, and another local server's turns never
clear a local message's. A repeated message is left out of that context, so it keeps its failure.
The stored reason never changes.

History projects the typed values only onto that run's user event, keeping its held-screen
metadata and any partial assistant reply. Outcomes with no recognized delivery, including
crashes, stay generic; neither the generic mark nor the screen metadata proves delivery
or a safe retry. The reason stores no provider text or payload. The run end only supplies
these facts when the [original attempt proves them](runs.md#availability). No schema migration
is needed. New page kinds follow the old wire tags; the
[paired build check](ipc.md#the-handshake) runs before any page can cross to another build.

A read waits until the store thread has finished every op queued before it, failed and empty
ones included, so it sees the thread a turn just created. Ops queued after it may show too: a
delete can overtake an older read, which the shell's revision fences already handle. The reply
goes back on the brain's input channel as before, so the epoch fence and held-page limits are
unchanged. Admission creates one two-second absolute end and cancellation owner. The queued
read, accepted-write barrier, side-slot/swap admission and scoped SQLite query share that end.
SQLite checks cooperatively every 1,000 instructions, with no busy wait during the query; handler
or timeout cleanup failure discards the side connection. Session loss cancels queued reads too:
a model-choice read abandoned by its pair logs quietly and yields an internal
`ChoiceRead::Failed`, with no stale shell reply, while one that ran out of time or lost its store
is still logged as a failure.

Commits never checkpoint. After every op and every read, the checkpoint helper, a thread with its
own read-write connection, runs a passive checkpoint, which never waits on the writer or a
reader. Frames a reader still needs are left in the WAL; the helper retries after 50 ms, doubling
up to 1 s [guess], and again as soon as a read ends. This takes the WAL copy off commits; it
doesn't bound the WAL while a long read holds a snapshot.

```mermaid
flowchart LR
  B[Brain] -- writes, deletes, clears --> S[Store thread]
  B -- page reads, stamped with the ops before them --> R[Page reader]
  S -- ops finished --> R
  S -- after each op --> H[Checkpoint helper]
  R -- after each read --> H
  S --> DB[(history.db)]
  R -. read-only .-> DB
  H -. passive checkpoint .-> DB
```

The reader's and the helper's connections each sit in a slot, open lazily and never create the
file. The swap holds both slots, their connections closed, from before its checkpoint until the
store has reopened (below), so neither opens the old file. While the store is unavailable after a
failed reopen, page reads fail and checkpoints wait. Closing the store lets queued ops and reads
finish, then closes the reader, the helper and the store, in that order, so the store's
connection is the last to close; nothing blocks the caller meanwhile. It releases its own
acknowledgement sender before signalling close completion, so that worker cannot keep a reply
receiver open during subsequent purge-file cleanup. Close still does not wait for that cleanup,
and other producers can keep a shared input channel open. The store thread holds a reference to
the profile's writer lock (see [accounts](accounts.md)) until that cleanup ends, so a close the
brain stopped waiting for, or a start that failed after the thread began, never releases the lock
while the thread still has work on the store or its purge files. A test holds the thread after
close and finds the lock still Busy with no other reference left. If the store thread
panics, waiting reads fail and both side connections close for good.

## Clearing main chat

`Store::clear_main` keeps the live main thread row, its identity, model pin and choice
revision. It refuses any other thread. It returns `ClearBusy` without committing if main
has an active run or a main issue action is in Preflight or Posting. The caller fences
in-memory work that SQLite can't see, including submits and filing jobs whose target
isn't yet known, before calling the store. Readers and passive checkpoints don't block
this transaction. An unavailable card registry is a store failure, not `ClearBusy`.

Clear advances main's deletion generation, removes its events (including drawings, native
items and FTS entries), runs with their heard and protection marks, call ledger, summaries,
and local issue actions, and records purge debt in one transaction. Nothing deletes an issue
on GitHub. Task deletion uses the same content removal but also deletes the thread row. Clear
leaves tasks and their scene authors unchanged, including unknown and protected authors,
and keeps all ID and approval high-water marks. On commit it returns the new generation and
highest removed run, and invalidates registered cards for removed drafts only. The store
thread registers each card batch before queuing its read: batches that could see the
old snapshot are already registered when Clear runs, and later reads wait for the
accepted write to finish. If the transaction fails, the generation, contents, purge
debt and cards stay as they were.

The commit removes the history from new reads; it isn't a disk cleanup receipt. The same
purge and restart recovery used by task deletion rebuild FTS, replace the store and remove
leftover copies. Cleanup is pending until the purge's files are gone.

## Deleting a thread

`Store::delete` runs one `DeleteThread`. It reads the thread's state and newest run first, so
`last_run` still names that run once its rows are gone. A failure before the first transaction
commits answers `NotHidden` and leaves the thread live. A failure after it answers `Hidden`, and
the next start finishes the deletion. A thread that's already gone answers `Removed`. Only the
error's kind is logged.

In a historical release build on the reference machine, deleting a thread with stand-in captures
took the times below (20 samples per store, then 5 after a reader let go):

| Store | p50 / p95 / worst | After a reader held the WAL | WAL held |
|---|---|---|---|
| 46 MiB | 7.4 / 7.7 / 9.7 ms | 8.6 / 11.4 / 12.3 ms | 52.5 MiB |
| 232 MiB | 18.3 / 18.7 / 19.7 ms | 39.2 / 45.9 / 51.9 ms | 215.1 MiB |
| 515 MiB | 26.3 / 29.1 / 29.4 ms | 28.0 / 28.1 / 29.5 ms | 187.2 MiB |
| 984 MiB | 45.1 / 47.5 / 54.6 ms | 44.8 / 44.9 / 49.6 ms | 316.4 MiB |

Commits don't checkpoint, so a commit after a reader let go no longer copies the WAL that reader
held: before that change the right-hand column was 24, 89, 97 and 156 ms. The measurement opens
the store alone, with no checkpoint helper, so nothing copies the WAL between samples and it grows
larger than it would in the brain.

Besides the store thread, the live store has two readers: the page reader, which does not
block writes, and the purge's copy. A write never commits under the copy's
snapshot: before any write the store thread stops the copy and waits until it
has let go of the live store, and nothing more of the copy. Letting go means two things: its drain
has finished its checkpoint on the helper's connection, which stays open for the helper, and its
snapshot's own read-only connection has closed. The copy takes the helper's connection before it
holds off writes, so a write never waits for a checkpoint the helper is running.

`measure_delete_during_a_purge` holds the real copy, sends a delete, waits until that delete has
stopped the copy and is waiting for it, queues a turn behind it, and then releases the copy. It
times both from the release, so it counts the copy's own stop and close but not the hold. The copy
is held just before its drain's checkpoint, which can't be stopped, or inside `VACUUM INTO` once
some of the snapshot is on disk. Every held attempt ended stale. Release build on the reference
machine, 5 samples in each phase; typical, then worst:

| Store | Delete, drain | Delete, inside the snapshot | Turn behind it, worst | Delete with nothing running, worst |
|---|---|---|---|---|
| 46 MiB | 3.1–6.1, 8.2 ms | 4.7–5.3 ms | 10.6 ms | 9.8 ms |
| 232 MiB | 4.5–4.9, 18.7 ms | 6.6–7.1 ms | 19.7 ms | 21.1 ms |
| 515 MiB | 3.0–3.2, 8.5 ms | 4.6–5.1 ms | 9.4 ms | 18.5 ms |
| 984 MiB | 3.0–3.2, 20.1 ms | 4.9–5.3 ms | 31.4 ms | 11.5 ms |

Each store's first drain sample was a slow one: 8.2, 18.7, 8.5 and 8.1 ms. The only other slow
sample was the fifth at 984 MiB, 20.1 ms, with its turn at 31.4 ms. The rest stay within a few
milliseconds of an ordinary delete.

A write queued behind a page read no longer waits for it. Historical release build on the reference
machine, 30 rounds; medians, worst in brackets:

| Store | Common-word search | BeginTurn behind it, store thread reading | On the page reader |
|---|---|---|---|
| 46 MiB | 62.2 (65.4) ms | 63.9 (69.7) ms | 0.9 (1.2) ms |
| 232 MiB | 315.4 (355.0) ms | 332.4 (362.8) ms | 1.1 (16.5) ms |
| 515 MiB | 62.3 (69.9) ms | 66.8 (82.9) ms | 0.9 (1.3) ms |
| 984 MiB | 57.9 (60.5) ms | 65.4 (79.7) ms | 0.9 (1.2) ms |

A write behind an events page went from 93–101 ms to 0.8 ms (worst 7.4 ms), against 0.8 ms with no
read ahead of it.

```mermaid
sequenceDiagram
  participant S as Store thread
  participant H as Purge helper
  participant DB as history.db
  S->>DB: tx 1: state=deleting, deletion_generation+1, an untitled note in Kumo's thread
  Note over S: hidden from lists and search, takes no new runs or events
  S->>S: stop the thread's producers (later slices)
  S->>DB: tx 2: delete events (and FTS rows), tool_calls, runs, summaries, thread; purge_pending=1
  Note over S: no live thread's run active, no op for 200 ms
  S->>H: copy
  H->>DB: read-only: VACUUM INTO history.db.purge-snapshot
  H->>H: on the snapshot: purge_pending=0, FTS rebuild, optimize
  H->>H: VACUUM INTO history.db.purge-clean, remove the snapshot, sync
  H-->>S: copied
  S->>DB: no change since the snapshot? TRUNCATE checkpoint, close
  S->>DB: link history.db as purge-old, move purge-clean over history.db, reopen
  S->>H: remove
  H->>DB: delete purge-old (and any copy left)
  H-->>S: removed: purge done
```

The foreign keys have no cascade, so the second transaction names every table (`events`, `tool_calls`,
`runs`, the thread's own `summaries`, `threads`) and fails if it misses one, rather than leaving rows
behind. Deleting the rows isn't enough on its own, as a
review found, because two kinds of copy survive secure-delete:

- **Page gaps.** When SQLite rebuilds a b-tree page it repacks the cells but never zeroes the gap
  between the cell pointers and the content, so an old copy of a moved cell can stay there after
  the row is deleted.
- **FTS5 separator keys.** `events_fts_idx` keeps a prefix of each leaf page's first term, often
  the whole term, and secure-delete removes it only when the page loses its last term.

So the second transaction also records a **purge** as owed. The purge replaces the file with a
clean copy, built off the store's thread so turns and runs don't wait for it:

1. **Snapshot.** A helper thread first drains the WAL: a passive checkpoint on the checkpoint
   helper's connection, taken before the copy holds off writes and so never beside the helper's
   own checkpoint, copies the WAL into the file without
   waiting on the writer or holding it up, so the swap's checkpoint later finds little to copy.
   The drain must copy all of it before the copy goes on: a reader still holding part of the WAL
   makes the attempt stop and back off, so a long reader defers the purge. Then it opens the file
   read-only and runs `VACUUM INTO` into `history.db.purge-snapshot`. A WAL reader never holds
   the writer, so the store keeps serving.
2. **Clean.** On the snapshot it clears the `purge_pending` row, runs FTS `rebuild`, which
   rewrites the index from the remaining events and so drops the deleted terms' separator keys,
   then `optimize`, which merges the rebuilt index into one segment. Without `optimize`, FTS5's
   first merges after a rebuild stalled single store ops for up to about 180 ms at 232 MiB on the
   reference machine.
3. **Compact.** `VACUUM INTO` writes the snapshot into fresh pages in
   `history.db.purge-clean`, so no gap or free page the rebuild left keeps an old key. The
   snapshot is removed and the result synced.
4. **Swap**, on the store thread. Unless its connection changed something since the snapshot
   started, it takes the page reader's and the helper's connections, closing them, then
   TRUNCATE-checkpoints the WAL so no committed data lives only there, closes the
   file and checks that no WAL is left that SQLite could replay onto the new file. Then it
   hard-links `history.db` as `history.db.purge-old`, moves the copy over `history.db` and
   reopens without create. Windows uses `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`.
   The Mac orders the rename and reopen as described below. `history.db` names a whole store
   at every instant. The link keeps the old file's data alive, so the move only drops a name: without it the move
   itself freed the old file, about 0.12 ms per MiB on the reference machine (115 ms at 984 MiB). If
   the move fails with the candidate still there, the extra name is removed at once, which is cheap
   while `history.db` still holds the data.
5. **Remove**, on a helper. `purge-old` still holds the deleted rows' bytes, so the purge isn't
   done until it's deleted, along with any copy an attempt didn't use. Deleting the old store
   takes as long as freeing its space (about 60 ms at 515 MiB, 110 ms at 984 MiB on the reference
   machine), and ops keep running meanwhile. `purge-old` is never opened through SQLite, and it's
   kept while `history.db` is missing, since it may then be the only copy. The removal counts as
   done only once a fresh check finds none of the files: a file another process holds with delete
   sharing can keep its name after its deletion succeeds, until that process closes it. The
   reference machine's NTFS removes the name at once.

**On the Mac**, `fstatfs` measures the held volume's available blocks, not a replacement
folder's space. The store thread checks custody before swapping so it won't replace the store
in a folder known to have moved. A moved folder or too little space leaves the warning up and
schedules a retry. All file operations stay relative to the held folder even if it moves later.

`F_FULLFSYNC` flushes the finished copy, then the folder after checkpoint, close and link.
That orders the removal of the old WAL before `renameat` replaces the live name. The folder
is flushed again before reopening, even if the rename reported an error, and after the sweep
before the warning can clear. A failed publication barrier keeps the store unavailable and
the old copy intact until reconnect. On restart, a remaining old name also requires confirmation
before opening. Darwin's `rename(2)` guarantees a destination throughout replacement; see
`fcntl(2)` and `fsync(2)` for the APFS drive-cache barrier. The process-stop test covers six
distinct on-disk states from commit through removal. It restarts under fresh custody and
checks the kept chat and the bytes of the history files. It doesn't simulate power loss.

**What store work waits for.** The swap pauses the store thread, as does the final directory
sync on the Mac. The timings here are for Windows, not the Mac. The swap took 7–21 ms from
46 MiB to 984 MiB in a historical release build on the reference machine, 5 purges each. During a copy ops
share the disk with it. The worst op during a copy was 6 ms at 46 MiB, 19 ms at 515 MiB and 25 ms at
984 MiB, plus one op of 60 ms at 232 MiB whose other four purges stayed under 7 ms. With no purge
running the worst was 1–6 ms. A deletion a reader kept in the WAL is copied into the file by the
helper or the drain, not by the swap on the store thread: with a tenth of the store deleted behind a
reader, 19–124 MiB of WAL, the swap took 8–20 ms, because its TRUNCATE still frees a large WAL
file. Draining it apart first took 10–182 ms, and ops meanwhile took at most 6 ms. Commits never
copy that WAL. These are measurements on the reference machine's NVMe drive, not a bound for slower
disks. On a volume without hard links (FAT, some network shares) the move falls back to
freeing the old file itself, so the swap grows with the store again.

The purge is cleanup that can be retried:

- **One job at a time.** A copy and a removal never run together, so a removal can't delete a
  later copy's file, and a copy starts only once every purge file is gone.
- **A copy runs only while no run is active.** No live thread may have an `active` run; a
  thread whose deletion keeps failing doesn't count, since its runs never write again. An owed
  purge found at start is tried at once, and after a write the thread waits until none has come
  for 200 ms [guess]. A write sets the copy's stop flag before it runs, and the swap throws away a
  copy made before a write, so no write is lost. A removal runs during runs too, and ops don't
  stop it.
- **A ready swap goes first.** Once a copy is ready, the page reader and the helper start
  nothing new until the swap is done or given up. The store thread retries every 50 ms while the
  read or checkpoint running finishes, for up to 2 s [guess], and keeps serving writes; a write
  ends the wait, since the copy is then stale.
- **It needs room.** A copy starts only if the volume has twice the store's size free (its pages
  in the WAL included) plus 256 MiB [guess] for foreground writes; otherwise it waits like a
  failed try. Until the removal, the old store keeps its space.
- **It backs off.** A copy an op made stale, a drain a reader cut short, a swap a reader
  blocked past that wait, a move that failed, too little room, a file that can't be deleted and any SQLite or
  file error leave the purge owed. The current file keeps serving unless it can't be confirmed
  or reopened (below). The next try waits 1 minute [guess], doubling up to 30 minutes [guess],
  so short turns spaced just far enough apart can't make it copy the store again and again.
  A finished purge resets the
  wait. Once nothing is owed the thread sleeps until an op arrives.
- **A host without a purge stops.** When the platform's store interface says this host can't
  swap the store, the attempt settles without a retry and logs one warning for the brain's
  lifetime. It doesn't matter whether a run is active or what a free-space check would say.
  The purge stays owed, so a later
  build still cleans it, and a main-chat clear waiting on it is answered `CleanupUnsupported`:
  the rows are gone, but the file's old copies stay on disk, and the shell says so instead of
  claiming the data was wiped.
- **A failed reopen recovers.** If the store can't be confirmed or reopened after the move,
  every op fails rather than write anywhere else. The store thread retries the open every
  second, independently of cleanup's backoff, so page reads recover without a write. It logs
  the first failure, not every retry. A write also tries to reopen first. The thread never
  creates a file on reopen; it checks the version and reads `purge_pending` from disk.
- **It's retried at start.** The row survives a crash, and so do the purge's files, which count as
  owed even when the row is gone: a crash after the move leaves the clean store and
  `purge-old`. The store thread removes them on its helper as soon as it starts, before any copy;
  opening the store never deletes anything but an interrupted adoption's partial copy, and creates
  nothing beside it but an empty `kumochi.db` on a fresh profile. A `purge-old` beside a missing `history.db` stops
  the start instead of creating an empty store. Recovery only reports an owed purge. Closing the
  store stops a running copy without waiting for it.
- **It costs disk, not memory.** `VACUUM INTO` writes straight to its file, with no in-memory
  temporary database.

A test ports a review's remnants scan: it writes 100 threads one event per transaction and
deletes 30 of them, first checking that their FTS keys survive until a rebuild and that, on a
copy of the file, a deleted cell survives a rebuild in a page gap. Then it purges and scans the
bytes of every file in the store's folder: after the swap it finds them only in `purge-old`, and
after the removal nowhere, with the store open and after closing it. It also checks every
`events_fts_idx` key. It fails if the purge skips the rebuild or replaces nothing. A smaller
test covers the compact step: a snapshot with a freed row's bytes still in it comes out clean
with its live rows kept, which a plain move of the snapshot would fail.

Beyond what deleting rows can reach: SSD wear levelling, the disk clusters a removed or
truncated file frees (`purge-old`, the snapshot, the WAL), Volume Shadow Copy restore points,
APFS and Time Machine snapshots, backups, the Windows pagefile and macOS swap files.

## Repeats

`Store::begin_repeat` stores the turn that sends a failed user turn again
(`store/repeat.rs`), in one transaction. First it checks the original:
- it's the live thread's newest user event;
- its run failed in a way that allows that repeat, judged from the failure its page shows (a
  NotSent contradicted by a sent picture is dropped first). `RepeatHow::offered` is shared with
  chat. `NotSent` always allows `try_again`. `NotAccepted` allows `try_again` for temporary
  or unnamed refusals, but not an exhausted ChatGPT plan. `PartialAnswer` and `Unproven`
  allow `ask_again` for those causes, including an exhausted plan. Other provider refusals
  requiring a change allow neither. No recorded failure still allows `ask_again` on a failed run. A done
  run and one stopped or replaced after its grant allow neither.

The repeat's own user event is newer than the original, so the newest-turn rule also makes a
repeat single-use; the `runs_repeats` unique index keeps that true in the file itself.

Then it checks that the turn's new route may read those words and binds a local task as a typed
turn would, writes the run and its user event with the
original's words, its `written` mark and no screen, and links the run. A local turn that a cloud model would get without
the user naming it answers `Unasked`, and anything else `Unrepeatable`; both write nothing.

A page shows the original as `Repeated { how, failure, screen }` from then on. The model's
context leaves it out: `conversation`, `span` and the quote's `excerpt`
skip every event of a run whose user event a later run repeats, so neither the question nor a
partial answer to it is read twice.

V19 adds the two columns and the index. Like every migration it is forward-only: it runs in
the one migration transaction and never rewrites a row, and older runs keep NULL. An older
build refuses a version-19 file (`StoreError::NewerSchema`) instead of reading it.

## Recovery at start

The shell crash guard also uses durable `scene_cleared` events before relaunch (see
[runs](runs.md#shell-crash-containment)). These remove recovery membership, not typed history.
A failed acknowledgement or the guard's 2 s deadline cannot authorize launch. Clear debt is
only held in the running brain; after brain exit a failed clear may need another crash cycle.

Store drawing recovery warnings name the failure kind, never JSON or SQL error content. Recovery
tests capture those warnings and isolate a corrupt scene from the other three. The aggregate
32 MiB body limit is tested at exactly the limit and one byte over with individually valid
bodies below 8 MiB, independently of the per-body limit.

The brain opens the store only after it holds the profile's writer lock (see
[accounts](accounts.md)). Under the lock it opens a database that exists without creating it, and
creates one that's missing: the store first, then the credential authority. That covers the
first start, a first start cut short between the two, and the two older layouts below. Neither
is refused, because each comes from an ordinary path, not only from a crash or a deleted file:

- **History without an authority.** Builds from before the authority (#214) issued thread ids and
  never made `credentials.db`. A post-#214 build that couldn't open its vault left the same
  state. The new authority starts signed out. It shares no ids with the store: its generations
  are random. A ChatGPT cutoff row already in the store stays inert, because nothing reads it.
  An ordinary vault open does not adopt or sweep fixed legacy names.
- **An authority without history.** The dev diagnostics of earlier builds made `credentials.db`
  without a store. A missing store is created empty, unless a purge's old copy beside it shows a
  swap was cut short; then the start stops with `Retired`, as before, so the old copy isn't
  hidden. Parent-bound startup also refuses a zero-byte store beside an old copy, before
  SQLite can initialize a new empty history and make the old copy eligible for removal.

The vault and the dev diagnostics never create the authority themselves. Parent-bound startup
admits an existing authority before the recovery scan; a valid legacy authority admits history
but no vault. The brain runs the recovery scan before it serves any shell:

- threads left `deleting` by a crash between the two transactions finish deleting. One that fails
  again is logged by id, stays hidden, and is retried at the next start, so it can't stop the brain;
- runs still `active` in live threads become `failed` with reason `crash`, keeping what they
  committed;
- held pictures without a committed send authorization are cleared; unsettled authorizations
  become conservative sent marks. A known-unsent correction commits with the terminal row
  when it is already known. Failed late corrections are retried by the running writer, but
  are not persisted separately from the correction itself;
- issue sends cut short in live threads end: a Preflight that sent nothing fails, and one that
  may have sent becomes Unknown ([issues](issues.md#recovery));
- an owed purge is reported, and the store thread runs it once no run is active;
- the main thread is created if it's missing, before the high-water ids are read.

The "store recovered" log line carries only counts and flags: crashed runs, finished and failed
deletions, failed and unknown issue sends, and whether the purge is still owed.

## Delete everything

Delete everything (`brain::erase`) removes the store's files rather than its rows, at a start
that has opened nothing. The running brain only records that an erase is owed: a marker in the
local product folder, `erase-keep-models.pending` or `erase-remove-models.pending`, so the
speech-model choice survives a crash. Every start reads the markers under the profile lock before
the store, the settings or the vault open. A marker that can't be read or trusted, or markers for
both choices, refuse the start; they never read as "nothing owed".

On Mac each attempt first takes the [pictures lock](processes.md#picture-work-and-delete-everything)
exclusively through the held Support folder. A busy, unsafe or replaced lock leaves the erase
incomplete under Other profile files, including when only marker removal remains.

On Windows the sweep removes [the shader cache](render.md#the-carried-wgpu-hal), including an
unfinished save. The worker holds the existing `logs` folder against deletion while it checks
the settings generation and opens or creates `ShaderCache`. It then holds `ShaderCache` against
deletion through publication. A sweep that meets a writer must retry. Maintenance doesn't start
the brain's logging, but the shell's daily log can recreate `logs`. Even then, the generation
check after opening `logs` refuses an old save: the shell revokes before sending the erase.
Uninstall checks that the shell is closed and removes the cache even when keeping the profile.

```mermaid
flowchart TD
    A[Profile lock held] --> B{Marker?}
    B -- none --> S[Ordinary start]
    B -- owed --> K[Keep: write the scrubbed model listing first]
    K --> C[Vault::erase: two passes, two authority lifetimes]
    C -- clean --> P[make .proved beside .pending]
    P --> D[Delete every other entry in the local and roaming folders]
    C -- remains --> D
    D --> E{A pass found nothing to delete?}
    E -- yes, nothing left --> F[Remove .pending, then .proved] --> S
    E -- no --> G[Markers stay: Remaining reported, retried at the next start]
```

Each category goes through the code that already owns its deletion: the store's files
(`history.db` and its side files, the purge's copies) and Claude Code's folder through the
checked delete, logs and models through the model storage's unlink (a file another process still
has open loses its name at once), credentials through `Vault::erase`. Once the credentials are
proved gone, `erase-<choice>.proved` is made before their authority is deleted, one byte longer
than the count of other profiles' credentials the proof found; a resume that finds it reports that
count, flushes it again before the authority goes and never asks the credential store again. An empty one, from a stop before its length was
set, proves nothing, and the erase verifies again while the authority is still there. Claude Code's own lock, opened or made without following a
link, is held while its folder goes, so no lane or other brain starts inside it. An empty lock
file holds no data, so it stays, like the profile lock, and is never reported; one with anything
in it is Claude Code's data and is reported until it's gone. The voice worker's container is outside these folders and is
deleted by the start that runs the erase.

When models are kept, the old `config.toml` is first replaced with one holding only
`[voice] installed` for parts it lists that pass `whole()`, so a crash later still knows what to
keep. If the settings or a part can't be read, or the settings have a second name, nothing about
the models is believed: the models and the settings stay, reported, and the erase stays owed. So
the live brain refuses a request to keep the models while that is so (`erase::can_keep_models`),
and maintenance's Try again can remove them instead: it renames the one keep marker to its remove
name, the proof with its count when there is one, so a stop at any point leaves exactly one
choice owed. The settings file is never kept or read again after that; removing is never turned
back into keeping.

Any old `erase-remote.confirmed` file is removed as ordinary profile data, not read as proof.
After an empty pass with durable credential proof, maintenance keeps the model choice and count
in memory until all marker removals are durable. If the last unlink succeeds but its flush fails,
Try again finishes those removals without opening the vault or repeating the sweep. Missing
markers without that in-memory proof do not count as completion. A retry reacquires the checked
parent chain before opening any marker and retains its proof if the chain is refused. If Try again changes Keep to
Remove, it publishes the same credential proof under the Remove marker before sweeping again.
When the last Keep name is already gone, the new proof is written and flushed under a staging
name before renaming it into place; an unpublished staging file never authorizes an erase.
The settings, the authority and SQLite's side files must be plain files with one name before
they're read or opened. Settings are read through the handle that checked them. On Windows the
authority's files are held while SQLite opens them; on Mac the held VFS admits each open relative
to the held folder. The authority's files are checked again once SQLite holds them, covering a
side file it made or found since. A roaming folder inside the local one, or the reverse, is
refused before anything goes.

Where the settings live is the profile's `erase::Settings`: `Apart`, a roaming folder of their own,
on Windows, or `Local`, the local folder itself, on the Mac, where the configuration and data
folders are one. Under `Local` the local sweep treats `config.toml` and its side files as the
roaming sweep treats its folder: they go, except a kept models' listing, and stay, reported, while
what's kept can't be told. Mac maintenance borrows the same product directory the session
locked. Marker writes, model and settings reads, replacement of the kept listing, the Claude
Code lock and each sweep operation resolve names relative to that held folder. A rename can
invalidate custody and stop the erase, but cannot redirect it into a new product at the old
path. The held SQLite VFS also uses that directory for the authority and its side files.
It owns their opens; the erase checks their metadata without closing a second file descriptor,
which would release SQLite's record locks on macOS.

A complete erase keeps the admitted roaming root in place. It must be readable and empty except
for the one-key `config.toml` when there are models to keep. The local folder retains only the
profile lock and a running shell's instance lock, both empty and held, Claude Code's empty lock
file, and any kept parts' manifest files. On Mac, a live lock that cannot be shown empty stops
completion, and a distinct case variant is not treated as a bookkeeping name. Parent-bound maintenance also keeps the shell's
admitted `logs` directory, but sweeps all its entries: the next READY checks the retained
directory identity and the fresh brain can open a new named log. A plain file at `logs` is removed
instead, since it isn't an admitted directory. [The shell can connect for maintenance only](ipc.md)
while that file blocks log admission. Passes repeat until one finds nothing to
delete, for a bounded settle (2 s) after which no pass starts; what
won't go is reported by category (`Remaining`), and the markers stay for the next start.
