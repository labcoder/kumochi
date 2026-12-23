# Panels

## Settings panel

The status surface also has **Settings…**. It opens a separate retained panel with the same
48-by-34-rem initial size and `Layout::anchored_panel` placement as Tasks. **General** contains
the assistant's name and your optional name; **Accounts** is reserved and empty for now.
Labels, inline validation, saving and offline feedback use the shell's Fluent catalog.
App identity continues to come from `protocol::constants`; assistant labels use the name
received from the brain, or `DEFAULT_ASSISTANT_NAME` before any `SettingsView`, as a Fluent
argument, not the product name.

Settings does not hide on deactivation. Esc operates only when Settings is focused: stop,
clear, cancel the active field edit, then dismiss on the next Esc. Stop and clear leave the
edit intact. Its close button dismisses it too. The status panel stays hidden until Settings
closes, so Retry and Quit there require closing Settings first; native-menu Retry still works.
Opening the typing panel
or Tasks, or moving the dock, uses the same dismissal path. If the window update is refused,
the editor and sign-in state stay intact. If the native hide fails after handing back the
foreground, Settings skips the close effects, but an ordinary blur can still save the edit.
After a successful hide, an immediate sign-in cancel goes only to the connection that owns
it; a replacement reconciles the owed cancel against its account view. An active field saves
as on blur. If local validation or sending fails, **Settings not saved** remains on the
dock and the retained draft and error are available on reopening. The previous foreground is restored through the existing platform
presence interface. The native focus handoff requires a real Window and remains an owner
hand check; pure Esc and save ordering are unit-tested. A new Settings panel inherits the
current capture exclusion, just like Tasks and typing.

