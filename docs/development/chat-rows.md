# Chat rows

`shell-core::threads::chat` projects one member of `Threads::bounded_pair()` for the
conversation list. `Threads` owns the selection, requests, cursors, and the window of up to
200 stored events and 128 KiB of event text. `ChatRows` contains only ordered keys, row
kinds, and facts. Read stored text from the event identified by its key and preview text
from the current run; neither is copied into this module.

## Updating the list

Call `ChatRows::update` after applying history or preview changes, before using list
indices. Text growth alone doesn't change the mapping and doesn't need an update.
Reproject after settings or a thread-list reply if it confirms the selected thread.
The caller supplies its local calendar conversion so daylight-saving changes
don't change event order. A day gets one key across page boundaries. Drawing groups,
issue cards, task deletion notices and screen notes use the identities already in
`Threads`. An issue event projects as `Row::Issue(DraftId)` under its notice key; the view reads
the card from the history's issue cache. Loading and failed page reads use their own keys, separate from the task
list's reads. A disconnected, unselected, deleting or exhausted history is unavailable. A lost link
drops its older cursor, so nothing older is read until the newest page is, which replaces its rows.
An empty page alone does not prove a thread exists: the store also returns it for a
missing thread. Use the known main thread, a fresh thread row or the committed Clear.

The preview keeps its run keys as text grows. While provisional it hides that run's saved
text and work, and it is not appended to an evicted tail. A tail-reaching read requested
after settlement lets the saved rows take over. It does not by itself prove which saved
row should keep a preview row's list key or reader state.

## A turn's work

A turn's work (repair notes, tool calls and drawing steps) sits in an activity row at the
place in the turn where it happened, collapsed by default. Text the brain classified as a
note is never in the reply and never spoken (docs/development/runs.md, "The reply gate").

```mermaid
flowchart LR
  T[AssistantText] --> R[Runs: Shown.text, the kept prefix]
  W[Work frames] --> U[Runs: Shown.turn]
  T --> U
  U --> P[ChatRows: Answer, Work n, AnswerAfter n]
  S[stored Note, ToolCall, SceneStep, NoVisual] --> H[ChatRows: one work row per run of work]
```

- **Live.** `runs::turn::Turn` counts the delivered reply bytes and keeps each group of
  consecutive work at the byte it came before. Anchors are in delivered bytes, so the
  presence's 4 KiB tail and the chat's 32 KiB prefix never move them; the text itself stays the
  one copy in `Shown.text`. A note is one or more `Work::Note` frames and ends at the next
  frame that isn't one; calls end by their run-local number. The preview projects to
  `Answer(run)` (text before the first work), `Work(run, n)` and `AnswerAfter(run, n)` (text
  after work `n`). Only the last text part carries the answer's state, so its status line
  ("Stopped", "The answer broke off.") shows even when work was the last thing delivered. A
  turn with no work is one `Answer` row, as before. Past the chat's 32 KiB prefix, the part
  the retention cut shows its kept text and the cut caption, and later parts show no text row;
  their work rows still show. When the turn ends, a call that never reported its end counts as
  stopped, and so does one whose start the data pipe delivers after the terminal state, even
  before any of the turn's text: a turn created after its run's terminal state starts ended, also when a newer run replaced
  that typed run as the live one first (`Runs::superseded` keeps its state ending for that). `Turn::rows` changes whenever the rows would, so the shell reprojects only then.
- **Opening by itself.** A live turn that stops or breaks off with work as its last content
  marks its last work row `opens`. Pages don't record an interruption, so a reopened turn's
  row is always collapsed.
- **Stored.** Consecutive `Note`, `ToolCall`, `SceneStep` and `NoVisual` events of one run
  fold into one row keyed by its newest event, which an older page never changes, with counted
  facts (`Tally`) and its first and last event; `stored_work` reads its notes and calls again
  when it opens. Steps are only counted, so an opened row never repeats its line, and a row of
  steps alone (`Tally::lists` is false) has nothing to open. The last drawing call of a row, if
  it stopped or ended in an error, sets `Tally::drawing_unfinished`, live or stored, and the
  line then reads "3 drawing steps, unfinished": the steps kept are a prefix of the picture. The
  brain's `NoVisual` control message is a legacy advisory the link consumes; a step's history
  availability is the stored `PageEventKind::NoVisual`. A stored row whose steps' scene is on
  screen now (`Threads::drawing_label` is `ThreadDrawingShown`) sets `Tally::on_screen`, and its
  line ends with "Drawing shown on screen". The shell follows the presenter's `on_screen()` in
  `chat_settle`, for both histories, and projects again when a step's label changes; a drawing
  that is gone reads as the plain count. Live rows don't count steps, which the shell draws apart
  from the chat.
- **Drawings to show again.** A stored row also names the scenes its steps drew
  (`WorkRow::drawings`), each once, oldest first, keeping the newest four, and carried when a
  row of steps joins its draw call's row. One on screen now isn't offered. Each carries how far
  its ask has got (`Preview`: asking, ready or unavailable), which the row shows as
  Show drawing, Getting the drawing…, Hide drawing or Couldn't show that drawing.
