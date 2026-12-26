# Agent rules

`crates/brain/src/agent/` makes decisions without a store, a clock or a connection.
Chat still uses [the dispatcher](tools.md). No new tool is sent to a model.

## What may be suggested

`ability.rs` lists the short instruction, arguments, effect, evidence and undo for
each tool. A menu selects an ordered subset and the contract for each entry.
The brain supplies the full descriptions and schemas from the existing parsers.
In particular, a Claude Code draft cannot name a repository, and a local model
gets compact drawing only if it qualified and the request can still carry it.
An admitted request may narrow a menu, never widen it.

The short form of `draw` is the **subject**, not scene data. A thinking model
gets that subject and its existing drawing contract. The scene validator and
paint acknowledgement still decide what was drawn.

## One check

The brain keeps one `Slot` per errand, step and view revision. Replace it when
the request or screen changes. The first matching answer spends it, even on
refusal. `check` takes that suggestion, current rights and remembered grants.
There is no input for who suggested it or how confident they were.

- **No:** wrong view, offer or short form, or a missing, extra or unauthorized
  folder identity or reader. All three history tools require a named reader.
- **Ask:** keep the returned question. Drop it on refusal. On approval consume
  it and check again with fresh rights, not a replacement step.
- **Go / Save:** consume the permit once. Save means record the attempt before
  acting. Drafting an issue or creating an empty task saves without asking;
  filing the issue still asks. Keep grants only for that tool, folder and reader.
  Omit revoked grants on the next check. Folder access lets the tool look again.
  Every new list of file changes still asks, even there. Lasting changes,
  sending, paying and permanent deletion never return a reusable grant.

The host owns approval UI, storage, path checks and execution. None is wired to
these rules yet.

## Finding and reading documents

`crates/brain/src/documents/` is beside the rules because it does blocking I/O. It has
no chat, model or job caller. The host must check permission, provide the
selected **absolute long path** and all private roots (including profiles,
databases, logs and crash reports), and run it on a blocking worker. Keep the
returned `Folder`, not its spelling. Check permission again before reuse.

`platform/documents/` lists through directory handles and opens one component
relative to its parent. It checks the opened identity before reading. Links,
reparse points, offline placeholders, special files, private roots, hidden
trees and known application or sign-in stores are refused. This is a location
policy, not detection of secrets copied into ordinary documents.

`find` scores filenames, filters modification times in `[since, before)` and
searches extracted text for a case-insensitive literal with ripgrep's matcher.
It streams one hit per file, with the first matching byte range. Keep the
highest scores, not the first arrivals. There is no index. Only
`Summary::not_found()` means absence: skipped files, inaccessible subtrees
and cancellation are counted by reason. Stop is cooperative, not an interrupt
of a blocked OS call.

`read` names the file and source byte count. Use `page(0)` then `page(next)`
on **that same snapshot** for up to 16 KiB of UTF-8 at a time. Input is at
most 8 MiB: UTF-8 text, local HTML text (1 MiB), Word main-body text or
Excel worksheet cells (one-based row and column, not formatted display).
Office XML parts are capped at 2 MiB each and Excel at 12 MiB expanded.
No macros, formulas, external resources or embedded objects run. Revisions,
formulas, unsafe numeric conversions and ambiguous serial dates make the
file unread, not a partial answer. The two examples under
`crates/brain/fixtures/documents/` are exports of invented text and a CSV from
LibreOffice Writer and Calc 24.2.7. Run `cargo test -p kumochi-brain --lib documents::`.

## One job

`errand.rs` takes one event at a time. The host supplies current rights, exact
tool arguments and observations. Never decode a model reply as a host event:
the model may propose a step or claim it finished, not approve it, acknowledge
a save, report evidence or reopen a job.

```mermaid
stateDiagram-v2
    [*] --> Working
    Working --> NeedsYou: question
    NeedsYou --> Working: answer
    Working --> Paused: Stop, crash, offline, revoked, uncertain or stuck
    Paused --> Working: resume after inspection
    Working --> Done: verified or unable
    NeedsYou --> Done: dismiss
    Paused --> Done: dismiss
    Done --> Working: new request
```

