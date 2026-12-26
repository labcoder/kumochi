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
refusal. `check` takes that suggestion, current rights, the person's settings and
the exact list of files. There is no input for who suggested it or how
confident they were.

- **No:** wrong view, offer or short form, a missing, extra or unauthorized
  folder identity or reader, or a folder that is blocked or out of reach. All
  three history tools require a named reader.
- **Ask:** keep the returned question. Drop it on refusal. On approval consume
  it and check again with fresh rights, not a replacement step.
- **Go / Save:** consume the permit once. Save means record the attempt before
  acting. Drafting an issue or creating an empty task saves without asking;
  filing the issue still asks. Sending, paying, permanent deletion and a lasting
  change without an exact list always ask, and that yes covers one step only.

The host owns approval UI, storage, path checks and execution. None is wired to
these rules yet.

## Trust for files

`trust.rs` sorts a list by its exact items, never by the tool's name or the
suggestion's words. An item **adds** if it comes out of Kumo's work area (`New`
or `CopyOf`) into one of the person's folders. Anything else **changes what's
there**: a rename, a move, the bin, a file coming back. An edit or a replacement
is two items, the old file out and then the new one in. To copy a folder, list a
new folder and a copy of each file.

| Nearest setting | Look, or add | Change what's there |
| --- | --- | --- |
| `Blocked` | refused | refused |
| `Ask` | asks every time | asks every time |
| none | asks once, then `Add` | asks every time |
| `Add` | goes ahead | asks every time |
| `Change` | goes ahead | goes ahead |

**One item that asks makes the whole list ask.** These come before the table:

| The list | What happens |
| --- | --- |
| Puts, renames or takes away anything in a folder others can see, or might | Asks every time. No setting covers it |
| Changes a file the person neither picked nor got from this job | Asks every time |
| Follows someone else's words (`Rights::outside`) | Only plain additions count as adding. The rest asks every time |
| Is one rename in the person's exact words | Those words are the yes, unless a line above asks or the folder is blocked |

- **A plain addition** is a text or document that Kumo wrote himself, not a copy
  or a folder, under a folder and name chosen by the person or our code.
- **An exact rename** is one file, one new name and the same folder, with both
  matched by our code to the person's words. Never a folder, a move or the bin.
- **Adding to a list** is an edit that counts as adding. `Kept::compare` must find
  every old line in the new text, in order. A line may gain something at its end
  after a comma or a semicolon. Both files must be plain text, and the old one
  must leave before the only item that takes its place. This proves that no words
  were lost, not that they still mean the same.
- **His own work.** A file this job made may be renamed, moved or rewritten as an
  addition while its identity, version and place still match the record. Sending
  it to the bin asks. A file that went where the person's was is not his, even if
  it first landed somewhere else.
- **Nearest wins.** A setting covers its folder and everything inside, until a
  nearer one. A list meets the strictest folder it touches. Moving a folder
  touches every folder inside it.
- **Trust names one reader:** connection, generation and model. `Blocked` and
  `Ask` hold for all of them. Past a nearer setting that trusts only another
  reader, `Blocked` or `Ask` further out still decides, but trust doesn't reach.
- **The first yes.** `Question::covers` says what the card may offer: all the
  person's files, picked, or just this folder. Each is offered only if `Add` there
  would cover the list. Pass what the person picked with `Yes`. Without it, or on
  a card that offers neither, the yes is for that list only.
- **Taking trust back,** or a folder becoming shared, stops the next item. A list
  the person approved also stops if trust falls below what stood at the yes.

### What the host must supply

Never take one of these from a model's words. If the host can't show it, it uses
the value in the last column, which asks or refuses.

| Fact | Say yes only when | Otherwise |
| --- | --- | --- |
| `Known` folder | It isn't private | Leave it out, which refuses it |
| `Known::unshared` | The system or the sync service says nobody else can see it. A network folder, a guest account's folder or an unknown service can't say that | `false` |
| `Place::New` | It isn't a copy of a file that stays where it was | `CopyOf` |
| `Kind::Text` | Plain text by name and content | `Other` |
| `Kind::Document` | A document, sheet, slides or PDF without macros | `Other` |
| `Move::picked` | `Person`: they named or selected this file, or a folder whose every file is meant. A choice among files is `Code` or `Model` | `Model` |
| `Move::placed` | `Person` or `Code`: the folder and the whole name. A name with any part a model wrote is `Model` | `Model` |
| `Move::kept` | `Kept::compare` read both files, each at its version in the list | `None` |
| `Rights::outside` | `false`: this reader has seen no page, mail or document that may be someone else's, also before the job began | `true` |