`presence/settings.rs` owns this lifetime, `presence/settings_view.rs` composes Kit's TabBar
and Inputs, and `shell-core/settings.rs` owns drafts and ordered answers. See
[settings](settings.md#shell-editor) for the FIFO and error lifetime, and
[using Settings](../user/settings.md) for the workflow.

## Tasks workflow

The dock's **Tasks…** command opens an interactive surface anchored against the dock,
clamped to the work area like the typing panel. Opening a task changes only the viewed history,
not the input target. **Switch to this task** explicitly targets the viewed task and is hidden
when it is already the target. **Back to Kumo** targets and views the assistant's conversation.
It is available in the panel header and in the typing panel
whenever the target isn't Kumo; the typing panel also names the target.

**New task** changes the target to `Target::New` and opens the typing panel. It creates no row
until a turn is submitted. Closing the tasks panel doesn't change the target. Target capture,
selection revisions and the defaults to Kumo are described in [runs](runs.md#the-shells-input-target).

The open task's **Delete** asks first, in a gpui-kit alert dialog. The dialog names what
Kumochi can't remove: issues already filed on GitHub, and what the model provider keeps. A
confirmed task stays listed until the brain answers, its row marked Deleting… and disabled.
Confirming deletion of the targeted task immediately returns input to Kumo; deleting a task
that is only being viewed leaves the target alone. Then its row and messages go. While four
deletes [guess] are unanswered, or waiting on turns sent before them, Delete says to wait. A delete that
hid nothing leaves the task and says so, without restoring its old input target. The protocol is
in [ipc](ipc.md#deleting-a-thread).

Consequential confirmations use `shell/confirmation.rs`: Cancel owns the initial keyboard
focus and participates in Tab traversal. Enter never confirms an unfocused default action,
so a held Enter that opened Delete can't commit it. Enter on Cancel and Escape dismiss without
deleting; Tab to the commit button, then Enter or Space, or click it to confirm. Enter is
routed only to the focused Cancel or commit button, never an unfocused default action. Cancel
is secondary; the commit is destructive, or primary where it files rather than deletes (an issue).
The one-shot callback is consumed before it runs, and Kit restores the previous focus on
dismissal. `open` returns the Cancel focus handle, or `None` when another dialog is active
or a previous confirmation is still exiting. A weak per-window lifetime guard follows the
Kit builder through unmount, because Kit's `has_active_dialog` excludes exiting dialogs.

## The Tasks tab

`crates/shell-core/src/tasks.rs` holds the NativeShell Tasks tab's shared logic. It does no I/O.

`tasks::overview` projects the list member's rows into groups, in this order: Needs you, Working,
Done, Earlier and Sleeping.
- A row's group comes from `Attention::state`, so live work overlays the saved state, rows age into
  Sleeping at the five-day boundary, and Kumo's chat and another pair's rows never show.
- Within a group, cards sort by last activity, newest first, with the higher thread id first on a tie.
- A working card's line is the run's live phase (`Attention::working_phase`). Any other card's
  line is the row's `last_line`, when there is one.
- An open task's head says "Linked to Notes" under its state when the row has an `app`. It has no
  button: once a task is sent, only deleting it removes the link.
- A card is Deleting while `Runs` holds its delete slot, or DeleteFailed when it is the task whose
  delete the shell last saw answered with nothing changed. Outside a search, a Deleting card and
  the DeleteFailed one, with Try again, stay even when the page read since doesn't hold them; the
  DeleteFailed one until the next delete.
- Sleeping shows only when the session's `Sleeping::Shown` is on, or during a search.
- The tab's number comes from the brain's `TaskCounts`. Each group's count (`Overview::tally`) and
  "Show sleeping" come from the shown page's `TaskTotals`, which count the whole list. The admitted
  working task (`TaskTotals::working`) moves out of its saved group into Working while
  `Attention::working` names its run live, even when its card is on another page. A card on this
  page whose group differs from its read state still moves: aged into Sleeping, blocked into
  Earlier, or admitted after the read.
- `List` says whether the list is offline, loading its first page, failed before one landed, or
  ready, so the empty line never shows before a page lands.
- A card's said line prints only its length under `Debug`.

The tab holds `Open::{Overview, New, Task(id)}` as intent only; `Runs` alone owns the input
target. `tasks::apply` runs on every tab or intent change:
- The Tasks tab addresses its open task, or New. Every other tab, the overview, and a hidden panel
  (which passes the Chat tab) address Kumo.
- It calls `select_thread` or `back_to_kumo` only when the target differs, because each one
  cancels a hold and forgets held texts.
- It returns the intent that holds. A refused open, such as a task holding a delete slot, keeps the
  target it had. A new task whose first message is still unanswered when the tab is left returns as
  the overview, since its card shows there. Turns owed to Kumo or to an older New selection never
  hold back a new task.

`tasks::reconcile` runs after each link event or confirmed delete that can move the target, before
any `apply`, so a stale intent never undoes the move:
- A new task's first `RunState` turns New into `Task(id)`.
- A pre-run refusal turns a task back into New.
- A confirmed delete turns it into the overview.

Both functions select the list member's open thread only when it changes.

NativeShell keeps both members of `Threads::task_pair()`: `bounded_pair()` with Browse reading
`PageOf::Tasks` one page at a time (`threads/task_window.rs`). `Threads::task_paging` offers the
turns on the shown page, a `Paging` naming the read that installed it: Previous before its
`previous` edge, More after its `next` edge, and Retry when a read failed while it was shown.
`turn_tasks` takes one only from the page it was offered on, and none while a read is out or a
delete waits; it returns the seek that read takes, and the page it lands replaces the shown one.
`Paging::landed_since` tells a page that landed from a failed read, which keeps its page.
A change reads the shown page again from where it started. A rename reads the page its task was last read on, from that page's seek; when
that isn't the shown page, the reply only refreshes the cached rows (so an open task's title
follows) and the shown page stays. If that page replies `Changed`, its tasks' renames read the
shown page instead, now and on later notices. Retry resends a failed rename reread as it was; a
failed read of another page keeps its Retry when the shown page is read again, until that page is
read. A ranked search reads nothing again for others' changes, but a notice still rereads the
pages of its unconfirmed renames.
A `Narrow` reply, from the shown page or a renamed task's other page, narrows the whole search:
no rows, edges, totals or turns, Retry included. It retires queued list work for the old result,
but keeps unconfirmed renames so a later notice can reread the first page. Reading First on
return or reconnect keeps the last Narrow until a real page answers; editing the query clears
it. The pager's polite live line asks for more words under the overview or in the wide sidebar
beside an open task. A `Changed` reply keeps the shown rows, drops both edges and reads
the first page; a new search or a reconnect starts from the first page and drops the totals until
it lands. The pager's turns also follow a reader's own scroll (`tasks_view/reader.rs`): a signed
movement into the real end of an overflowing list turns to the page after it, and one at its
start turns back, once per page and only while the shown placement owns the turns. No turn is
taken while an editor or a question holds words, so a page never takes them away. The page that
lands is revealed from its leading boundary, or its end for a step back, once it commits.
The two members share the four read slots. Chat
stays on Kumo's thread, so its reading position survives a tab switch. Browse lists tasks only
while a host shows the Tasks tab:
- The mount tells the pump when a Tasks visit begins and ends, as it does for Chat. Entering shows
  Browse and leaving hides it, so a hidden list reads nothing.
- A visit reads its host as admission arrives. The host is memoized, but over admission and the
  signals it reads, not over the panel's cells: the panel keeps its opening and draft stamp in
  cells no signal tracks and writes them while the host isn't admitted, or just before it admits
  it, so the tracked admission write makes the memo read them again. A memo keyed on nothing else
  kept the `None` it saw before activation, so no visit began until typing changed the draft.
- The pump sends each member's `pump_requests`: Kumo's page first (and Kumo's own list page while
  its history holds a stopped task's note), then Browse's list page and, once a task is open, its
  page. Each member's `pump_requests` also reads its displayed issue
  cards, and a member whose cards conflict (`cards_broken`) ends the pair, as GPUI does.
- A reply goes to the member that owns its request, and its whole frame is credited back, as it
  is for Chat. A reply nobody owns is credited too.
- `ThreadsChanged` and each `RunState` read the list again. A reconnect starts it over from the
  first page.

## Labels and inline rename

The plain list pins Kumo first using `ThreadRow.kind == Main`; continuations omit it. Search
ranks it like any other row. The shell's `row_label` uses the assistant name from the latest
IPC `SettingsView` for Kumo everywhere, including search and the target label, never its empty
stored title. Before any settings arrive, it falls back to
`protocol::constants::DEFAULT_ASSISTANT_NAME`. Kumo has no Delete. Answers are labelled with
the same assistant name.

Choosing **Rename** on the viewed row opens an inline gpui-kit `Input`. Enter validates
and sends the edit; Esc cancels it only after stop and clear have had their turns. Shell-core
checks the currently open row and its kind at save time, so a stale editor closes without a
send even if the view hasn't refreshed yet. Validation errors stay inline:

- A task uses `ThreadTitle`: trimmed, one line, 1–80 Unicode scalar values, no control
  characters or U+2028/U+2029. It sends `ThreadOp::Rename`.
- Kumo uses `AssistantName`: the same text restrictions with a 1–24-character limit. It sends
  `SettingsOp::SetAssistantName`, never a generic thread rename.

A sent task rename is not a confirmed title. The shell rereads the authoritative list page and
updates the displayed title only from that page; a send or an older in-flight read isn't a
save acknowledgement. Kumo's displayed name changes only on the next `SettingsView`.
The reread can beat the rename across the two pipes, so a page that shows the sent title is
not a receipt. In the plain list, `ThreadsChanged` requests another read and rereads the page
of each active rename, even offpage. A read already in flight when the rename was queued, or
marked stale by a notice, never ends it. A later page showing the sent title ends it only
while every queued submission for that task agrees on one title. After two different titles
the same row could predate both writes, and a notice can come from any writer, so the task
stays unconfirmed until it is deleted or the connection ends.

While a task is unconfirmed its Save is always sent, even when it equals the displayed title:
that can be a rename back, and a failed write isn't acknowledged. A task never renamed on
this connection still skips an unchanged Save. Leaving the panel or changing the search drops
the words and cursors but keeps those task IDs. At most `MAX_PAGE_ROWS` (50) renames hold a
cursor and are reread; one queued beyond that is kept without one. Nothing resends a rename
automatically, and an extra explicit Save is a real user-title write: it can pin unchanged
first words so a later model title no longer replaces them.
If a delete invalidates an in-flight rename reread, its original page cursor is queued again
before the first-page repair, so an offpage renamed task still gets refreshed without reviving
the deleted row. A search change, refresh or hide discards these old-query rereads.
Settings updates preserve the input draft, keyboard focus, viewed history, target and selection
revision; changing a name never retargets input. See [settings](settings.md).

## Page state

`shell-core/threads.rs` owns page state and projects the stored conversation rows, including
grouping and the event id used as each row's key. `presence/threads.rs` owns window lifetime,
activation, and nonblocking requests; `presence/thread_view.rs` composes the task list with the
retained `presence/messages.rs` conversation component:

- gpui-kit's `ListState<ThreadsDelegate>` supplies thread selection, search, and load-more;
- GPUI's variable-height `list()` supplies the messages, displayed oldest first. Scroll-triggered
  older pages are inserted at the top, preserving the visible scroll anchor. The explicit
  Older messages button reveals the newly loaded page instead; pages that only extend an
  existing drawing placeholder or contain assistant segments hidden by the provisional preview
  continue until an older visible row or the true start is reached. A failed event read advances
  the history revision, so later successful reads cannot revive its pending navigation.
  Selection changes and reconnects also cancel that navigation. If the first event read after
  reconnect fails, a successful Older read replaces the unverified cache instead of extending it.
  Page Up and Page Down scroll
  the focused message region; its scrollbar and Older messages command are also available.
  The messages are the user's turns, the stored answers and the drawing steps; a Stop's record
  of which steps stayed isn't listed, since the steps themselves are.

History labels stored drawing markers “I made a drawing here” without claiming they appeared on
screen. A step whose scene has a frame on the shown overlay says “Drawing shown on screen”
instead.
`Presenter::on_screen` names those scenes the way the painter selects them: during a handoff
the frozen pictures rather than the successor, and never an empty or failed frame. Presence
copies them into a `Threads` model when its panel opens, and again when they change while
Chat or Tasks is open, and the panel redraws only when a loaded step's label changes.
`Threads::drawing_label` makes the choice. While neither panel is open the drawing does no
extra work per frame.
Adjacent empty markers group only with the same known run and scene;
text, cut notices and unknown metadata break groups. Presentation keeps the newest event id
as each group's key, while raw events and pagination cursors stay intact. The list is sized
from derived rows, including when it first opens with already loaded events. Grouping holds
only its current adjacent group, not a scene cache. Reading history never restores, clears or
invalidates the live overlay; typed visual replay remains separate work.

`Messages` owns the message region's focus, scrollbar, page-navigation keys and measurement
invalidation. Its Older messages callback retains the model it belongs to, so it never pages
another surface's selected task. Moving the component out of Tasks does not change its layout
or rendering.

Presence keeps two independent `Threads` models: Tasks owns browsed history, while the focused
chat history follows `Runs::thread()` and is displayed below the retained composer. Both
models receive connection, settings, run, rename, title-change and deletion updates. Browsing
does not select the chat's task. Every chat show selects the focused task before refreshing,
including reopening with unchanged focus after a hide cleared its selection.

Chat keeps a bounded trailing preview for the focused run, with an explicit cut marker.
While that preview is provisional, it hides only the same run's stored assistant rows, never
user turns, drawing steps or issues. Stored event ids remain distinct: one run can commit
several assistant rows, and streamed text is not a reliable stored-row identifier. Only a
first-page or repair request issued after committed Done can replace the preview; a page
already in flight, a failed read or an older-page continuation cannot. Failed and interrupted
runs remain provisional until superseded or disconnected, because their control state can
precede storage. Selection and connection changes clear the proof. Font changes invalidate
the list's measured heights, including the live row.

Opening chat stamps a completed run before issuing its first history request. Stored
rows and the live preview are formatted into shared-string snapshots when their state
changes, not while drawing each frame. Stable row identities splice changed ranges without
resetting an older reader's scroll anchor when a live row appears or stored proof lands.

The list highlight follows changes to `Threads.open`, including Back to Kumo and hide/reopen.
Unrelated model notifications preserve a row highlighted with the arrow keys, so Enter still
opens that row. Page updates remap the highlight by row id. Confirming a targeted task's delete
refreshes the cached header target immediately, without waiting for a link reply. Enter and
Save share the same rename availability check, so an offline or deleting row cannot send an
edit. Conversation and target presentation notify their views only when their content changes;
an answer delta alone does not redraw the tasks panel.

Search uses the store's literal FTS phrase matching, not query syntax, and settles for 150 ms
[guess]. Results are ranked by the best matching event, with descending thread id breaking
ties. Clearing the search restores updated-time ordering. Overlong searches are refused before
they can leave an unanswered, unencodable request. The Tasks tab's no-match line quotes the
words the list was searched for, carried on `Cards`, so words still being typed don't show beside
an older result.
A search continuation compares with the last thread's rank as the store scores it now, so it
continues after a write moves every rank. Ranks are live, not a snapshot: any change to indexed
text, a match or not, can move them, so reopen to refresh the ranked list. The cursor also
carries the rank as exact float bits, used only once the thread's events are gone; a deletion
moves the other ranks too, so that continuation can skip or repeat rows. A cursor whose rank
isn't finite fails the page.

## Requests and staleness

```mermaid
sequenceDiagram
  participant UI as Shell page state
  participant Core as Brain core loop
  participant Store as Store thread
  UI->>Core: PageRequest(request, page)
  Core->>Store: ReadPage(epoch, request, page)
  Store-->>Core: PageRead(epoch, request, reply)
  Core-->>UI: ThreadList, Page or PageFailed, under data credit
  UI->>UI: apply or drop by request id and current selection
  UI->>Core: Credit for the frame taken
```

Each model has at most one unanswered request for the task list and one for events. Together
they can occupy all four of the brain's page slots; another page consumer must share this cap,
not add a fifth request. One shared allocator hands out nonwrapping ids starting at 1 and records
each pending request's target model. Exhaustion ends the connection before an id can be reused.
Presence routes each reply by pending ownership to exactly one model and returns that
frame's data credit once, whether the model applies it or drops it. Changing the
query or open thread invalidates its pending reply but does not free its slot: the replacement
waits until that reply is taken. Request ids are checked when replies are applied. Closing the
thread drops its eventual page too, and dropped page frames still earn credit. Page frames
never wait for a run's first RunState.

Disconnect clears in-flight flags. Connected asks for both first pages again, when a thread is
open, through the new Session. Frames from another generation are dropped, and sends through
an ended Session fail. The brain also fences store completions by connection epoch, so neither
an old page nor an old read failure reaches the replacement connection. A current read failure
answers `PageFailed` rather than an empty page that would read as a missing thread: the store
thread logs the error's kind, the request's slot frees, and the panel says the read failed until
a later page lands. The connection and typing stay up.

Pages are read only while the panel is shown. Opening it reads the first list page; closing it
clears the open thread, and requests needed meanwhile wait until it opens again.

## Ordering and repair

Issue events render saved cards in the same message list in browse and
chat, using the [shared issue cache](issues.md).
The title-only event remains visible while details load or are unavailable;
status, content and duplicate warnings update without changing the event id.
Saved URLs are text, not actions. The existing focus, PageUp/PageDown and scroll
anchor behavior remain the navigation path. Draft and definite-failure cards
open the existing cancel-first confirmation only with a current approval and
exactly matching verified account and repository. Dismiss is available for
Draft, Failed and Unknown; only Unknown offers GET-only Check again. An unusable
binding explains replacement rather than silently selecting the new default.

`Presence` owns a checked monotonic `u64` operation counter for the app lifetime,
so closing or replacing either history cannot reuse an identity. The displayed
card cache shares pending state and the last submitted request across both
views. Only a successful control enqueue admits pending; a failed queue leaves
visible retry feedback. Progress `ActionState { request: None }` does not
release it. A matching final acknowledgement releases pending even at an
unchanged version, without losing correlation for the following refusal.
Refusal feedback requires the last request and authoritative version/approval;
both frame kinds pass the session generation fence in Presence. A new attempt
replaces feedback, and disconnect drops the shared card state.

The live list uses `(updated_ms DESC, id DESC)` keyset paging. A thread that isn't updated
appears exactly once, in order. A thread updated between pages moves above the cursor and is
skipped by later pages, never repeated. It appears again when the first page is refreshed.

A RunState for a thread that isn't first, including an unlisted thread, requests that refresh
once. Rows from the fresh first page replace the same ids anywhere in the loaded list and move
to the top. The older-page cursor stays where it was. Ranked search results aren't repaired. A RunState that
arrives while a list read is in flight earns one more read once that reply lands, since the
reply may predate it.

NativeShell's Browse reads task pages instead (`threads/task_window.rs`). Every RunState, the
first task's included, and every committed change read the shown page again from the seek that
read it, and the reply replaces it whole, with its totals; nothing is spliced. A deleted task
leaves the totals once if the shown page counted it, and the page is read again. While a delete
is unanswered no page is read or installed, and the page is read once the answer comes. The wait
is bounded: 20 s [guess] after the deletes are sent on a connection, past the brain's 15 s send
lease deadline, the pump's wake reads the page anyway, and the Deleting card stays from the rows
already read. A plain refresh keeps the totals until its first page lands; a new
search or a lost connection drops them. A search too long to send reads nothing and claims no read
slot, so a read owed meanwhile waits for words that fit.

A RunState for the open thread rereads its newest events. A reader following the tail
gets the new events; when the new page doesn't overlap, its cursor keeps the gap reachable.
In a bounded view, an older reader keeps the same window and can page forward to new events.
A Stop or failure is told before its
outcome is written, so that read can miss the last text until the thread's next RunState.

shortcut: more than 50 threads updated between first-page reads can leave one out of order
until reopening the panel. Revisit this when one turn can update many threads concurrently.

Events use the existing `(thread, id)` index in either direction and travel newest first.
GPUI still reads only backwards and retains all older pages it loaded. A view constructed with
`Threads::bounded_pair` retains at most 200 events and 128 KiB of event text per view.
Loading a page evicts the opposite edge and makes those events reachable from the nearest
retained id. That view supplies an actual visible event id and offset, and the core preserves
the exact anchor if that event is still present. A saved-event refresh re-reads the retained
range; a screen-capability note anchors at the stored tail but shows only with its anchor row.
Each event includes its stored timestamp, but time never orders a page.
Deleting or nonexistent threads return an empty page with no continuation. An event larger
than a page is cut at a character boundary and marked `cut`; the panel says it was shortened.
shortcut: a cut event cannot be read in full until the chat panel can page within an event.

## Budgets and the purge

Each page has at most 50 rows [guess] and 32 KiB of encoded frame, header included [guess].
The continuation names the last row actually sent, including a page shortened by the byte
budget. The events query itself reads no more than the budget of each event's text, counted in
bytes since SQLite's character functions stop at a NUL, and the rows past the budget are dropped
in one pass by their own encoded sizes. Defensive truncation also makes a single impossible, oversized stored title fit;
normal titles are already limited by the coordinator.

Four shell page requests occupy at most 128 KiB of frame bytes, plus bounded queue metadata,
leaving roughly 384 KiB of the 512 KiB data queue for runs. The brain permits four unanswered
page requests [guess], counting a reply until its write finishes; a fifth breaks the connection.
Pages share credit, the queue cap, and the stall watchdog with run data. At the cap, engine
events and new turns wait. RunEnd keeps its existing ordered, one-event-past-the-cap allowance.
Stop revokes only its run's unsent frames, never page frames.

Store reads execute one autocommit statement on the page reader's own connection and finish it
before returning, after every store op queued before them (see
[the store](store.md#page-reads-and-checkpoints)). A write queued behind a long search doesn't
wait for it, and reads neither cancel a purge copy nor postpone it. No page operation retains a
snapshot after it returns.

Search words, titles, and page text never enter tracing, diagnostics, error Display, or
loggable Debug. The pipe tap records control only; pages always travel on data.

Esc stops work first, clears a drawing second, cancels an active inline rename third, and only
then dismisses the tasks panel while it is focused. Stop or clear leaves the edit intact; after
cancel, another Esc dismisses. The panel counts as focused only once its window reports
activation, as the typing panel does, so a deactivation that arrives before then can't hide a panel that just
opened. Blur hides it without restoring the old foreground; ordinary dismissal restores
the previous foreground when Kumochi still owns it. A hide that fails leaves the panel open
and focused, so Esc and Close still work. Newly created panels inherit an active
hold's capture exclusion. The initial panel size, 48 by 34 interface rems, is a [guess].
