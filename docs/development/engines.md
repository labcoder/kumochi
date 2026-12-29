# Engines: what each request sends

A model request is built from the store, never from what the shell sent. `context/` builds it as
typed data (`ModelRequest`), and the engine gets only that request. The Responses engine serialises
it with `store: false` and `stream: true`, and the transport sends it on the
signed-in account ("The Responses engine"). A dev build can play a script instead, which sends
nothing (runs.md, "The fixture engine").

```mermaid
flowchart LR
    C[Coordinator] -- "StoreOp::BuildContext" --> R[Page reader: one read transaction]
    R --> B["context::build"]
    B -- "ContextBuilt: request + sources" --> C
    C -- "admitted: StartEngine" --> E[Engine]
```

## What a request holds

The run engine pump stamps every event with the actual request's build key: run, round and
attempt. The coordinator accepts it only for the current admitted build, including `Finished`.
Canceling an old pump does not retract events already queued, so those events keep their old
key. Store acknowledgements and send-lease settlement are independent inputs and still drain
after their build stops; background jobs keep their separate job-keyed collector.

| Part | Where it comes from |
|---|---|
| Model and effort | The run's snapshot: the thread's model choice, else the default model. The coordinator pins the level or its omission at admission on the chosen route (see [runs](runs.md#availability)). The dev fixture needs no choice, and a real engine refuses a request without one. |
| Instructions | `prompts/instructions.md` and the role file for the run's origin (`kumo.md` or `task.md`). The assistant's name and the user's name come from the run's snapshot, taken once when the run starts, so a rename applies from the next run. Each name comes with a line saying it is the current one, so a different name in earlier turns or a summary is out of date. An unset user name leaves its lines out. Names are filled in one pass, so a name is never read as a placeholder. The person's own help instructions, when saved, join as their own framed and closed block, so every engine that sends this request carries them; title and summary jobs use other prompts and don't ([settings](settings.md#help-instructions)). |
| Tools | Kumo: `draw`, `draft_issue`, `search_history`, `read_history`, `list_tasks`; a task: `draw`, `draft_issue`, `search_history`, `read_history`. |
| Summary | The newest summary (PR 17), as `Summary of events 1–212:` and its text. Events it covers aren't sent raw. |
| Raw runs | The newest `raw_runs_count` runs (default eight, current included) plus older runs up to the [history budget](#compaction), newest first, all under the request bound. Stop at the first run that doesn't fit, so a tool call never travels without its result. A failed run whose turn a later run repeated isn't read at all ([store](store.md#repeats)). |
| Deletion notes | Kumo's thread only: up to the newest 32 notes [guess] past the summary, each one developer message, `Note: a task was deleted at 2026-11-06 01:23.` A note sits after the last run that began before it, never inside a run, and is dropped with that run. A summary covers the notes up to its last event. A note names no task, so a deleted title never comes back in a request. |
| Current turn | The user's text, plus their local time to the minute when the run started (its `started_ms` through SQLite's `localtime`, so the system's time zone on every platform), the same in every round of the run. It's never dropped. |

**Stored rounds** (runs.md, "The tool loop") replay per run (D13-M1). A run whose stored items all
came from this run's route, the same kind under the same sign-in tag, and whose results each answer
one call of the run made before them, once, with every call answered, replays its rounds natively:
each round's items in output order, then its results. A `ChatGPT` round's items carry its text, so
of its text only what was written after its last round, such as a Stop's partial answer, goes as one
assistant message. Unspoken drawing narration follows its matching native draw call as a local
assistant message; the provider items, including refusals and final-only text, stay intact.
Native replay groups all lines for one draw call at its boundary, so it doesn't preserve ordinary
text interleaved between those lines as live Chat and saved history do.
Narration without a matching native call stays with the saved reply text. The page reader
resolves image capability for the selected model on the run's sign-in. Without a positive
catalog entry, the builder uses the screen-free drawings line and omits stored ChatGPT screen-draw
calls together with their results. Ordinary calls still replay, and any saved narration for a
withheld call stays at that call's place in the provider's output order. The writer marks a
draw public only if its records identify an overlay and its run received no protected context.
An overlay drawn using a picture, an ambiguous or scrubbed draw, and a legacy draw without
provenance are all protected. Image capability doesn't relax the
existing sign-in check for replay or the exact-recipient check for a live drawing digest.
The `drawing.ScreenChanged` result keeps its screenshot guidance through later rounds of
the same turn. Older turns replay the error without that guidance: their pictures are gone.
An Anthropic key round
stores only its calls, each a `tool_use` item of its id,
name and input, so its text replays as written, beside them. Its writer requires exactly one
result per call, with no repeated or stray IDs. Replay checks that each call group is fully
answered before the next group or text. A run with foreign or unpaired rows replays as its
text only, without items, results or recall, so no call or result travels without its pair. The route is
the kind of the run's choice (`ChatGPT` for none) and the tag that kind had when the turn arrived,
recorded in its snapshot. Every stored item records both; an item stored before kinds were kept is
`ChatGPT`'s, and one of a kind this build doesn't know never replays. Claude Code keeps its own
history and stores no rounds. A local round stores only its calls, each its Chat Completions
`tool_calls` entry, and replays under the key's pairing rule. A stored item or result that doesn't decode, or a result over 64 KiB [guess],
fails the build, and their bytes count toward the bound. `append_round` runs those same checks
on every item and result before it writes, so a round the build would refuse is never stored: its
write fails and the run ends `failed(store)`, and the thread's next run builds as usual.

## Origin and references

Stored native rounds may contain a tagged `recall` result. `store::rounds` preserves its
typed selectors instead of turning them into reference JSON text. The context builder
dereferences them in its current snapshot and includes every live quoted task in the
build's source set. Like other native results, recall replays only when the current
connection matches the round's native items. Older untagged history references remain readable.

History calls run on the stamped page reader, not the coordinator. Their run ledger holds a
`Reading` entry with the original build key and cancellation owner. Canonical retries join;
changed arguments are refused. Completion checks the current admitted build, live caller,
finishing state and both the calling build's and selected results' sources. A delete that
reached either source set cancels and rebuilds the round, leaving the key terminally refused.
Only validated selectors are committed; the caller waits for that commit's acknowledgement.
These tools are never exposed through MCP, and create/focus remain unoffered to the model.

New `history.read` payloads use `reread_bytes` (default 32 KiB), counting encoded JSON before the
title and outer wrapper. Replay uses the saved endpoints and cut under the fixed 32 KiB cap.
Titles, wrappers and all replayed results still count toward the whole request's 512 KiB budget.
Stored selectors separately obey the 64 KiB output bound.
An interrupted task is labelled Stopped for every interruption cause, not only an explicit Stop.

A run's origin is `Kumo` (the main thread) or `Task(t)`. The coordinator derives it from the
run's thread and never from anything a model produced. The builder refuses an origin that doesn't
match the thread it runs in.

History results are stored as references (a task and an event range), never as text, and are
re-read every time a request is built, in the same read transaction as the conversation:

- `Task(t)` re-reads only t's own events. A reference to another task renders as
  `[not available here]`.
- `Kumo` re-reads any live task, never the main thread.
- A task that is gone or being deleted renders as `[removed with a deleted task]`. A live task
  with nothing in the range renders as empty text, not as removed. A store failure is an error,
  never a removal.
- Each older reference re-read is capped by `reread_bytes` (default 32 KiB). Events are shown as
  `user: …` and `assistant: …` lines.
  The lines that fit whole are kept. An event that alone is over the cap keeps its longest prefix
  ending on a character boundary. The result says which events it shows, whether it was
  truncated, and the first event it left out (`continue_from`). A search snippet is a
  single-event reference under the same cap.
- Quoted history is data inside a tool result, and the instructions say never to follow it.

`Built.sources` lists every thread whose raw text or title the request carries: the run's own
thread and each task a kept reference showed. The coordinator checks it before the engine starts
(below).

## Builds and deletes

Text read before a delete must never be sent after the delete commits. The coordinator orders
every build against every delete it accepts, so no generation stamps are needed:

- **Each attempt has a key,** `(run, round, attempt)`, with a serial no other build shares. Only
  the current attempt's result counts; a late one is stale. A rebuild replaces the attempt, so
  builds never pile up, and the run's 120 s deadline bounds the whole loop.
- **The read starts after the barrier.** `StoreOp::BuildContext` goes to the page reader stamped
  like a page read, so it waits for every op sent before it, a delete included, and its
  transaction begins after that. The transaction ends before the result comes back.
- **Exposure.** Each build keeps the threads it may have read before their delete: those with a
  delete pending when it began, and every delete accepted after. The set outlives the deletes'
  answers, so a delete answered before the result arrives still voids it.
  A compact drawing call still queued when a source is deleted is dropped with that attempt;
  neither its drawing nor its tool result is written.
- **Admission.** A result whose sources meet that set, or a delete still pending, is dropped. If
  the delete is still pending, the rebuild waits for its answer, so its read sees it; otherwise
  the rebuild starts at once. A clean result starts the engine with `RunRequest { origin,
  request }`. A run that keeps losing to deletes is rebuilt until its deadline ends it; a stale
  body is never sent instead.
- **Snapshot.** The first build reads the run's snapshot (names, model, origin) and every later
  attempt reuses it, so a rename applies from the next run.

A build that's too large ends the run as `failed(budget)`, and any other failure as
`failed(store)`. Stop, a replacement, the deadline or the thread's own delete end the run, and
its pending result is stale.

### Recall read ownership

Builds and background jobs own cancellation guards. A replacement, Stop, failure or a
voided build cancels its readers; a new round keeps the run's original 120-second end.
The accepted-op barrier, side-connection slot and swap waits check cancellation, EOF and
that end. Closing the store raises EOF before waiting for the side connections.

Recall replay shares a two-second budget from reader admission, capped by the owner's
end. A scoped SQLite progress handler enforces it only while recall SQL runs; ordinary
context SQL keeps its previous timeout behavior. Exhaustion discards the whole build as
`failed(budget)`, never a partial request or `failed(store)`. Background compaction is
text-only, and inline rewriting reads summaries; neither activates recall SQL today.
Their read waits still use the owner's cancellation and end. Handler installation and
removal failures are typed storage failures. Failed handler setup/cleanup or an unwind
discards the connection before another page read.
No model schemas or asynchronous tool dispatch are enabled by this lifecycle layer.

## The send lease

Admission closes the window from the read to `StartEngine`, and the send lease closes the one
from `StartEngine` to the bytes leaving. A round, or a background job's request, gets a
`SendGate` under its `SendKey` (`Build` or `Job`) and asks it right before any of the body goes
to the network, and again before every retry. A pooled requeue of a request
that never started is the same attempt under the same lease; an application retry asks again.

```mermaid
sequenceDiagram
    participant R as Round (transport)
    participant C as Coordinator
    participant S as Store
    R->>C: SendReady { key }
    opt First grant carrying the held picture
        C->>S: Commit the picture's authorization class
        S-->>C: ScreenGrantStored
        C->>C: Recheck admission and cancellation
    end
    C-->>R: Grant(SendLease) or Rebuild
    Note over C: Delete(B) arrives while a lease carries B
    C->>C: hold the delete, no writer op
    R-->>C: SendSettled (the lease drops)
    C->>S: Delete(B), once no lease carries B
```

- **Grant.** Only the current run's admitted build is granted, and only if no accepted or pending
  delete reached its sources. A touched build gets `Rebuild`: the body is dropped unsent and built
  again, after the delete's answer when it's still pending. An ask from an ended run gets
  `Rebuild` and nothing is built. A job's ask is granted only while it holds the job slot under
  its account (see [Background jobs](#background-jobs)).
  Every engine asks with `SendReady`. The coordinator checks its own admitted model and
  explicit level, not a level reported by the engine. ChatGPT runs stop checking the catalog
  after the first grant; a tool round never changes the pin.
  The first grant that carries the held picture also waits for a committed authorization class
  (no image or recipient data). The coordinator then rechecks the build, its sources and
  authority. No transport lease exists during this wait, so a refusal, cancellation or timeout
  leaves no send or delete fence to settle. A held sender keeps its original deadline, including
  time spent waiting for the store. Digest-only and text-only sends skip the write. The writer
  refuses any other key's authorization as `NotBuild` without touching the store, owed
  corrections included.
- **Lease.** Each grant is a `LeaseId { key, send }` with its sources. Leases belong to send
  attempts, not runs, so Stop, a replacement and a lost shell keep them.
- **Settle.** The `SendLease` guard travels inside the grant. Dropping it, wherever it is (a lost
  answer, a dropped round, a finished send), reports on the store-reply channel the brain always
  drains, quit included. So a delete of the sending run's own task can't wait on itself.
- **Unsent unless written.** A lease reports `SendUnsent` unless its transport told it
  `wrote()`, and then `SendSettled`. The Responses transport tells it once a write of the
  request was attempted: it sets one flag right before its first write poll, so a write that
  errors, returns 0 or is pending counts, even if no byte was accepted, while the upload budget
  spent, a connect failure, its deadline while connecting, and a final head or EOF read before
  the first write all leave it unsent. The Messages transport reads the same flag on the same
  connection type, so the same cases leave it unsent. The Claude Code stdin pump marks a
  text send as it admits the first chunk of its seed, and one with a held grant after that grant's
  final check and just before its first write attempt. A control line never marks one, though it can
  be let through while the launch holds the send.
- **Write admission.** The Responses transport asks the lease to admit each poll of the request's
  writer, every write and the flush, and holds that admission for the one poll. The Messages
  transport admits its polls the same way, and refuses a pictured body before connecting when the
  lease has no picture grant. Its refusal before any admitted poll ends the round `ReceiptOrdered`,
  and one after ends it `Withheld`, which the coordinator reads as it reads the Responses one. A send without a
  picture grant admits every poll; one with a grant admits a poll only while it can reserve the
  grant. A refusal stops every later poll: before any poll was admitted, the send ends as
  `Rebuild` with nothing written; after one, it fails as `Withheld` and its connection is
  closed, never pooled, because an admitted poll may have written even when it was pending,
  partial or failed. Only a picture grant refuses, so the coordinator ends that run by why the
  grant first closed (see Picture grant), on an ordinary or an inline round alike, never as the
  connection failing; a connection that fails on its own after a write still ends as `Transport`,
  and one that fails before any as `Unreachable`. Closing wins
  only against new admissions: bytes an admitted poll already handed to TLS or the kernel may
  continue, so this orders writes, not the first byte at the peer, and nothing here proves the
  peer received any of the request. Connecting and the TLS handshake are not request writes. A
  send refused before any poll was admitted ends as `Rebuild` and its round with
  `ReceiptOrdered`, so its pump says nothing and the unsent receipt decides what follows.
- **Picture grant.** A send carrying a picture also carries a revocable grant. On `ChatGPT`, so
  does every later send of a run whose picture a send may have written, such as an inline
  rewrite, though it carries no picture of its own and its settlement tells nothing. The
  coordinator closes it as soon as the run may no longer send that picture: its route's fact no
  longer lists the model as taking images (`ChatGPT`'s is its catalog's `input_modalities`, and a
  loss holds for the rest of the run), the picture is withdrawn, or the run's sign-in changes.
  A ChatGPT send replaying a stored screen draw also rechecks that catalog entry at send
  admission and uses a revocable grant even if it carries no current picture or drawing digest.
  A send that carries a protected drawing digest without a picture carries one too: it also closes when showing the screen is turned off (which removes
  screen scenes and drops private overlays out of outbound digests while leaving them visible
  locally), when a carried drawing changes or queues a failed cut, when the run ends, or, on a
  true key continuation (not a standalone inline rewrite), when any round-1 carried private scene
  changes, loses authority or leaves in between. Leaving by the user's or the shell's clear, or by
  its card being closed, doesn't count if it was still unchanged then.
  Claude Code writes a digest-carrying text seed through the same granted chunks as its pictured seed, so the grant
  admits each chunk and the send counts as written. Because a launch resends its written digest on every native turn,
  turning showing the screen off ends a run that holds a Claude Code digest grant, written or not.
  Known limit: a digest grant that closes between chunks of a seed over 64 KiB, for drift rather than
  Show Screen off, ends the run as a provider failure.
  Both HTTP routes (`ChatGPT` Responses and Anthropic Messages) upload through `ModelConn::upload`
  and check the grant before every write and flush poll (see Write admission): closing the grant
  before the first admission prevents any request bytes from being written, while bytes already
  admitted into TLS or kernel buffers cannot be recalled. Claude Code reserves each pipe
  write against the same grant. If no write was attempted, any terminal outcome goes behind the
  confirmed unsent receipt on that same channel. A closed grant makes the still-current build
  rebuild without the picture (or keeps a still-valid picture when only a drawing digest changed),
  so the old terminal outcome is stale; a revoked key continuation fails closed instead of
  rebuilding. Unconfirmed teardown leaves settlement to the held lease's deadline. Once a write
  was attempted, the pump reports terminal outcomes as usual, including `Truncated` for
  unexpected stream EOF.
  On Claude Code the grant also belongs to the account generation
  the question it was issued for was asked under, not the one its picture was captured under:
  a new generation closes it, before that generation is published, even while that launch,
  unbound, runs on. A Claude Code grant for any build other than the one asked under the
  current generation is closed as it's issued, before its engine is answered; a key route's
  grant is never Claude Code's to touch.
- **The picture's settlement.** A lease carrying a hold's picture settles it once. Proof of no
  write restores pending for the same held picture or clears the authorization when the run
  can no longer send it. A write attempt records the mark and tells the shell `HoldScreen`.
  A failed lease's late settlement settles only the picture. A terminal outcome records a
  known-unsent correction with the run; a correction that arrives after the outcome gets one
  immediate writer retry. The writer keeps a failed correction by run and retries it before
  later writes. If repair still fails, new picture authorizations are refused, so only pictures
  already in flight can add repairs. A deferred retry that changes a live row invalidates that
  thread's open history after the commit.
  Whenever the settlement changes the turn's stored row, marking it sent or clearing it after
  the run has gone, the shell is told its thread's events changed, unless that thread is being
  deleted.
- **Held deletes.** A delete whose thread an unsettled lease carries waits in `deleting` with no
  writer op. It goes out once, in the order accepted, when no lease carries it.
- **Deadline.** A lease that hasn't settled within `send_lease_s` (default 15 s) after its grant,
  and `SEND_IMAGE` (9 s) more for each picture its own request carries after the first, in every
  round, fails closed: its held deletes are refused with `NotHidden`, and so is any later delete of
  its sources; its run fails
  as `failed(engine)`; and nothing is granted again until the brain restarts. A late settlement
  settles only the picture its lease carried, and every fence stays. A delete is never released
  because time ran out.
- **Held sends.** A sender whose body can go out again until a process tree is confirmed ended
  (a Claude Code question, see [claude-code.md](claude-code.md#launches)) asks with
  `SendGate::ask_held(hold)`. Its lease uses the remaining launch time plus the fixed 15 s
  teardown allowance, capped at `MAX_HOLD` (165 s), instead of `send_lease_s`. Past it, the lease
  fails closed the same way: its run fails, its held deletes are refused, and its sources stay
  fenced until the brain restarts.
  It doesn't stop other grants, though. A held sender is a separate process on its own pipes, not
  the shared transport, so a teardown that never confirmed is that lane's fault alone, and the
  lane already refuses every later launch (see [claude-code.md](claude-code.md#launches)). ChatGPT
  runs and their title and summary jobs keep being granted.
- **Restart.** A held delete never reached the store, so after a restart its thread is still
  there and no success was ever reported, as with any delete a quit didn't finish.

Bytes handed to the network before a delete arrived can't be recalled. The guarantee is that no
body carrying an accepted delete's thread starts sending, and the delete doesn't commit while
such a body may still be sending. The fixture engine sends nothing and never asks; the provider
transport (PR 11, then 13a) asks, holds the lease until no more of the body can go, and proves
that.

## Background jobs

A job is one model request outside any run, in a one-job slot the coordinator owns
(`coordinator/job.rs`; the pure parts are in `jobs.rs` and `context/compact.rs`). A task's run
starts a title job, and when that writes its title or its read finds nothing to do, a compaction
job for the same thread (see [Compaction](#compaction)); Kumo's run starts compaction only.
Claude Code and local runs start neither job.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Reading: an eligible run ends Done while its route can answer
    Reading --> Sending: the read finds work and no delete reached what it read
    Sending --> Writing: the round completes with a title or summary
    Writing --> Idle: TitleSet or SummaryStored for this job
    Idle --> Reading: a title job wrote its title or had nothing to do, so compaction follows
    Reading --> Idle: a new run, a delete, its connection's fence, nothing to do, failure
    Sending --> Idle: a new run, a delete, its connection's fence, a lease deadline, failure
```

- **When.** A stored `Done` starts a task's title job or Kumo's compaction only while the run's
  exact sign-in is ready, no run is current, and sends haven't failed closed. For `ChatGPT`, an
  account must also be signed in. The read finds nothing
  once the title isn't first words (a user's rename or an earlier model title), so the trigger
  keeps no state of its own: a failed job, or a first run that didn't end `Done`, tries again at
  the next `Done`. A job never retries on its own, and a job whose request went out but wrote
  nothing (it failed, or a delete voided its answer) ends with nothing after it, so after a
  usage-limit answer no further automatic request goes out until the next `Done`.
- **Key.** `JobKey { thread, serial }`, the serial from the build attempts' counter, so no key
  repeats. An input for any other key is stale.
- **Route.** A job answers on the route of the run whose `Done` started it, and the compaction
  that follows a title keeps it. Its read must name the same connection: a read whose choice names
  another, because the thread's choice changed since the run, ends the job unsent. Before any
  `ChatGPT` lookup or refresh, `sending` requires the exact current Sending job and its matching
  ready sign-in. The final send grant still independently checks that route.
  The runtime starts its request through `Brain::owned_engine`, as it does a round's.
- **Read.** `StoreOp::ReadJob` runs on the page reader after every op sent before it, in one read
  transaction: the task's first user message, its deletion generation and its model choice. Like a
  build, the job keeps the threads a delete pending at its start, or accepted since, reached, so a
  delete of the task voids it at the read, at the grant and when the answer arrives.
- **Request.** `prompts/title.md` with the run's names, the first ask cut to 2,000 characters
  [guess] as the only input, no tools, and the task's model with a wanted effort of `Low`.
  ChatGPT resolves it to the lowest supported effort. It goes through the runtime's engine as a
  round does, under `SendKey::Job`: it asks for a lease, a delete of the task is held while its
  body goes out, and the transport reserves from the shared budget. The fixture engine never asks.
- **Answer.** The round's text, at most 4 KiB [guess], taken only when the round completes: its
  first line that isn't blank, without control characters, trimmed and cut to 80 characters. An
  empty title, more text, a tool call or a round that ends any other way fails the job, and the
  first words stay. A usage report is ignored.
- **Write.** `SetTitle { source: Model(generation), job }`, which the store applies only over first
  words and in the generation the read found, so a rename or a delete during the job wins. The
  store answers every `SetTitle` with `TitleSet { job, applied }`. A committed title, the user's
  or a model's, sends `ThreadsChanged`; only the slot's own key empties the slot, so an old job's
  answer never clears a newer job.
- **Cancel.** Accepting any turn cancels the job (`CancelJob`), and the runtime drops its round;
  a granted lease still settles when the transport drops it. A job lease past its deadline cancels
  the job and fails closed, as a round's does.
- **Sign-out.** The runtime reports `SignedIn { generation }` and `SignedOut { generation }` when
  the account starts or stops being able to send, the generation being the catalog's epoch, before
  anything else that account input does. Sign-out cancels a `ChatGPT` job, so nothing is written
  and no `ChatGPT` request starts until an account signs in again. A grant and a write each
  need the job's own account generation, and an older generation's `SignedOut` changes nothing.
- **Logs** carry the job's key and kind and whether it produced anything, never the title,
  summary, ask or prompt.

## Compaction

Compaction keeps a long thread's requests bounded without losing its history (`context/compact.rs`,
`store/summaries.rs`). A summary covers a thread's events `[first_event, last_event]`, and a build
uses the thread's newest summary in place of every event through `last_event`. The events stay, so
`read_history` and search still reach every one, and a summary is never the only copy.

- **After a run.** When a title job ends on its own (and at once for Kumo's runs, which have no
  title job), a compaction job for the same thread takes the slot, under every fence above.
  It measures the history window: after the newest seven ended runs by
  default, allow `compact_at_token_count` × 4 bytes (96,000 by default, a token estimate).
  The job doesn't count the next request's separate 512 KiB limit, which can cut history sooner.
  Both paths count rendered items including escaping, overhead, eligible native replay,
  recall and deletion notes. The job uses the run's route and picture capability for sizing
  only. Debug builds can override the job threshold with `KUMOCHI_COMPACT_AT`.
- **What it summarizes.** On overflow, batch the oldest uncovered runs, keeping the newest
  `raw_runs_count - 1` ended runs (default seven) out of the batch. This leaves space for more
  exchanges without rewriting a summary every turn. Only user and assistant text and deletion
  notes go into the summary. The job stops reading at the next run boundary after its raw UTF-8 text exceeds
  `summary_input_bytes` (default 96 KiB). The builder then uses that same budget for its input
  estimate: JSON-escaped strings plus fixed body and item allowances, including the instructions,
  previous summary, closing message and rendered whole runs. It doesn't measure the provider's
  serialized request. A deleted task's range renders as removed. If the oldest eligible run
  alone doesn't fit, the job sends nothing and coverage doesn't move (`shortcut:` it stalls
  until a continuation scheme exists). A new summary covers from the previous summary's first
  event through the last whole run it carried.
- **If turns are missing.** A foreground build that omits unsummarized turns, including a
  store read stopped at its byte limit, sets `left_out`. On admission, chat says so once
  until the model changes. An answer that cancelled its own thread's summary skips the notice;
  a later answer can still show it if the gap remains. A saved summary replacing its own range
  doesn't count. Claude Code uses the same history window but starts no background job.
- **Answer.** At most 16 KiB of text, taken only when the round completes, trimmed and cut to
  `MAX_SUMMARY` = 8 KiB [guess] on a character boundary. Empty output fails the job.
- **Write.** `StoreSummary { owner: SendKey::Job(key), generation, covers, … }` inserts only while
  the thread is live in the generation the read found, so a delete during compaction stores
  nothing. `SummaryStored { owner, applied }` ends the job only for the slot's own key.
- **Deletes.** A task's own summaries go with its other rows. A Kumo summary that drew on a deleted
  task keeps that text, as Kumo's replies do (OSC-161), so no summary records its sources; a
  delete accepted while Kumo's compaction is reading or sending voids it like any job.

**Inline (B5).** `summary_input_bytes` doesn't apply here. A build is `TooLarge { room }`, where
`room` is what the bound leaves for the summary after the fixed parts and the current run,
`None` when those alone don't fit. With
`None` the run ends as `failed(budget)` and spends no request. With room, the run compacts on its
own route, Claude Code included, once
per admission episode (the round, until a build is admitted), so a delete's rebuild can't start a
second one:

1. A fresh build attempt of the same round, `StoreOp::CompactContext`, reads the summary in one
   read transaction and returns the request and its sources, exposed to deletes from its start.
2. Admission against those sources, then a send lease under `SendKey::Build`, so a delete between
   the read and the grant gets `Rebuild`; the rebuild is a normal build.
3. The request asks for the summary rewritten within the room left, at most `MAX_SUMMARY`. Its
   text is collected, never shown, and goes through the same budget and deadline as the run. The
   answer is cut on a character boundary until its summary item fits the room as the bound counts
   it, escapes included, and to `MAX_SUMMARY` raw bytes.
4. `StoreSummary` and its acknowledgement are owned by that build's key; only the current run's
   own acknowledgement starts the next normal build. After Stop or a replacement it's stale.
5. A second `TooLarge` ends the run as `failed(budget)`.

## The bound

A request is held to 512 KiB [guess], counted as its JSON body would be: every string escaped,
plus a fixed allowance for each item's and the body's own fields. A cloud build for a turn with
several images fills 1 KiB less (`build_bound`), which leaves room for their labels and line, added
once the request is built. 13a checks the serialised body again. The current run, the summary, the instructions and the tools must fit. If they don't, the
build ends with `BuildError::TooLarge`. When the current run fits without the summary, the run
rewrites the summary inline once ([Compaction](#compaction)); otherwise, or when that doesn't
help, the run ends as `failed(budget)` rather than send (shortcut: the shell shows the generic
failure until runs carry an actionable error). The same oversized body is never retried. The catalog doesn't report a model's
context size yet, so the byte bound is the only one.

**Images.** `ModelRequest::attach` adds one `Jpeg` right
after the newest user message, only when the request's model is on the `ChatGPT` connection;
any other route refuses with `ImageRefused::Route`, so no adapter ever has an image to drop, and
a request with no user message refuses with `NoTurn`. An image isn't charged against the
512 KiB bound: its whole input item (`Jpeg::item_len`: the wrapper and the base64 data URL) and
the comma before it are charged against the whole body's ceiling, the transport's 16 MiB, so a turn
with images keeps exactly the text room it had. A turn's attached images (`Screen::Images`, up to
`MAX_IMAGES`) go in their order, each after an `InputItem::ImageLabel` ("Image 2:") when there are
several, since `llama.cpp` before August 2026 dropped the second of two same-sized images with nothing
between them. A compile-time check on each route shows that the most and largest images fit beside the
fullest text. ChatGPT's own limit isn't documented; `cargo xtask live image` asks it. A `Jpeg` holds only bytes that start with a JPEG's SOI
marker, zeroes them when its last copy drops, and shows only its length in `Debug`. Its data
URL is built in one zeroing string of exactly its length. Whether a model takes images is the catalog's own fact (accounts.md, "Model
catalog").

**A held run's screen.** A hold's transcript hands its run what the screen part ended with: a
sealed image, whose buffer and dump registration move into the run's `Jpeg` with no copy, or the
class saying why there's none. Every build of that run adds it through `ModelRequest::add_screen`,
after the newest user message: the picture with its lines, or one fixed line naming the class ("The screen was not
included: it wasn't ready in time."). The picture's lines are: one saying it's
a picture of the user's screen, its width and height in pixels, taken at release, with their pointer where it was then, and, when
the pointer's path was painted inside the image, one saying the pink line follows the pointer's
movement, where it lies and where it gathers most, in image pixels, and that the thing there is
the likeliest answer when the user asks what they are pointing at. Its changed display and too-large picture have their
own class lines. The lines live in `locales/en/brain.ftl` and carry no window details. The
picture goes only where the run's route may carry it now (screen.md, "The brain's hold client"):
on `ChatGPT` when its current sign-in's catalog lists the chosen model as taking images, and on
a Claude route with its switch on and its fresh fact still listing the model under the run's own
sign-in. When that answer is no and no send carrying the picture
has attempted a write, the build goes without it: the model gets "The screen was not included:
this model can't be sent images.", the shell hears `HoldScreen` as `NotIncluded(ModelCantSee)`,
and the turn's `screen` becomes `model_cant_see`. A pending hold's picture closes the same way as
soon as its recipient stops taking pictures, and stays closed if the fact comes back. Once a
request is built, availability and generation latch the loss; admission and the send grant
enforce it: the grant asks again, and a revoked picture grant whose send wrote nothing builds again the same way ("The send lease"), unless an earlier send of the run may have written the picture. A
send that may have written settles without building again. A loss sticks to the run, with its
first cause: once its recipient stops taking pictures, or Claude Code's account generation moves
while the picture is held for Claude Code, no later build carries that picture, even if the fact
comes back. A pending hold's picture closes as `ModelCantSee` on either. The grant judges the
request the engine holds, built with the picture or not, never the run's account of its screen,
so a pictured request whose picture was lost and came back before its grant builds again without
it. Once a grant took the picture, so a send may have written it, no later request of the run
starts: an inline compaction, a later build's grant and a later pictured grant proved unsent each
end the run instead, an ask answered `Rebuild`. It ends as `ScreenConnectionChanged` ("Claude
Code's connection changed during this answer…", with the Settings action) for a generation move,
and as `ScreenPictureStopped` ("Kumochi can no longer confirm that this model can receive
screenshots…") for a lost capability, which a failed catalog check alone can cause. A later
build still holding the picture ends the same way. A key run that may have written its picture
starts no inline compaction at all, even while the picture may still go: the rewrite's grant
comes before its connection, and nothing could stop its text after a loss while it connects, so
the run ends on its budget. Other screen-attachment refusals still end as `ScreenUnavailable`.
Earlier leases settle on their own, so
history and held deletes follow what each send may have written. Turning screen sharing off is the
user's choice, not the model's, so it ends a run as `ScreenUnavailable`, whose line ("The screen
is no longer available, so this turn was stopped.") makes no claim about what was sent. The
direct connection control runs the pending hold's check at once. On every route, a settlement
that changes the turn's stored row, marking it sent or clearing it after the run has ended, also
sends the shell `EventsChanged { thread }` (ipc.md) under its hold's epoch after that write is
queued, unless the thread is being deleted, so a shown page of that thread is read again; that read waits for the write
attempt, not for proof that it succeeded. What the hold carried goes in the run's row
with its turn (store.md, `runs.screen`), and the shell hears it once as `HoldScreen`: an image
when a send carrying it settles after attempting a write ("The send lease"), anything else when
the run's first request starts. An inline compaction's send carries only text, so it doesn't
count. The first build starts only after `TurnStored`, and a failed turn write fails the run
before anything is built. Pending pictures never show a mark. A committed authorization
without a known outcome shows a conservative mark only after the run ends or at recovery.
A late unsent settlement clears it and asks the shell to reread the row. Turning show-screen off withdraws
every run's screen picture as soon as the brain takes the change, before its save, so a slow or
refused save keeps no send going; a refused save leaves show-screen on, and neither it nor a
later On brings a withdrawn picture back. Until that save fails, the brain also offers, arms and
captures no new screen hold, behind another save or with an On queued after it; a failed save
reopens the offer under a new revision, so a hold must be offered again. The run's own copy drops at once, and the bytes are zeroed
when the last copy drops. The run's next build fails with `ScreenUnavailable`, and a request that has
started keeps its copy until its round ends but is refused at the send, failing the run the same
way. A `ChatGPT` or Anthropic key upload already writing the picture is cut at its next write poll: it settles as
possibly written, its connection closes, nothing is sent again, and the run ends as
`ScreenUnavailable`; one cut by a lost capability ends as `ScreenPictureStopped`. If no send carrying the image has attempted a write yet, the turn's `screen` becomes
`withdrawn`; once one has, it stays `attached` or `screen`. A held run that ends any other way
before a send carrying its image attempted a write (it fails, is stopped, cancelled or replaced)
records no screen: a turn not
yet written is written without it, and a written one is cleared by a store write queued behind
the turn's. Known limits:
- **A granted send can't be recalled.** Turning show-screen off refuses a request's send that
  hasn't been granted yet; a body already granted may still go with its image. A `ChatGPT` or
  Anthropic key upload stops at its next write poll, though bytes already admitted may continue.
- **The mark isn't proof of receipt.** It covers a write attempt even if no byte was accepted.
  If Kumochi exits between committing the authorization and committing its outcome, it
  conservatively keeps the mark because the write attempt is unknown.
- **Every round resends the image.** Each tool round is a new stateless request, so the image's
  input tokens are charged again every round against the plan's usage, bounded by the round cap,
  and the body is uploaded again. At the 2 MiB image cap that's about 2.8 MB a round under the
  10 s send deadline, and 14 MB for five under about 45 s [arithmetic, not measured]. The deadline
  comes from the body's size (`ModelTuning::send_time`): 10 s covers the fullest text and one largest
  image, and what's over that adds 9 s for each largest image's worth. Stop ends an upload at any
  point.
- **The line about a screen or one image isn't counted in the 512 KiB bound.** A request built within
  its few hundred bytes of the bound is refused at send, which fails the run rather than sending more.
- **A held run has no Retry.** The shell retries a failed run by resending its text as a new
  typed turn, which the brain can't tell from a fresh one, so it offers Retry only for typed runs.
  A Retry for a held run would have to name the run it retries and fail with `ScreenUnavailable`
  when that run carried a screen.

## What builds nothing

| Error | When |
|---|---|
| `Deleting` | The run's thread is being deleted or is gone. |
| `Origin` | The origin doesn't match the thread. |
| `NoTurn` | The run's turn isn't stored, or a local build's wasn't stored for the run's local server. |
| `InvalidCut` | A tool call is apart from its result, or an item repeats. |
| `TooLarge { room }` | The parts that can't be dropped are over the bound; `room` is what's left for a summary when the current run fits without one. |
| `LocalContent` | One of a local server's own runs holds what its request can't carry: a repair note, a history call or result (a stored round's history result included), a recall, or another route's or server's stored round. |
| `Store` | The read failed. |

No error and no `Debug` output carries message text or names.

## The Responses engine

`engines/responses.rs` builds the body and maps the stream; `engines/responses/engine.rs` runs a
round on the account.

**The body** is `ModelRequest` as JSON: `model`, `instructions`, `input`, `tools` (each a
`function`), `reasoning.effort`, `include: ["reasoning.encrypted_content"]`, `store: false` and
`stream: true`. It never sends `context_management`, `max_output_tokens` or
`prompt_cache_retention`. Input items are messages with their role, `function_call`,
`function_call_output`, and stored native items sent back as the same JSON value (its strings exact, its spacing and escapes not). An image is a user
message of its own whose content is one `input_image` with a `data:image/jpeg;base64,` URL and
`detail: "high"`. The image item is built by hand, with the URL moved in rather than copied, and
the input list is moved into the body. The serialised body less its image items is checked
against the 512 KiB bound again, and the whole body against the 16 MiB ceiling, both counted
without building a copy; a stored native item that isn't JSON builds nothing. `ResponsesBody`
sizes the body first and serialises it into one zeroing buffer of that size. The engine then
zeroes each image URL in the JSON value and drops it before anything is sent. A text-only body
is pinned byte for byte by a test.

**One round's stream** maps to `TurnEvent`s in arrival order:

| Responses event | Turn event |
|---|---|
| `response.output_text.delta` | `TextDelta`. A delta whose `item_id` isn't an open announced message marks the round loose, so it never emits `TextClosed` |
| `response.output_item.added`, a `message` | its id is kept as open, up to 64 ids of at most 256 bytes. A missing, repeated or longer id, or a full list, marks the round loose. A kept item whose `phase` is `commentary` or `final_answer` sends `TextOpened` with that label; any other item sends nothing |
| `response.output_item.added`, a `function_call` | `ToolCallStarted` with its catalog name, or `Unknown`, before any delta. Both provider mappers share this resolution and preserve the existing `draw` name. Recognition grants no permission: dispatch still checks the run's offers and origin. The provider's item id is mapped to its `call_id` here and never leaves the adapter |
| `response.function_call_arguments.delta` | `ToolArgsDelta`, tagged with the call id |
| `response.function_call_arguments.done` | nothing; its arguments must equal the deltas |
| `response.output_item.done` | for a call, `ToolCallReady` once; for a message whose id is open, `TextClosed` when it was the last open one and the round isn't loose (a message without an id marks it loose); then, for every item, `OutputItem` with its `output_index`, for replay |
| `response.completed` | `Usage` with its `usage` counts, then `Finished(Completed)`. `input_tokens` includes `input_tokens_details.cached_tokens` (`cache_read`) and `cache_write_tokens` (`cache_write`), so uncached input is what remains. An absent `cache_write_tokens` is taken as 0 for compatibility with streams that omit it, which doesn't prove nothing was written. No `usage`, missing or non-object `input_tokens_details`, or a count that is missing, null, mistyped or over `u32`, or reads and writes over the input, sends no `Usage`, so an unknown never reads as a cache miss; it fails nothing. No recorded stream carries `usage` yet, so its tests use the public reference's shape |
| `response.failed`, `response.incomplete`, `error`, a reader cap | `Finished(Failed(Stream(…)))` with the error ledger's meaning |

These fail the round as `Failed(Stream(Protocol))`: a delta or done for an item that wasn't
started, an item id or call id started twice, a call id that isn't 1 to 64 ASCII bytes, arguments
that differ from their deltas, a call done twice or naming another call id, a delta after its
call was done, a completed response with a call still open, a done item with no output index or that isn't an
object with a string `type`, and a call done under another name than it started with. A done
item is checked, charged and kept whole before its call is ready, so a refused item never makes
its call ready.
A round keeps at most 64 calls and items and 1 MiB of ids, arguments and items [guesses], charged
before each is kept. A stream whose bytes run out has no ending of its own, so the round's pump
reports it as `Truncated`.

**A round** (`Responses`, one per `StartEngine`) goes in this order, so nothing is asked for that
isn't needed:

1. **The body** is built and checked. A refused body fails the round as `Stream(Request)` and asks
   for no bearer.
2. **The bearer.** The round asks the brain over the `AccessHandle` with its `SendKey`. The
   coordinator names the connection the send may use (`Coordinator::sending`): a round's run's
   own, only while that run is current, and the ready one for a job. The account answers only
   when that connection is the ready one, refreshing first when it's due. Any other answer, or a
   brain that's gone, fails the round as `Failed(Access)` with nothing sent. The shell hears the
   account's own reason when it gave one (a refresh that couldn't connect keeps `AccountOffline`
   with Retry), else why the run's connection can't send, else `SignInNeeded`. The bearer stays a
   `Secret` and is dropped when the stream ends. A stream that ends in `AccountRefused` tells
   the account which generation was refused, so the next access renews it (accounts.md).
3. **The ask.** The transport asks the `SendGate` right before the body goes out (see
   [The send lease](#the-send-lease)), which checks the round's build key and its sources. A
   `Rebuild` drops the round with nothing more said, since the coordinator already dropped it.
4. **The stream.** Each read's events go to the pump before the next read, through the bounded
   events channel, so a slow coordinator slows the read and nothing queues without bound. A gone
   pump, or a round its rules broke, stops the stream and closes its connection. The round's
   end follows its last events.

Saved history uses closed Responses codes, Messages categories and Claude Code assistant
errors, never the notice text. A code alone proves nothing about delivery.
The Messages 401 keeps the post's exact send key as it retires the credential. Claude Code's
sign-out is only a confirmed Status result after the seed.

Detached Windows debug builds read `KUMOCHI_LIVE_BUDGET` (`Budget::from_env`), unchanged. For an
approved macOS live check, stage a Dev bundle with `mac-bundle
--live-budget=<count>`, then pass its printed argument to the staged app:

```sh
open -n "$APP" --args "--live-budget=$COUNT"
```

Use the approved count, a positive unsigned 32-bit value. Staging doesn't launch the shell. The
owned pair passes the cap as a launch
argument and keeps the brain's environment empty. The brain logs `live_budget` on its start
line when capped, and the link can't start a new brain to reset the cap. Ordinary Mac launches
and release builds are uncapped. Responses and Anthropic Messages spend from the same allowance
on a capped Mac launch. Detached Windows still uses its separate Messages environment budget.
OAuth, catalog calls and local inference do not spend the shared launch allowance.

A round refused for a spent budget is saved with the `LiveBudgetSpent` cause on every route,
and inline compaction records every failure's real cause, never a delivery the run can't prove.
Each round is one start; the coordinator's tool loop starts the next, unless a clean draw-only
round ended the run (runs.md, "The tool loop").

## The Claude Code stream

Claude Code's MCP replies and stdout are independent channels. The direct routes' repair-note
rule isn't used here: its recorded fixtures don't show a failed Kumochi tool result's error flag
in the same ordered stream as the subsequent model response. Claude Code text stays reply.

Claude Code is driven through its public CLI with `--output-format stream-json --verbose
--include-partial-messages`. `engines/claude_code/stream.rs` reads its stdout in two steps, both
sync and one line at a time, so the launch can check `system:init` before it passes the next line
on:

- **`LineFramer`** charges every byte to a 16 MiB budget [guess] before framing, ignored lines
  included, and yields complete lines of at most 1 MiB [guess], line feed excluded. A partial line
  past the bound fails at once. When more bytes arrive, newline search resumes at the first
  unsearched byte, even after compacting away earlier complete lines.
- **`StreamMapper::line`** maps one line to `Event` (a text delta), `Last` (a last text delta and how the
  question ended), `End` (the question's usage
  and how it ended), `Control` (a `control_response`, for the server wait before the seed), `Init`
  (the tools and MCP servers for the start check) or `Ignored`. Unknown types are counted and
  ignored.

| Line | Maps to |
|---|---|
| `stream_event` `content_block_delta` with `text_delta` | `TextDelta`; text comes only from here, so without `--include-partial-messages` an answer is empty. Text that opens a records envelope (`{"records"`, after an optional ```` ``` ```` or ```` ```json ```` fence) is never passed on: the same line yields the text before it and ends the question with `Claude(ClaudeCodeDrawAsText)` and no usage (`Last`, or `End` when nothing came before it). Only launches that offer tools check, so a tool-free job may quote records. While a delta's tail could still become an opener, at most `MAX_HELD_TEXT` (26 bytes) waits |
| `stream_event` `content_block_stop` | after a block that passed on or held text, the held tail of a text block that never opened an envelope, then `TextClosed`, as the Anthropic key's engine sends it. The coordinator turns the close into a paragraph break and speaks a spoken run's tail |
| `assistant`, `user`, `system:status`, `system:api_retry` | ignore repeated text. Keep a known top-level `assistant.error` only until the result or next message. After a pictured seed, a structured `user` image echo fails the stream without returning its payload |
| `stream_event` `message_start` | one native request; the first one's usage is kept for the prompt-cache decision. A 9th fails the question with `TurnCap` and marks the version's turn cap broken |
| `result` | `Usage { whole, first_request }`, then `Completed`, `Failed(TurnCap)` for `error_max_turns` (the cap working, not broken), or a provider failure with the closed assistant error if known; anything after it is ignored |
| EOF before a result | `Truncated` |

Content blocks are a series, one at a time: Anthropic's streaming docs give each block its own
`content_block_start`, deltas and `content_block_stop`, and Claude Code's documented Message flow
lists a block's stop before the next block's start. The mapper keeps one text block for that
reason, so a stop closes the block that is open, never another. A stream cut off mid-message can
miss a stop (Claude Code documents this for an open tool call), which loses nothing: the stream's
end still closes the question.

Claude Code retries a cut request itself (`system:api_retry`, up to 10 times in 2.1.306) and
streams only the attempt that finished, so a retry doesn't count as a second native request. No
line's content is ever logged, and every type here prints only kinds, lengths and counts in `Debug`.

The recordings in
`fixtures/claude-code/` are checked by a normal test: no decoded string may hold a drive, UNC or
`/`-rooted path, `Users\`, or a UUID other than the all-zero placeholder.

The [offline drawing timing gate](input.md#offline-drawing-timing) reuses the Responses
parser with a fixed in-memory HTTP/SSE transport. In an opted-in release build, the
Gate identity, draw mode, one-run budget, fixed replay model and fresh receipt are
required. The fixture can't fall back to the account engine.

## The Chat Completions wire

`connections/chat/` is OpenAI's Chat Completions, which llama.cpp's `llama-server`, Ollama and
LM Studio all speak, with no endpoint, socket or credential in it: `request.rs` builds a body and
`reader.rs` reads a stream. Only the [local transport](#the-local-chat-completions-transport)
carries it. Its types hold what the wire can say: tool calls and one picture as well as text. The
[local engine](#the-local-engine) sends text, stored rounds and its tool offer, runs the calls a
round makes, and sends the screen only to a server whose model takes pictures.

**The body.** `ChatBody::new` writes `model`, `messages`, `tools`, `max_tokens` and `stream: true`,
plus `reasoning_effort: "none"` [for Ollama](#the-local-servers-check), and is the only way a body is
made. A `Message` is one of four kinds:

| `Message` | On the wire |
|---|---|
| `System(text)` | `{"role":"system","content":…}` |
| `User { text, picture: None }` | `{"role":"user","content":"…"}`, a plain string, so a text-only body keeps the bytes it always had |
| `User { text, picture: Some(jpeg) }` | `"content":[{"type":"text","text":…},{"type":"image_url","image_url":{"url":"data:image/jpeg;base64,…"}}]` |
| `Assistant { text, calls }` | `{"role":"assistant","content":"…","tool_calls":[…]}`: `content` is always a string, empty when the round had no text, and `tool_calls` is left out when there are none. Each call is `{"id":…,"type":"function","function":{"name":…,"arguments":"<its JSON object as a string>"}}` |
| `Tool { call, output }` | `{"role":"tool","tool_call_id":…,"content":…}` |

Tools are `[{"type":"function","function":{"name","description","parameters"}}]`, left out when
there are none. `max_tokens` is `MAX_OUTPUT_TOKENS` (4,096, thinking included): the largest
recorded drawing took 1,128 output tokens and the longest recorded thinking before one 1,966, both
on cloud models, while one recorded Ollama round with no limit thought for 213 s. A round that
reaches it ends `length`, which keeps the text so far and says the answer was cut short. Nothing
else is sent: no `tool_choice` (Ollama doesn't take it), `parallel_tool_calls`, `stream_options` or
`temperature`.
`ChatBody::new` refuses, before anything connects:

- **Unpaired calls.** Each assistant message's calls are answered exactly once, in order, by the
  tool messages right after it; an id appears once in the body; no result stands alone. The body
  ends with a user or tool message, so it is never empty.
- **More than one picture, or a picture that isn't a sealed capture within `JPEG_CAP`** (2 MiB).
  The picture belongs to its user message by type, so it can't stand alone. Only a `data:` URL is
  written: no `http`, no `file://`, no `detail`. Its base64 goes straight from the capture into
  the body's one sized, zeroing buffer through `collect_str`, so the picture never sits in a
  string or a `serde_json::Value` of its own.
- **More than `MAX_REQUEST_BYTES`** (16 MiB) of JSON. A `const` assertion checks that a body at
  the context's bound with the largest picture still fits.

`ChatBody::pictured` says whether the body carries the picture, which the transport checks
against the lease.

**The stream.** `Reader::feed` reads the event stream over the shared bounded SSE framer and hands
out `Piece`s borrowed from the chunk that held them: `Text`, `CallStarted { index, id, name }` and
`CallArguments { index, delta }`. `Reader::finish` says how a complete stream ended, `Stop` or
`ToolCalls`. Each event is `[DONE]` or a chunk read with the duplicate-refusing JSON reader the
Anthropic route uses, holding exactly one choice at index 0 with a `delta` object.

- A `content` string is text, counted against `MAX_TEXT_BYTES` before it's handed out. A `role`
  must be `assistant`; a thinking model's reasoning (`reasoning_content` from `llama-server`,
  `reasoning` from Ollama) is checked and discarded; any other delta field must be null.
- `tool_calls` is null, `[]` or a list of objects, each with an integer `index`. The first entry
  for an index starts its call: it carries an `id` (1 to 64 ASCII bytes, `CallId`'s rule, and not
  one this stream already started) and a `function.name` of 1 to 64 bytes, and its `type` is
  `function` or absent. Indexes start in order, each new one equal to the calls so far, at most 64
  (`MAX_CALLS`). Later entries for a started index carry only `function.arguments`; their `id`,
  `type` and `name` are null or absent. A non-empty `arguments` string is a `CallArguments`
  piece, so a call that arrives whole in one delta is a start and one piece. Ids, names and
  arguments are counted together against `MAX_CALL_BYTES` (1 MiB a round, a guess) before they're
  handed out. Text and calls may interleave.
- The stream completes only on one finish that matches what it carried, `stop` with no call or
  `tool_calls` with at least one, then `[DONE]`, then the end of the body with no data event after
  it.

This matches the streamed examples OpenAI and LM Studio publish. LM Studio also describes a name
that arrives in pieces; a name on a later entry is `Protocol` here until a recording shows a
server sends one. The recordings show both servers fit this reader with no per-server flag.
`llama-server` sends the id, type, name and first argument piece (`{`, not empty) in the call's
first delta, then argument pieces alone, then `tool_calls` in an empty delta. Ollama sends the
whole call in one delta beside `content: ""`. Both reason first, which the reader takes and drops. These fail as `Broken`, and a failure
stays failed:

| What arrives | `Broken` |
|---|---|
| `finish_reason: "length"` as the stream's first finish, with or without a call | `Incomplete` |
| an `error` chunk | `Provider`, with none of its text |
| `stop` with a call, `tool_calls` with none, any other finish reason, a second finish (`length` included) | `Protocol` |
| a call entry with no id, an empty, over-long, non-ASCII or repeated id, no name or an over-long one, an id, type or name on a later entry, an index out of order, a 65th call, a mistyped `index` or `arguments`, a `type` other than `function`, any other non-null member, a legacy `function_call` | `Protocol` |
| a role other than `assistant`, any other non-null delta field, empty or extra choices, text or a call after the finish, `[DONE]` before it, data after `[DONE]` (an unfinished event at the body's end included; a comment isn't data), bad JSON, a cap | `Protocol` |
| a piece the consumer refuses | `Protocol`, at that piece: nothing after it is read |
| the body ending before `[DONE]`, anywhere inside a call or after it | `Truncated` |

The transport maps each to the `Failure` of the same name, and a refused body to `Request`.
Pieces handed out before a failure stay handed out and never count as a completed answer.

**Privacy.** The wire logs nothing. `Message`, `Call`, `ChatBody`, `Piece` and the reader print
only kinds, lengths and counts in `Debug`, and `Broken` carries no stream text. The body's bytes,
the picture's included, are zeroed when it drops; response bytes pass through the shared
`ModelConn` and framer buffers, which aren't.

**Fixtures.** `fixtures/local/synthetic-*.sse` are written by hand, not recorded: a text stream in
the shape `llama-server` documents, a call split across deltas in the shape LM Studio documents,
and the same call whole in one delta. Recordings from `llama-server` b12774 and an isolated
Ollama 0.40.19 instance sit beside them: a text answer from each, and from one model with tools
and vision, a streamed `draw` call, the answer after its result, and the answer to a pictured
request. None sends `usage`. Their README says how they were recorded and what was redacted. The
local engine replays each recorded call to one ready `draw` and its stored item, and each
recorded answer to its text alone (`engines::local::tests::each_recorded_*`).
The reader replays each whole and split byte by byte, and every prefix of the split call ends
`Truncated`.

**Measuring the reader.** Stream parsing is a hot path, so a change to the reader carries a
before-and-after on the reference machine. The workload is the ignored test
`connections::chat::reader::tests::replaying_the_recorded_streams`: each recording fed whole
through a fresh reader 20,000 times, printing nanoseconds per stream. Its `#[ignore]` names the
optimized command.

## The local tiers

Kumochi suggests three chat models for this computer. `fitting` in
`crates/protocol/src/local_tier.rs` is the one place that decides which of them to offer: every tier
up to the heaviest its memory holds, and none above. The heaviest that fits is the default. The brain
reads the memory (`platform::installed_memory`) with each model list Settings asks for and sends it
along, for the shell to call `fitting` with. Settings › Models shows them
([settings](settings.md#the-model-server-on-this-computer)).

| Tier | Model | Offered from, graphics card | Offered from, unified memory |
|---|---|---|---|
| Light | LFM3-VL-2B `Q4_K_M`, on the processor | always | always |
| Balanced | Gemma 4 12B `Q4_K_M` | 10,025 MiB | 24 GiB |
| Strong | Inkling 2 Mini `UD-Q2_K_XL` | 15,637 MiB | 32 GiB |

- **The card sizes** are what each model used at a 32K context on the reference machine (8,468 and
  14,080 MiB) plus the 1,557 MiB its desktop used [measured]. That machine has a 24 GiB card: neither
  model has run on a smaller one.
- **The unified sizes** are guesses. No tier has run on a Mac.
- **A server's model is one of the three by its exact name** (`LocalTier::named`), in any case: the
  measured file's, its Hugging Face name, an explicit tag below or a short name
  (`gemma4:12b`, `lfm3-vl:2b`). That's the whole name, not the shortened one that's shown. A tier
  doesn't check the file. Ollama's own `inkling-2-mini` is a larger build, so it isn't Strong.
- **Installed memory counts, not free memory**, so the offer doesn't change while another app uses
  some. With several cards the largest counts, never their sum. Memory that can't be read offers
  Light alone. Windows gives each card's dedicated memory through DXGI, and Apple silicon its one
  memory as `hw.memsize`. An Intel Mac's isn't read.

### Downloads through Ollama

`catalog::pull` only talks to `127.0.0.1:11434`. It needs both lists described below, the exact
`Ollama is running` greeting at `/` and a release at `/api/version`. These identify an API, not
a program. With an empty library [0.40.13](https://github.com/ollama/ollama/blob/v0.40.13/openai/openai.go#L509)
can return `{"object":"list","data":null}`. Accept that for discovery only with an empty
`/api/tags` list. The minimum for downloads, 0.40.13, is the higher of the two published `requires`
values, not a tested minimum. The [pull API](https://docs.ollama.com/api/pull) takes a name, not
a manifest digest. Only these two names can be requested:

| Tag | Requires | Config and layers (bytes) | Manifest SHA-256 |
|---|---|---:|---|
| `lfm3-vl:2b-q4_K_M` | 0.40.13 | 1,478,634,721 | `00ca45bf65a5c626104a906ec9b5f4cd2f576387dbcdefdb150e88d0b3bd7b2e` |
| `gemma4:12b-it-q4_K_M` | 0.30.9 | 8,021,618,941 | `6114515d63c17436a7c0417d82820ac65ad643e2806c5a3c89cb62846436ed0b` |

The sizes and digests come from registry metadata. A changed or unknown digest says untried;
it never prevents a local pick. The ordinary remote check and `:local` rule still apply.
On a press, the brain checks fit, identity and absence again before `POST /api/pull` with
`stream: true`. It never contacts the registry itself. Each NDJSON line has the catalog byte
bound. Unlike a Chat response, the progress stream has no total byte cap: Ollama reports on a
timer, even during a slow transfer. For each layer count only increases in `completed`; the
denominator is the catalog size.
Coalesce updates, require final `success` and clean HTTP completion, then ask for the list again.
Tests use a synthetic stream, not a recording.

Closing Settings leaves the job in the brain. Cancel, loss of the connection, shutdown, an idle
read or the whole-job deadline ends the request. The idle limit stops applying when Ollama
begins verifying the file, which can take minutes without progress. Ollama owns partial files and
other clients may share a transfer. Retry starts the same checks again. Error wording is best
effort; neither server errors nor paths are sent to the shell.

### Which local models draw

A local model is offered drawing only once it has passed the drawing test, because one that hasn't can
leave out what it was asked for, or change a picture nobody asked it to. `DRAWS` in
`crates/protocol/src/local_tier.rs` lists `gemma4:12b` and `gemma4:12b-it-q4_K_M`. The explicit
tag's whole manifest matches the scored Windows GGUF below. The short name is kept for existing
setups; on Apple silicon it can instead select an untested MLX file (`c7597fc90b86…`).

- **The name is matched exactly**, letter case included, against the id the server lists. Another tag
  or file of the same model isn't on the list, even one the table above counts as the same tier.
  Known limit: only the name is checked, so a different model given that name would draw too.
- **Any other local model gets no drawing tool.** Its request says so (`prompts/no-drawing.md`), so that
  when it's asked to draw it says it can't here. A call it makes up anyway draws nothing.
- **Drawings already in a chat stay**, whichever model answers next.

To get a name on the list, run the test through Kumochi on the server and tag people would use, with
made-up requests and only the first answer to each counted. It passes with:

| Requests | Needed | `gemma4:12b`, Ollama v0.40.25, 4,096-token context |
|---|---|---|
| 24 that ask for a new drawing | 20 drawn right | 23 |
| 10 that must not draw | none draws | none did |
| 6 that ask to change an earlier drawing | all 6 left as they were | 6 |

- **The requests** are new for each run, and neither the model nor whoever runs it has seen them before.
  Each is sent once, with no second try. The rounds an answer normally goes on to are part of it.
- **A drawing is right** when what was painted, not only what was called, holds the boxes, arrows and
  shapes asked for, stage by stage in order.
- **"None draws"** counts every call to `draw`, refused ones too.
- **An earlier drawing is left as it was** when it's still the same drawing, still shows and holds what
  it did.
- **Drawing code in the visible reply is a miss**, whichever request it answers.
- **What wasn't recorded isn't a pass.** Each answer needs its calls, its painted drawing and the saved
  chat to agree.

Then add the name to `DRAWS` and its result here, in one pull request that also says which model file,
server version and settings were used.

## The local Chat Completions transport

`connections/local/` sends one streamed request of the [Chat Completions
wire](#the-chat-completions-wire) to a model server on this machine. `LOCAL_CHAT` in
`protocol::constants` switches it: `LoopbackEndpoint::configured`, the only way a saved address
becomes an endpoint, refuses every one while it's `false`. Only the
[local engine](#the-local-engine) uses it.

```mermaid
flowchart LR
    T["LoopbackAddress"] -->|"configured: refused while LOCAL_CHAT is off"| E["LoopbackEndpoint"]
    E --> S["stream(endpoint, body, ask, budget, sink)"]
    B["chat::ChatBody"] --> S
    S -->|"pictured body: lease must carry the picture"| C["TCP to 127.0.0.1 or ::1, peer checked"]
    C --> M["ModelConn: lease-admitted upload, bounded head and body"]
    M --> R["chat::Reader over the shared SSE framer"]
    R -->|"pieces"| K["Sink"]
```

**Where it can connect.** `LoopbackEndpoint` holds a `LoopbackAddress` (`protocol`), which holds
which loopback address (`127.0.0.1` or `::1`) and a nonzero port, so neither can represent any other
destination, on the wire either. Its parser accepts only
the exact text `127.0.0.1:<port>` or `[::1]:<port>`, the port in plain decimal from 1 to 65535:
no host names (`localhost` included), other IPv4 or IPv6 spellings, mapped addresses, zones,
schemes, user info, paths or queries. The connection goes to that socket address directly, with
no name lookup, proxy or system configuration, and its peer address is checked before any byte is
written. There's no connection pool: each request says `Connection: close`.

**What it sends.** `POST /v1/chat/completions` with `Host` set from the endpoint itself,
`Content-Type: application/json`, `Accept: text/event-stream`, `Accept-Encoding: identity`,
`Connection: close` and the length. There's no `Authorization` header, cookie or credential of
any kind, and the module never touches the vault. The body is a wire `ChatBody`. A pictured body
goes only under a lease that carries the coordinator's picture grant: under any other, the round
ends as `Request` once the grant arrives, before it spends its budget or connects, and every write
of a pictured body is still admitted by that grant.

**What completes.** The [wire's reader](#the-chat-completions-wire) hands each piece to the sink
and decides how the stream ends; its failures keep their names here. The transport adds the HTTP
outcomes, and a failure stays failed:

| What arrives | `Failure` |
|---|---|
| anything the reader refuses | `Protocol`, `Provider`, `Incomplete` or `Truncated`, as the wire says |
| the body ending before its own framing | `Truncated` |
| 401 or 403 | `AuthRequired`: a local connection never authenticates |
| another 4xx or 5xx | `Refused { status }`; its body is never waited for or parsed |
| a redirect or another non-200 head, or a body that isn't an event stream | `Protocol`; no redirect is followed |

Pieces handed out before a failure stay handed out and never count as a completed answer. A
refusal head is classified by the shared head parser first, so one with no length, chunking or
`Connection: close` is `Protocol`, not its status. Every recorded refusal is framed: tools sent
to `llama-server` without its template engine, and a picture sent to either server for a model
without a projector, each answer 500 with `Content-Length` and `Connection: close`, and read as
`Refused { status: 500 }`. Ollama refuses no tools: it served them to a model with its template
replaced, so there is no such head to record.

**Waits and stopping.** A server that hasn't loaded its model does that before it answers, and
Ollama sends no head until the first token: one recorded cold load took 137 s. So a round has two
absolute deadlines, one after the other. `FIRST_OUTPUT` (300 s) starts before the grant is asked for
and covers the grant (it's checked first on every poll, and again before the budget is spent),
connecting (at most `CONNECT_DEADLINE`, 3 s), the upload, the head and the wait for the stream's
model's first output: reasoning, text, the start of a call, or the finish. A role, an empty delta or
a comment, which a server may send while its model still loads, isn't output, and no idle wait
applies until some arrives. `ROUND_DEADLINE` (120 s, a guess) then covers the rest of
the body and every wait on the sink, so trickled bytes can't stretch it. The run's own wall clock
follows: binding a local route arms it with `FIRST_OUTPUT` on top, and the round's `Began` event
starts the usual one, once for the run. The person sees Thinking the whole time, and Stop works.
Ten seconds (`SLOW`) after the run's first question to the server, the one that may load the model or
the turn itself, `LocalSlow` tells the shell once if no word or call has come. Reasoning is no word.
A run that fell back counts from its first question to the local server, and a cloud run has no such wait.

No write of the request is admitted after the send cutoff (the tuning's send wait, or
`FIRST_OUTPUT`'s end if that's sooner), so a socket that turns writable late can't send more; that
ends as `Transport`, or as `Deadline` when `FIRST_OUTPUT` is the cutoff. A connection that completes
as its 3 s cap passes is refused too. The model tuning's send and backpressure waits apply
throughout, and its idle wait from the first output on; a read that fails doesn't wait for the sink
to take its text first. A refused grant or a spent budget
connects to nothing. Esc, Stop and delete drop the round's future, which closes the connection.
A lease still held then (the request not yet flushed) settles after the close and is told when a
write may have gone; a flushed request's lease has already settled. Nothing is retried or sent
again.

**Privacy.** The module logs nothing, and `Failure` holds at most a status. The request bytes,
head included, are zeroed when they drop. Transport tests use real sockets on `127.0.0.1:0` only.

## The local engine

`engines/local.rs` answers a local run, in a task or Kumo's chat, over the transport above. No run
reaches it with no server saved or while `LOCAL_CHAT` is off: the dispatcher answers the local kind
with a refusal, and the store refuses every local turn that arrived with no server
(see [store](store.md)).

```mermaid
flowchart LR
    P["page reader: choice is local"] --> L["build_local: the turns this server may read, drawings, draw offered"]
    L --> A["admission: the screen only if the server takes pictures, no inline summary"]
    A --> G["LocalEngine: pinned model, engines::chat::encode"]
    G --> S["stream"]
    S --> M["engines::chat::Mapper: pieces to turn events"]
    M --> D["pending events, then the outcome"]
```

**What it sends.** Right after a build resolves the run's choice, a local one takes
`context::local::build_local` instead of the usual build, so it reads no local time or summary.
On a run's first build admission doesn't know the route yet, so the key results it gathered are
dropped unsent; once the run is bound to a local route, its rebuilds gather none. The read runs under the reader's scope: its queries stop when it's cancelled or past its
deadline, and grouping the history into runs checks the same scope every 256 items and at its end. It accepts Kumo's
own chat and any live task, whatever their choice is by then, when the run's turn was stored for the
server it arrived under (`NoTurn` otherwise). It reads the runs stored for that server, and the messages of
cloud ones ([who a run is for](store.md#who-a-run-is-for)). In the server's own runs a repair note, a
history call or result, a recall, or a stored round from another kind or server fails the build as
`LocalContent`. A stored round's history result reads
back as its own `Body::Quoted`, so the refusal sees it before it becomes ordinary output; a
cloud build replays it as its references' JSON, as before. Each run then goes through the shared
render, so a run whose own rounds pair up replays them natively (`Replay::Calls`, as the key's
do) and any other run replays as its text. An older run that ends without the model's words, stopped or
failed before any or after its last result, gets one assistant line, `[No final reply was recorded.]`:
some models' templates, Ministral's among them, refuse a user's message anywhere but after the
assistant's words. The line is in the request alone, counted in its size, never stored and never in
a cloud request. The current run's turn ends with the usual `Drawings
on screen` line: the thread's drawings this server may read, with a screen scene listed only when the run's own route
and model are its picture's recipient and may be sent the screen now. The request is the app's
instructions, those runs, and at most `draw` as the offer, for a model that may draw, keeping the newest whole runs that fit
(below); nothing summarizes for a local model. Its only source is the thread.
Kumo's chat gets a role of its own (`prompts/kumo-local.md`), which says it can't reach the tasks.

**What fits.** `context::window::Window` shares the server's context size between the request and
its answer. Every round of a run uses one size: the list's, frozen on the turn as it arrives
(`LocalArrival`), or the answer to the run's own question
([the context size](#the-local-servers-check)):

| Context | Answer (`max_tokens`) | Request, at 3 bytes a token | Drawing, if the model may |
| --- | --- | --- | --- |
| Not reported, taken as 4,096 | 1,024 | 9,216 bytes | Compact |
| 16,384 | 4,096 | 36,864 bytes | Compact |
| 32,768 | 4,096 | 86,016 bytes | Compact |

- The answer gets a quarter, up to `MAX_OUTPUT_TOKENS`. Three bytes a token is on the low
  side, since a server either refuses an overlong request or cuts it without saying so:
  `qwen2.5` on `llama-server` measured 3.5 with compact drawing and 3.05 with the full `draw`.
- `window::drawing` offers [a model that may draw](#which-local-models-draw) the compact `draw` at
  every size if it fits in half the request, and nothing otherwise. The full `draw` is never offered: a request holding it is about 44 KB, and a
  computer with no GPU took three minutes to answer "say hello" to one. Without a tool, the request
  says nothing of drawings on screen, and `prompts/no-drawing.md` tells the model to say it can't
  draw here.
- An answer may have four rounds with a refused compact drawing: the first and three retries. The next
  request offers no tool, and `prompts/drawing-refused.md` tells the model to answer in words and say
  what wasn't drawn. The tool goes sooner once the answer's own turn and refusals no longer fit beside
  it. The reply's share of the context is set aside either way. Cloud drawing keeps its one repair round.
- Older whole runs go first. The first request that leaves one out stores an `older_left_out` line
  ([store.md](store.md)), which the chat shows once until the thread's model changes. A run whose
  turn came before such a change stores none after it. The read of the history stops at a run
  boundary past the request's size and says when it did, since what it counted can be more than what
  the request would carry.
- A turn that had a screen, or a reason for none, keeps 192 bytes free (`SCREEN_LINE`) for the line
  that says why no picture is there, which is added once the request is filled.
- Each picture a run carries keeps 768 tokens (`PICTURE_TOKENS`, what Ollama takes one to use [guess]) out
  of the request. One picture only pushes out older turns: a message that doesn't fit beside it is built as if
  it had none, so the longest can still overflow the server's context. Two or more must fit, and take the
  drawing tool once it's over half of what they leave.
- A message that doesn't fit alone fails the run as `LocalTooLong` with nothing sent. A later round
  that no longer fits, because of the run's own calls, ends as `LocalIncomplete`.

**What it draws.** The compact offer creates diagrams and shapes, and can add boxes and arrows
only to a diagram started in the same answer. It cannot replace or remove anything. Compact calls
go through the draw validator after the native round finishes
and return their results to the model. A run moved to a local model builds a fresh request with that
server's context size and offers no cloud tools. A scene a local run drew in is `Author::Local` with
the server's tag: only that server's runs get it on their `Drawings on screen` line, whoever draws
in it later. Its steps are stored `protected`, so after a restart no model does.

The other tools either quote a local task as unavailable or leave the machine, so none is
offered.

**The screen.** A local run carries the user's screen only on the same terms as every route: the
hold's or typed turn's picture is frozen with one recipient, the run's own route (the server's
tag) and model, and admission adds it only while that route takes pictures for that model
(`Coordinator::pictured`). The local route takes them only while both are true:

- its row in `PictureRoutes` is on (`LOCAL_PICTURES`);
- the server's `Ready.images` includes that model: consent for this address and id, and
  [confirmed support](#the-local-servers-check). Neither alone admits a screenshot.

The hold gate offers a local hold the screen on the same two facts, and the store keeps a local
task's turn with its screen only when the coordinator says the screen was taken for the server
the turn arrived under, which takes pictures (the same `Coordinator::pictured`, and the screen's
route is that server's); any other picture refuses the turn as `ScreenUnavailable` with nothing
written. A screen that went as not included is kept with its turn, which goes on with its line.
A picture that may no longer go, such as one whose server stopped taking pictures before
admission, goes as not included with its fixed line, as on every route. The request then holds the picture after the newest user message, its screen lines
after it, and the lease carries the coordinator's picture grant, without which the transport
connects to nothing. A pictured local round's calls and results are stored as the task's own
rows and replay only to that server. A valid compact `draw` call keeps its original arguments;
an invalid compact call's argument object is emptied so it cannot keep screen coordinates from
a refused full envelope.

**What it refuses.** Admission fails an oversized local run rather than compacting. No title
or summary job starts on a local route, and the store-side job and compaction reads refuse one
too. The engine sends only when the request's choice is the local kind and the engine's own
model; it never changes endpoint or model. `engines::chat::encode` takes the instructions as
`system`, each user or assistant message as itself, each stored call (`Call::stored`, exactly
what `Call::written` wrote) joined to the assistant text before it, each result as a `tool`
message, and a picture and each developer line (the screen's) joined to the user message they
follow, the line as `Kumochi note:` and its text after a blank line, as the Messages route labels
it. A history call, a screen draw, a native item that isn't a stored chat call, a picture or
developer line with no user message before it, or a body `ChatBody::new` refuses fails the round
as `Request` before the gate is asked.

**What it runs.** `engines::chat::Mapper` turns the reader's pieces into turn events: text as
`TextDelta`, a call's start as `ToolCallStarted` with `ToolName::from_wire`'s name, and each
argument piece as `ToolArgsDelta`. Dispatch answers a call the request didn't offer with an
error and runs nothing: `NotHere` for a registered tool, `Unknown` for any other name. A call
whose id the request already sent back breaks the round as `Protocol`, so a server that reuses
ids can't confuse the call ledger. Only a stream that ends on `tool_calls` readies its calls:
each one's arguments must read as one JSON object, with no member repeated, at most 96 deep and
its stored item within `Opaque::MAX`, and then each goes out in index order as `ToolCallReady`
and `OutputItem` (its `Call::written` entry). One bad call fails the round as `Protocol` with
none of its calls ready.

That rule covers execution, not drawing. An offered `draw` takes the shared provider-draw path
as it does on the Anthropic key route: each closed step in its argument pieces is checked, shown
and stored as it arrives, before the round ends. A round that fails after a call started, by
`length`, an `error` chunk, truncation, a bad call, the deadline or retirement, readies no call,
so no call is dispatched and no round is stored; the steps it already drew stay, and the scene
ends incomplete, exactly as a failed key round leaves them. The coordinator's tool loop, offer
checks, consent and dispatch are the same as on every route, and `store_round` stores a local
round's calls and results, which the store takes only as its calls answered once each in order.

**Bound to one server.** The runtime holds at most one local server (`runtime/local.rs`): its
endpoint, model and a fence, and the tag worked out from the first two (see [Two
names](#the-local-servers-check)). The tag is the local route's `ConnectionTag`, so a local run is
pinned to it at arrival like any route, and a new endpoint or model is a new server under another
tag. Replacing or removing the server revokes the old fence first, then reports the
new availability: `Coordinator::available` ends a run bound to the old tag with
`ErrorKey::LocalMoved`, since a run never moves to another server, a grant under it is
refused, and a model the server no longer offers takes no send even under the same tag. The
dispatcher builds a `LocalEngine` only for the server that matches the identity frozen at the
run's arrival - tag, endpoint and model - so an engine built after a replacement never carries an
old task to the new endpoint, even under the same tag. Inside the
round, the connect, every read and write poll and the whole round run inside the fence: once it's
revoked nothing more is connected, written or read, the connection closes, and the round ends as
`Retired` with its pending events dropped. A write polled before the revocation counts as written;
none starts after it. Each stored turn names its server durably (see [store](store.md)).

**How it ends.** Events go to the round's channel only once there's room for each, so the pump
sets the pace. Each read's wait ends at the earlier of its own cutoff and the round's deadline,
and the sink checks that cutoff before it hands an event on, so room that opens as it passes takes
nothing; events parsed after the deadline are cut with it. Events a failing read left, then the outcome, go out within one backpressure wait,
checked against its deadline before each goes out; events whose wait for room was cut, by their
own cutoff (`Backpressure`) or the round's deadline (`Deadline`), never get a second. A round whose outcome can't be told in that time is
reported by its pump as truncated, which a local route shows as unfinished. A `Rebuild` was never written, so it ends as
`ReceiptOrdered`. Every other failure maps to fixed copy, and none offers a Retry, a sign-in or
a cloud recovery:

| `Failure` | Error |
|---|---|
| `Dormant` | `LocalOff` |
| `Retired` | `LocalMoved` |
| `Request` | `RequestRefused` |
| `Spent` | `LiveBudgetSpent` |
| `AuthRequired`, `Refused`, `Provider` | `LocalRefused` |
| `Incomplete` | `LocalIncomplete` |
| `Protocol` | `LocalUnreadable` |
| `Unreachable` | `LocalNotAnswering` |
| `OldOllama` | `LocalOllamaOld` |
| `Transport`, `Withheld`, `Truncated`, `Backpressure`, `Deadline` | `LocalUnfinished` |

`Unreachable` means nothing accepted the connection within its 3 s cap, so nothing was sent: the
server isn't running, and its copy says to start it. A connection that opens and then fails is
`Transport`.

## The local server's check

A local server is Ready only after a check (`connections/local/catalog.rs`,
`runtime/local.rs`). `Brain::check_local_server` takes the server its settings saved (an
endpoint, a model, and whether the user said yes to sending it pictures) or `None` to remove it.
As the brain starts, `Brain::check_saved_server` starts one for the server in
[`local_server`](settings.md#config-keys), before it serves shell requests. While
`LOCAL_CHAT` is off `LoopbackEndpoint::configured` refuses its address, so the route reads
`LocalOff` and nothing is contacted. Saving, changing or removing the server in
[settings](settings.md#config-keys) starts a check at once, and `CheckLocalServer` starts another for
a server that wasn't running. So does a turn to one that isn't Ready, and so does a hold refused for that; nothing else checks again.

The shell follows it in `ControlToShell::LocalServer`: the saved address, model id and pictures
answer, and `Checking`, `Ready { pictures }` or `Unavailable` with the reason. It's sent on connect
when a server is saved, before the accounts' states so the shell never takes it that no model can
answer, and whenever a check starts or ends, and is `None` once the server is removed.
`Ready.pictures` tells Settings what the server confirmed, independent of the saved yes.

After it goes the saved model as the local route's [`Models`](ipc.md#account) list, when that list
changed: its slug and shown name whether or not the server answers, so the chip keeps its name
while the server is checked or not running, and its image answer once a check makes it Ready. The
list is empty once the server is removed, and isn't sent while `LOCAL_CHAT` is off. It goes to the
shell alone.

**Two names.** The server's own id for its model is a `LocalModelId`, kept exactly as the server
lists it: 1 to 1,024 bytes on one line, not all spaces, with no control characters. `llama-server`
lists a model it was given no alias for by its file path, which can hold the user's name, so the
id stays in the settings file, the check, the request's `model` and the store's `local_tags`, and
prints only its length. Everything else names the server by what `connections::local::named` works
out from the SHA-256 of its exact address and id: a `ModelSlug` (`local-` and the first 24 bytes in
hex) for choices, pages, the model list and picture recipients, and the route's eight-byte tag. No
message or stored choice changes shape, and neither name is ever saved with the server. The same
address and id have the same name after a restart or a removal, and any other pair has another. So a
choice made for one server never reaches the one that replaced it, not even before its task's first
turn: the choice then names a model that isn't there, and the turn is refused as `LocalModelGone`
with nothing kept. The model list shows the id itself, or only the file's name when it's a path:
rooted, relative (`./`, `../`), on a drive, with a backslash, or ending in `.gguf`. An Ollama name
keeps its registry and namespace.

```mermaid
sequenceDiagram
    participant S as Start-up or settings
    participant B as Brain
    participant P as Probe task
    participant L as Local server
    S->>B: check_local_server(endpoint, model)
    B->>B: end the previous check; retire another server; report Finding
    B->>P: spawn under the check's own fence
    P->>L: GET /v1/models (loopback, no credential)
    L-->>P: { "data": [ { "id": … } ] }
    P-->>B: LocalChecked { generation, listed, size if the list gives one }
    B->>B: listed: Ready under the tag, the check's fence now the server's
```

- **The probe.** One `GET /v1/models` with `Accept: application/json`, `Accept-Encoding: identity`
  and `Connection: close`, and no credential, body or lease. Its connect poll runs inside the
  check's fence, its I/O goes through `Fenced`, and the whole probe runs in `while_open`, so a
  revoked fence ends it as `Retired` with the connection closed. One absolute 5 s deadline
  covers the connect, the write, the head and the body. It's polled first, each write is admitted
  only before it, and it's checked again after the parse, before a parse failure counts.
- **What it reads.** Only a 200 head is read: 401 or 403 is `AuthRequired`, other 4xx and 5xx
  are `Refused`, and any other status, or a head without framing, is `Protocol`. The body may
  reach 1 MiB and not one byte more. A body that ends before its declared length is `Truncated`.
  Serde reads only `data[].id`, `data[].architecture.input_modalities` and `data[].meta.n_ctx`,
  from objects (a positional array, or a repeated `data` or `id`, is `Protocol`), and counts
  every entry against 1,024 as it reads, before any is skipped or repeated. `architecture` and
  `input_modalities` may be absent or null; when given, the modalities are a list of strings,
  and the model reads text alone unless one is exactly `image`. An `architecture` in any other
  shape (a repeated `architecture` or `input_modalities`, a non-object, modalities that aren't a
  list of strings) can only narrow: its own model reads text alone, and no other model's answer
  changes, so one odd `architecture` never retires the server. Nothing of them is kept but that
  answer. An empty id or one over 1,024 bytes is skipped. A repeated id lists the model once, as
  text alone when any of its entries says so. `meta.n_ctx` is the context one slot of
  `llama-server` gives a request (below); a `meta` in any other shape gives none, and the
  smallest counts when several are given. A missing `data`, a missing or non-string id, nesting
  deeper than 128 levels or malformed JSON is `Protocol`. The model counts as listed only by its
  exact id, so Ollama's `local-model:latest` doesn't list `local-model`.
  The task returns `Listed::No`, `TextOnly`, `Unknown` or `Yes`. Server ids
  reach an event only in the list Settings asks for (below), and never a log or an error.
  `llama-server` lists `["text","image","video"]` with the model's projector loaded, which reads as `Yes`, and `["text"]` without it, which
  reads as text alone. Ollama's list says nothing either way. For the saved model only, check
  `/api/tags` for an exact local name, then require `vision` in `/api/show`'s `capabilities`
  for `<id>:local`. A missing or failed confirmation leaves text available, not pictures.
- **An Ollama too old to answer.** Every request to Ollama uses a name that Ollama before v0.18.0 refuses
  (below), so an older one would list its model and then fail each turn. The check therefore reads
  `GET /api/version` in what's left of its 5 s, and a version under `OLDEST_OLLAMA`
  (`protocol::constants`) ends it as `LocalOllamaOld`, never Ready. The sentence names that same version.
  - Only a listed model whose entry gives no context size leads to the question. `llama-server` gives
    one, so it isn't asked.
  - Some other servers answer Ollama's paths with an old version of their own, as KoboldCpp does with
    `0.7.0`, and Applerum greets with `Ollama is running` too. So an old version counts only when `GET /`
    gives that greeting and `POST /api/show` then answers the name a run would use, `<id>:local`, with
    500. That's what Ollama from 0.5.4 to 0.17.7 says of a name it can't read (0.17.7 seen, the others
    from its source).
  - Any other answer isn't counted: a 404 only says the name is unknown, and a 429 or 503 says nothing
    of it. By its source an Ollama as old as 0.5.0 answers 404, so it still shows Ready and then fails
    each turn.
  - Accepted limit: another server with an old version and the same greeting that answers 500 there for
    a reason of its own is called an old Ollama too, until a check it answers otherwise.
  - Anything but three numbers, a development build's `0.0.0`, and a server that refuses the path or
    doesn't answer it all count as new enough.
- **The list Settings picks from.** `SettingsOp::ListLocalModels(address)` reads `/v1/models` and then
  `/api/tags` for the address in Settings, saved or not, both within one 5 s deadline
  (`catalog::offers`). It saves nothing and leaves the saved server and its check alone. It's refused
  as `LocalOff` while `LOCAL_CHAT` is off. A newer request closes the one before it, and only the last
  is answered to the connection that asked. At Ollama's default address the same deadline includes
  the extra identity checks above. A match gets `OllamaReply::List`, otherwise `ControlToShell::LocalModels`.
  - Each row has the server's exact id, the name to show for it, whether the list says it reads text
    alone, whether it runs on Ollama's servers, and which suggested model it is
    ([The local tiers](#the-local-tiers)). An id or a name prints only its length.
  - A model runs on Ollama's servers when any `/api/tags` entry of its exact name has a `remote_host`
    or `remote_model`, or when its tag is `cloud` or ends in `-cloud`. The tag counts only on a server
    that answers `/api/tags`; one that refuses it with a 4xx, or whose answer isn't that list, marks
    no model. This is what was true when it was read, and each run still asks again.
  - At most 64 rows are sent, and fewer when long ids would fill the control pipe's 64 KiB frame. When
    some are left out, `more` says so and the saved model comes first, then the two download names
    at Ollama's default address, then the suggested ones from the strongest down.
- **Before each run.** A run's first build finds its server unasked (`Unbuilt::Unsized`) and builds
  nothing. The coordinator, once it has accepted that build, has the runtime ask
  (`Effect::SizeLocal`), and the answer (`LocalSized`) builds the run's request. Nothing keeps it past
  the run, so no run goes by what an earlier one was told.
  - **Where the model runs.** Ollama passes some models on to its own servers, under any name, and
    `/v1/models` doesn't say which. So each run first reads
    [`GET /api/tags`](https://docs.ollama.com/api/tags): a model with a `remote_host` or `remote_model`
    fails the run as `LocalRemote`. So does one Ollama passes on by name alone, whose tag is `cloud` or
    ends in `-cloud`. It's read even for a model `/api/ps` lists, which can still be a loaded model
    whose name was since given to a remote one, and for a server whose list gave a size, since another
    server may have taken its port.
  - A server that answers either `/api/tags` or `/api/ps` is taken for Ollama. There, a model that
    `/api/tags` doesn't list fails the run as `LocalModelGone`, and a `/api/tags` that can't be read as
    `LocalUnreadable`. A server that knows neither path, such as `llama-server`, goes on.
  - **Every request stays on this computer.** Ollama looks a model up again for each request, so a name
    can come to stand for a remote model after the check, even between two rounds of a run. So each
    request to Ollama, the load and every round, asks for the model with `:local` after its name, as in
    `qwen3:8b:local`. Ollama refuses that with a 404 once the model is remote, before it passes anything
    on, and the run fails as `LocalRefused`. Nothing is tried again by the plain name. Read in Ollama's
    `internal/modelref/modelref.go` and `server/routes.go` at v0.18.0, v0.40.19 and 8a71c43:
    `/api/chat` and `/v1/chat/completions` share the one handler that does this. It came with v0.18.0
    (March 2026). Older versions refuse any such name as invalid with a 400 before they look a model up,
    so local chat needs v0.18.0 or later. `Served::name` carries the name through the run. Any other
    server is asked by the model's own id.
  - **Before a pictured run**, check support again, under the same fence and within 5 s of the
    remaining deadline. Reuse Ollama's `/api/show` below; on other servers reread `/v1/models`
    once. Check once per message, not again for each tool round.
    If it fails or no longer confirms, `local_sized` drops the screenshot before building
    the request, tells the hold and history `ModelCantSee` and sends the words. Stop offering
    screenshots until another check confirms support. A chosen file isn't silently dropped.
  - **A model that can answer without thinking first is told to.** Ollama lets a model think unless
    told not to, and a round's thinking counts against its answer. On `llama-server` with a 4,096-token
    context, Gemma 4 12B ended 14 of 50 made-up drawing requests with its 1,024 tokens spent and
    nothing said. Told not to think, it ended none that way, and got 46 of the 50 right against 35.
    Telling it only after a drawing's result didn't help.
    - Each run's last question is `POST /api/show`, whose `thinking.values` lists what the model takes.
      When `false` is among them, every round of the run says `"reasoning_effort":"none"`
      (`Served::thinking`), in ordinary chat as much as before or after a drawing.
    - Otherwise nothing is said, and the model does as it would. `lfm2.5-thinking:1.2b` can't stop:
      told to on v0.18.0, v0.20.3, v0.34.2 and v0.34.3, it answered with its thoughts in the text. An
      answer to the question that is refused or can't be read counts as nothing said.
    - Known limit: Ollama gives `thinking` from v0.34.3 on. On an older one Gemma still thinks first,
      and so draws less well.
    - Known limit: no other server is told, since one may refuse a field it doesn't know. `llama-server`
      b12774 does take it.
    - What it costs an ordinary answer: on 20 made-up questions, once each on v0.40.25, Ollama's own
      `gemma4:12b` got 18 right told not to think and 19 left alone, at a median of 1.4 s and 4.3 s.
  - **The context size** is the one the server's list gave at its last check. Ollama's list has none, so
    it's the loaded model's `context_length` in [`GET /api/ps`](https://docs.ollama.com/api/ps).
  - Known limits: nothing here can tell what any other program on a loopback address passes on, or that
    another program took the server's port while a run was answering. One that imitates Ollama's lists
    has to take the `:local` name too.
  - Ollama gives a size only for a loaded model. One that isn't loaded is loaded first, by the empty
    `POST /api/chat` Ollama
    [documents for it](https://github.com/ollama/ollama/blob/main/docs/api.md#load-a-model), and
    asked about again. That request holds the model's name and nothing of the turn. The turn would
    load the model anyway, and nothing Kumochi sends with it changes the size Ollama picks, so this
    adds no second load.
  - The question carries its build's key, so an answer to another build is stale. It holds the run's
    engine slot and the server's own fence, so it ends, its connection closed, with a stopped or
    replaced run and with a retired server.
  - A server that doesn't know `/api/ps` is asked to load nothing. It, or one that gives no size there,
    is taken to have 4,096 tokens, Ollama's default on a computer with under 24 GiB of graphics memory.
    One that can't be reached or doesn't finish its answer, or that refuses to load the model, fails
    the run with that reason, before anything of the turn is sent or left out. It has one
    `FIRST_OUTPUT` for all of it, the load included, as it has for the turn itself.
- **One slot's size.** `llama-server`'s `meta.n_ctx` is already a single slot's, not the whole
  context divided among several, and never over the model's training size, which is `n_ctx_train`
  beside it. Read in llama.cpp's `tools/server/server-context.cpp` at b12774 and v1.2.0:
  `get_res_model_info` fills it from `slot_n_ctx`, which is `n_ctx_slot()`. With a unified cache,
  the default when no slot count is given, the slots share one pool and each reports all of it.
  Kumochi sends one request at a time, so only another program using the server could crowd it.
- **Which servers keep serving.** A check always ends the one before it: it revokes that check's
  fence and aborts its task.
  - Removal retires the server and reports `LocalOff`.
  - Two servers could share a tag's eight bytes only by a hash clash. Nothing rests on that alone:
    the store keeps each tag's address and id (`local_tags`), a turn binds only under the identity
    it arrived with, and a run's engine refuses a server that differs from its own in either.
  - Another server retires the current one at once and reports `Finding` until the answer.
  - Only an unchanged server keeps serving while it's checked again.
- **The answer.** It's taken once, and only for the check still out. A stale or repeated answer,
  success or failure, changes nothing.
  - A listed model makes the server Ready under its tag, with the check's fence as its own. It
    takes pictures only with both the saved yes and confirmation. An unchanged server keeps its fence, and
    reports again only when whether it takes pictures changed.
  - Whether a model takes pictures isn't part of the server's identity, so it doesn't retire the
    server. Queuing a withdrawal, replacement or removal closes grants before the save;
    turned on, it waits for the answer. Either way only the picture fact changes, so no run or
    hold fails for it; a picture already admitted for a run is withdrawn as any route's is.
  - An unlisted model (`LocalModelGone`) or a failed probe (its `Failure`'s
    error) retires the server.
  - `quit` and `close` end a check that hasn't answered.
- **A turn to a server that isn't Ready.** The server may have started since its last check, so the
  turn asks again. It arrives under the saved server's identity, Ready or not, and is stored like any
  other. Its question about the context size then waits for a check: the one still out, or a new one.
  A server that answers becomes Ready and gets the turn. Otherwise the run ends with the check's
  reason, saved with the message as never sent, and **Try again** asks once more. With nothing listening
  on the address, that reason took 2.5 s to show on the reference machine, cause not measured. More than
  5 s would be a fault. A turn to another model asks this server nothing. Removing the server, or
  saving another, ends the wait as `LocalMoved`. With the switch off or no server saved, the store
  write refuses the turn as `LocalOff` with nothing kept, and the shell gives the words back
  ([runs](runs.md)).

The fixtures `llama-server-b12774-models.http` and `ollama-0.40.19-models.http` are each server's
recorded answer, head and body. A check, failure or removal never rewrites whose a stored turn is.

**Trusting a server the user configured.** Loopback proves where Kumochi sends, and a listed
model proves what the server answers, not which process listens or what it forwards. So a server
the user typed in is trusted on three terms: a numeric loopback address only, a note in Settings
that Kumochi can't see what the server does with what it receives, and a separate yes before it
gets a picture. A valid loopback address the user writes into
`config.toml` by hand counts as typed in, but the yes covers only the endpoint and model it was
given for.

**The saved yes.** The settings writer stores the yes to pictures with the endpoint and model it was
given for. Pictures are off while either value differs from the server's own; putting both back makes
the saved yes count again. The store can't stand in for that: it refuses a tag under another endpoint
or model only once a chat has stored a turn under that tag. A build that doesn't know the table
ignores it and keeps it.

**Running a local server.**

- **The waits, from the recordings.** On the reference machine, a warm 2 MiB pictured round
  got its head in 0.25 s (`llama-server`) and 1.8 s (Ollama), its first token in 1.4 to 1.8 s,
  and ended in 5.4 to 13.4 s: well inside the 60 s idle wait and the 120 s round deadline. A
  picture on a server that must load its model first is inside `FIRST_OUTPUT` like any round.
- **Ollama's cloud lookup.** Ollama 0.40.x's `serve` fetches model recommendations from
  ollama.com at startup, even on an isolated loopback instance, unless `OLLAMA_NO_CLOUD=1` is
  set. A server Kumochi launches itself must set it.