`Kind::Other` includes anything that can run, shortcuts, hidden files, and files
other programs take orders from, such as `AGENTS.md` and `desktop.ini`. So is a
download, an attachment or an unpacked file, since Kumo didn't write it. `Person`
holds for the request it came with, not for later steps.

The host must also:

- List every folder a step touches, those around it and those with settings. For
  a folder that moves, also list each shared folder inside it, and refuse the move
  if one inside is private. Put the person's own files under one outermost folder
  and name it in `Rights::all`. Startup, program and system folders stay out of it.
- Use the same identity for a folder as an item and as a place. Give one the
  list creates the place it will have. A folder's version is what it holds.
- Make new files, folders and copies in a work area on the destination's volume
  before suggesting the list, so each has an identity to save.
- Choose the folder on the card from the person's words, no wider than they need.
- Call `Rights::trust` for each folder a search enters. Skip stricter ones and
  say so.
- Save a remembered setting together with its attempt.

## Finding and reading documents

`crates/brain/src/documents/` is beside the rules because it does blocking I/O. It has
no chat, model or job caller. The host must check permission, provide the
selected **absolute long path** and all private roots (including profiles,
databases, logs and crash reports), and run it on a blocking worker. Keep the
returned `Folder`, not its spelling. Check permission again before reuse.

`platform/documents/` lists through directory handles and opens one component
relative to its parent. It checks the opened identity before reading. Windows
shares delete so that a rename or a save can proceed. Links, reparse points,
offline placeholders, special files, private roots, dot-prefixed names and
known sign-in stores are refused. This location policy cannot detect secrets
copied into ordinary documents. A folder named `Library` is not itself a keychain.

`find` scores filenames, filters modification times in `[since, before)` and
searches extracted text with ripgrep's matcher. Words are case-insensitive
literals; whitespace between them can span line breaks.
It streams one hit per file, with the first matching byte range. Keep the
highest scores, not the first arrivals. There is no index. Only
`Summary::not_found()` means absence. `excluded` counts deliberate exclusions
separately from failures in `skipped`. A known nonmatching filename leaves
no gap, but a skipped subtree, partial read or cancellation does. Stop is
cooperative, not an interrupt of a blocked OS call.

`read` names the file and source byte count. Use `page(0)` then `page(next)`
on **that same snapshot** for up to 16 KiB of UTF-8 at a time. Input is at
most 8 MiB: UTF-8 or BOM-marked UTF-16, local HTML text (1 MiB), Word text or
Excel cells. No legacy Windows code page is guessed. Password-protected
Office packages return `Password`, not `Broken`. Word uses saved field results
and one branch of alternate content. It appends nonempty headers, footers,
footnotes, endnotes and comments under their part names. Excel shows stored
values, not formatted display: `R2C3` is one-based; `R2C3=` marks a cached formula
result, which may be stale. Nothing recalculates, runs a macro or loads a link.

Check `unread` on the document or any page. Its length counts omissions:
unread Word parts, revisions, generated list numbers (including inherited
paragraph numbering) or individual Excel sheets and cells with reasons such
as a missing cache, unsafe number or ambiguous date.
Excel streams up to 32 MiB per worksheet, 12 MiB of shared strings and 40 MiB
of relevant expanded XML overall. Word XML and workbook metadata parts are
limited to 2 MiB each, with 8 MiB total expanded Word XML. The two examples under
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
   expected source, or nothing if the destination is taken. The gate must match
   the approved list, check again at the point of use, never overwrite, and
   admit at most one item at a time.
3. On interruption close the gate first. After the helper exits, inspect the
   whole saved list. A known unsent suffix stays unsent, even if someone else
   moved a file. Count a move only if that file is at the destination and
   gone from its source. In both places or neither, it is uncertain. Another
   file in its old place or under the name it wanted doesn't change that.
   A delayed service needs a bounded lookup before reporting uncertainty.
4. Recover **from the committed record**, not a queued save. An open list
   loses its volatile progress; inspect, never resend. Without a surviving
   gate receipt the disk can establish location, not who moved a file.
   Commit `Record` before accepting another step. Unknown effects stay blocked
   across corrections and resumes. Guard against duplicates across jobs in
   the store too.
   Undo is a new attempt naming its original, checked like any list. Reverse only
   known successes, last first, so files leave a new folder before it goes. Skip
   files changed since, including edits that kept the same ID.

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
