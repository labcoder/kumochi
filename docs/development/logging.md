# File logging and local panic records

## Fatal Rust panics on Windows and Mac

The shell and main brain install `kumochi-logging`'s panic recorder with their normal file
loggers. Only abort builds arm it. A worker, a caught panic in an unwind build, a lost link,
a nonzero exit or an ordinary quit creates no record. Nothing reads system crash reports.

The first panic writes synchronously, before the ordinary location line. Only the source
location crosses the hook boundary, never the payload. Both files use the crate directory
and path from `src`, `tests` or `build.rs` (for example `core/src/option.rs`), falling back
to the file name when there is no safe crate path. The record adds the role, UTC Unix milliseconds,
build, system version, architecture, image identifier when available and up to 32 hexadecimal return offsets relative to
the executable. Windows captures addresses in the recorder's executable region; macOS
asks for image offsets and keeps the recorder's image only. At startup, Windows reads the
CodeView GUID and age from the loaded executable; Mac uses its Mach-O UUID. These select
the [private release symbols](release.md#private-symbols). Neither writes absolute
addresses, arguments, other images, symbols or memory.

`platform::system_version` supplies the same OS version to About's optional problem report
draft without opening any log or panic file.

`kumochi-storage` replaces `shell-panic.txt` or `brain-panic.txt` in `logs` from a checked
`.tmp` sibling. Each new record is under 1 KiB. Windows checks the original folder identity and private
access; the Mac requires a live, still-named admitted log. An early panic, a contended or
retired sink or a failed write can leave no new record. Delete everything sweeps these files
with the logs. There is no upload.

`constants::REPORTS_ENABLED` is on, so the shell asks once per healthy connection, from
visible Chat, whether either file contains an unoffered `panic-v1` record. Storage opens only existing
private files and reads at most 1 KiB each. Logging checks the role, header, optional image
and location, stack and final newline. Storage appends one more newline through the same
handle and flushes before returning success. The blank line leaves the record readable
but no longer eligible. A new record starts unmarked even if it replaces the file while
the shell is checking it. Both files are checked even when the first succeeds. Only a
yes or no reaches the view. Losing the view or the process after marking can lose an
offer, never queue one for a later visit.

## Mac daily files

`crates/logging` (`kumochi-logging`) writes a process's `tracing` events to the product folder's
`logs`, through storage's admitted file operations. The Mac shell uses it
(`shell-core`'s `platform::macos::Admitted`), and so does the parent-bound brain
(`brain`'s `platform::macos::log`), each with its own prefix. Windows processes keep
`tracing_appender` in their own `logging` modules, with synchronous writes; moving them onto this
logger would be a separate change.

```mermaid
flowchart LR
  Events["tracing events<br/>(any thread)"] -- "format, then try_send<br/>never blocks" --> Queue["queue<br/>64 records, 4096 bytes each"]
  Queue --> Worker["writer thread<br/>rolls over on a new UTC day"]
  Worker -- "append_log, retain_logs" --> Storage["ShellStorage<br/>(held product folder)"]
  Panic["panic hook"] -- "location and optional panic record, synchronous" --> Storage
```

## Contract

- **Files.** `<prefix>.<date>.log`, one per process role and UTC day, seven kept. Prefixes are
  letters, digits, `-` and `_` only. Files are opened and pruned only through `ShellStorage`, so the
  writer never resolves a path again or follows a link ([store](store.md#macos-shell-file-admission)).
- **Levels.** DEBUG in debug builds, INFO in release. `Logger::install`'s `filter` drops targets on
  top of that; the shell passes none, and the brain passes its own (`logging::filter`), which drops
  the dependencies whose events can carry text.
- **Content.** Lines hold fixed messages, kinds, counts and numeric codes. Never prompts,
  transcripts, screen text, images or tool arguments; secrets print `***`. A panic writes only
  its location in the daily log. A record that fails to format is dropped whole, never written in part.
- **Losses are counted, not waited on.** A full queue, a contended or oversize record, a write or
  open failure each counts and drops that record. The queue bound is its capacity, not a bound on
  total loss. The panic hook retries a contended log lock for up to 50 ms. Longer contention,
  a panic inside the sink, close or a refusal can cost both the record and the location line.
- **Failures.** A failed open on rollover isn't retried that day. An admission refusal from the
  folder is terminal: nothing more is written. A start that can't open the first file, spawn the
  writer or install the subscriber fails and leaves no file owner behind.
- **Erase handoff.** The Mac shell that shows maintenance stays alive when it starts the next
  brain. Once the new brain sends READY, the link worker asks the logger to check its held storage
  and open file. The writer finishes earlier queued records on the old descriptor and reopens the
  same name in the held `logs` folder if it no longer names that descriptor's file. An unlinked or moved
  file gets no records queued after this check succeeds. A failed storage check or reopen closes
  the old file and mutes normal and panic records until a valid READY opens a named file. If the
  original directories are gone for good, the shell must restart. Queue pressure and timeouts don't
  by themselves close the sink. This does not reinstall the subscriber, copy erased records or
  check the filesystem on every write. A refusal fails first touch before the instance item is read.
- **Close.** Dropping the `Logger` stops intake, joins the writer and flushes, so it blocks: drop it
  before any window exists or in off-UI cleanup, never on a UI thread. The shell's `Admitted`
  drops it before the instance lock. The brain's root drops it after custody, under
  `spawn_blocking`, never on its dispatcher. In a release build `panic = "abort"` runs the hook,
  then exits without this cleanup.

## The parent-bound brain's log

The brain's `logs` comes from custody's held chain: `AdmittedLock::open_logs` makes or admits it
under the product folder custody locked, without growing the chain the lock checks, so a fault at
`logs` fails the log, not the profile's settlement. The log starts only after the erase gate, so an
owed erase never writes a brain line, and a brain whose log can't start doesn't start (76). Its
first line is `brain started` with the build, identity and edition, under the executable's target,
as the Windows brain writes it. Nothing it logs names the Support folder's path
([architecture](architecture.md#parent-bound-startup)).

## Tests

`cargo test -p kumochi-logging` drives each main hook in a child on Windows and Mac. The unit
test binary arms the recorder under unwind, catches the panic and exits without cleanup.
The same command runs the Mac writer's tests against a fake store on every host. The
admitted file operations are storage's, tested there. The shell's
`a_logger_that_fails_after_its_file_opens_hands_the_held_lock_back` (ignored; it needs a
commissioned fixture parent) checks that a failed install hands the lock back.
`a_held_shell_reopens_its_erased_log_at_ready` uses the same kind of fixture to prove the live
subscriber writes the next record to the new named file, not the erased descriptor. The brain's
`ordinary_logs_to_custodys_folder_through_the_admitted_logger` runs the parent-bound log in a
child process and checks the first line, and
`the_brain_log_names_no_prompt_path_or_token` serves a fixture turn under real custody with the
production log, in a child, and checks that a marker planted in the prompt, the Support path and
the streamed text is in no line, as text or bytes; both need the fixture parent.