- **Same order, live and stored.** The brain holds a call's place in the unstored reply from
  its `CallStarted` and writes its `ToolCall` event there when it ends, so reply text after a
  call's start (including a drawing's `say`) stays after its row. A call still open when the
  reply is written keeps its place at the start of what follows. The store writes a drawing's
  steps as they commit, ahead of the round's text and calls, so whenever a row gains a draw
  call, the nearest row of steps alone of the same run before it (past text and other calls,
  never past the user's message) joins that row. The saved rows then stand where the live
  rows stood, and only the work row's count changes.
- **Handoff.** When the saved reply covers the delivered bytes and matches the retained
  prefix, each live text part hands its key to the event containing its last visible byte.
  Identical wording can belong to different events. If two parts point to one event,
  neither inherits it. If clipping prevents full proof, a byte-exact prefix from a known
  start can still keep its keys up to the first unknown byte or unmatched call boundary.
  A partial text slot must match a single saved event through its visible endpoint. Work
  can transfer independently when the saved group has the same calls; a row of drawing
  steps alone is not a call. Fully visible, uncut rows may instead keep their keys through
  the same sequence of text and work slots, even if wording changed. Missing or ambiguous
  counterparts get no alias. These optional aliases keep
  the list key, message cursor, live-reading position and expanded work with the matching
  row; they do not change saved order, stored readers' anchors or whether the list follows Latest.
- While the preview shows, it hides its run's saved text and work alike.

Delivery, cause and the held screen come from the stored event. `Mine::screen` is what a hold
carried into the turn, as the page reads it: a picture read as `Attached` or `Screen` is the
receipt that a request carrying it may have been written, which the page shows only once sent;
`Image` is the same receipt for an image the user attached;
`Unsent` says no request carried it; a picture that wasn't included or was withdrawn is its own
value; and a text-only turn has none (a typed turn with a captured picture reads as any held one
does). The module also decides the repeat a message offers from its
page alone, and only for the thread's newest message read at the newest end, as the store repeats
only that one: a NotSent failure is tried again whatever its hold held, a broken-off answer, an
Unproven delivery or a failure with no recorded delivery is asked again, and NotAccepted is
tried again under `Refused` and offers nothing under any other cause. A repeat carries no picture. Try
again says so when its hold reads `Unsent` or `Image`, and Ask again when it reads `Image`; the page never gives a NotSent failure to a message whose picture went.
A `Repeated` original keeps its stored line, offers nothing and sets `asked_below`. The caller
supplies only what a press is doing (`MineFacts::asking`, from `Runs::asking`) and why Claude Code
refused the event's run (`MineFacts::reason`), which a row keeps only when it failed with no saved cause
or `Refused`, and
`ChatRows::offered` answers the decision's re-check. This module does not admit a repeat or
infer a run outcome from a saved assistant segment.

## Keeping the place

`Tail` says whether the window reaches the newest event, or is not yet known.
`Reading` is the user's intent.
Follow only when both say to follow. Pass the reader's place and the page `Wants::look` chose
to `Threads::chat_scrolled`; a reader near the last loaded row is still reading. Latest
sets the caller's intent back to following and calls `Threads::latest_chat`. If the newest
page is loaded, it stays loaded; an incompatible older read is retired without freeing its
wire slot early. If paging evicted the tail, Latest requests the newest page directly.
`Reading::Paused` detaches from the end even where no message can yet be used as an anchor,
so a notice-only viewport can still request the older edge.
On send, use Latest if the tail is evicted or report `Following` with the `Inside` edge
otherwise. A contiguous tail update can land while someone is reading, even in a full
window, if trimming the oldest rows leaves their anchor in place.

Capture `Mapping` when asking the host to measure a list index; a changed row-key sequence
or history revision invalidates it. The host also checks that the surface and viewport dimensions
still match. `measured_anchor` accepts a current index and returns a retained event ID and
offset; for a non-message row it snaps to the nearest stored message, and the host keeps how far
that message was from the top ([NativeShell](shell-nsh.md)). If the event is
evicted, there is no anchor to restore.

## Asking for a page

`Wants` is the page of history a reader is owed, and `Wants::look` is the only rule that asks
for one, the same for both edges. It knows nothing about how the list is drawn.

| Part | What it is | Who changes it |
| --- | --- | --- |
| `Wants` | The edge the reader is heading for, or `Fitting`, or nothing | Any reader motion sets the edge, and turning round replaces it. Opening the conversation or jumping to the newest sets `Fitting`. An admitted page sets nothing. |
| `at` | The edges in view at the host's last settled look, or the one the reader has just come near, for the current visit and `Mapping` | The host, each time the list settles or the reader nears an edge |
| `more` | Whether each side has more to load, or `None` while a read is in flight | `Threads` |

A page is asked for when the reader is heading for an edge, the look found that edge in view or near,
that side has more and no read is in flight. A list that fits its viewport shows both edges and
no motion can reach either, so `Fitting` asks for one page, older first, each time the
conversation is opened or the reader jumps to the newest.

`Wants::look` spends the want only when `Threads::chat_scrolled` admits the page. So a page that
arrives never asks for the next by itself, however the list settles, and a refused page or a
move made while another read was in flight is still owed at the next look.

The greeting offers typing alone while the dock's keys aren't heard: the backend has none, or
they were refused or lost. The same goes while the shortcut is off, because its keys refused it or
the settings can't be read, and while a hold would be refused: voice is off, or its speech input
isn't ready or known yet. Otherwise it also names the message box's talk chord, as the box's keycaps
do. Both read `shortcut::talk_chord`, from the shortcut section the pump last published, so a newly
saved shortcut, a loss or a voice change after the greeting shows changes it in place.

The greeting appears only for a confirmed empty history. An empty first page for a known
thread and a committed Clear are confirmation; a failed read is not. Pass the pending
Clear's thread in `RunPreview` to suppress the greeting until the outcome. On commit, the
run owner drops cleared output before the projection is updated. A hidden chat remembers
the confirmation until its next history page, new activity on the main thread or a
connection reset.
Clear invalidates the history revision, so late pages and measurements cannot bring its
old rows back.