One job has one outstanding decision. A `View` names the job, step and revision.
Keep these numbers across restarts. A correction replaces the unstarted work
and invalidates old replies and cards. Pause after 20 steps, before repeating
an action on the same view, after three changes with no effect, or on the
third failure of the same read. Every attempt counts toward 20, including
reads. A list is one step. Reads neither count toward nor reset the streak
of ineffective changes. Only a change that worked resets it. Resume starts
a new allowance, not a new history.

`Finish` requests a fresh check. The verifier, not the suggester, supplies
the parts it saw proved and the steps that prove them. Use stable part IDs
bound to the person's words. A missing part, a foreign step or an incomplete
list cannot establish success. `Unable` and `Dismissed` are not success.

### Changes and recovery

1. A `Review` holds the exact question and list. Confirming spends it. A
   `Save` includes the checked step; save the attempt, ordered items, approval
   and way back together. Use host-resolved identities for files and other
   effects, never a tool name, model-supplied key or display path. The same
   effect must have the same key under every alias.
2. Only the matching `Saved` can start preparation. Check scope again before
   each `Send`. For files, supply the current identity and version at the
   expected source. The gate must match the approved list, check again at the
   point of use, never overwrite, and admit at most one item at a time.
3. On interruption close the gate first. After the helper exits, inspect the
   whole saved list. A known unsent suffix stays unsent, even if someone else
   moved a file. Count a move only if the file is at the destination and
   gone from its source. Both, neither or a different identity is uncertain.
   A delayed service needs a bounded lookup before reporting uncertainty.
4. Recover **from the committed record**, not a queued save. An open list
   loses its volatile progress; inspect, never resend. Without a surviving
   gate receipt the disk can establish location, not who moved a file.
   Commit `Record` before accepting another step. Unknown effects stay blocked
   across corrections and resumes. Guard against duplicates across jobs in
   the store too.
   Undo is a newly approved attempt naming its original. Reverse only known
   successes; skip files changed since, including edits that kept the same ID.

### Countdown

An exact, single-part timer takes seconds. Save one deadline per job. A new
request supersedes a pending one, but replaces the running deadline only on
`Saved`. If a replacement fails, `TimerNotSaved` names the failed request
for the window. The job stays Working on the last saved deadline. Going
offline affects neither a pending save nor a countdown. Stop cancels both.

Supply `At` in seconds: wall time and a sleep-inclusive monotonic counter
with its boot identity. Compare ticks on the same boot, wall time after
reboot. A running timer due at `Recover` rings then; one not yet due returns
no action. **The host must schedule its wake again** using `countdown()`,
not the latest attempt. Check the time again after save, wake, recovery or
`TimerNotSaved`: a tick might have arrived while a replacement was pending.

`Ring` is one logical transition with the timer's ID and lateness. Commit the
consumed state before publishing it. The rules do not guarantee audible
delivery across a crash between that commit and playback.

## Sums

`sums.rs` translates a complete question into arithmetic for `fend-core`.
Never pass the original text to fend. It gets validated numbers, operators and
listed units only, in a fresh context without rates, randomness or saved names.
The front accepts English number words, mixed fractions, money, percentages,
`sqrt`, `mod`, factorials through 100, single powers through 128 and common
conversions. It stops at 512 UTF-8 bytes, 16 nested groups or percentage bases,
48 operations and 4,096 interrupt checks per evaluation. Failure means no answer.

`1200/12` is arithmetic. Date-like pairs such as `9/11` and `7-11` need
`calculate`. A number alone or “what’s 5 percent?” falls through. A bare
percentage after plus or minus adjusts the running amount; two percentages
add as points. `tip on` and `discount off` give the share; `off` gives the balance.

Keep the fraction until display. Scale its magnitude before rounding to a whole
number: fend’s `round` uses floating point and its decimal-place formatter can
carry past a zero. Show cents for money, normally four places otherwise. Use
the caller's “about” label for rounded values and inexact roots.

`cargo test -p kumochi-brain --test agent` compiles the rules outside the brain's
module tree and exercises them directly. `cargo test -p kumochi-brain --lib agent_parity`
compares ordered names, full descriptions and parameter JSON byte for byte with
real request builds and Claude Code's authorized launch, without connecting.
