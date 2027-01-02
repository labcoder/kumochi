# Task list and open tasks

[NativeShell shell guide](shell-nsh.md#shell-guide)

## Tasks

The Tasks tab opens on the overview: a search field, then one group per state in the order
`shell-core::tasks::overview` sets (Needs you, Working, Done, Earlier, then Sleeping). Each group has its
header with its mark and card count; each card has its mark, title, its line and a time
(`tasks::ago`). A Needs you or Done card shows its line under its title, a Done one cut to a single
line with an ellipsis, so a long summary never takes the title's room; Working's phase and the
time sit on the title's row. Working holds one card at most, with "One task works at a time."
under it.
Sleeping labels use muted foreground for legibility; their decorative crescent stays subtle.
Sleeping is hidden until "Show sleeping · n", where n counts every sleeping task the list holds
(`Overview::hidden`, from the page's `TaskTotals`). Hide beside Sleeping's header puts
it away, or "Hide sleeping" at the foot while the page holds none; a sleeping search hit shows
while Sleeping is hidden, with no Hide. The choice lives in the pump for the session, so the panel
and the window share it. Before or
instead of cards the list says it is offline, failed, loading, has no tasks yet, or that nothing
matches the search.

The overview reads `Attention` (the working run, its phase and the brain's `TaskCounts`), which the
Shell owns, beside Browse's rows and `Runs`, which the Chat model owns. So unlike chat rows, which
the view reads from the model, the pump projects the overview and posts an owned `Cards`:

```mermaid
flowchart LR
    E[Link event, except streamed data] --> D{dirty}
    L[Browse's list reply] --> D
    I[Enter, Search, Show or Hide] --> D
    D --> S[tasks_settle: overview, then Cards]
    S -->|changed| N[Next::Tasks]
    N --> V[TasksState.cards signal in both hosts]
    V --> H[the overview and the tab's count]
```

The projection runs once per pump turn and only after a change, never per streamed chunk, and is
posted only when it differs from the last. It runs whether or not the tab shows, since the tab's
count does. The count is the brain's `needs_you`, so sleeping tasks never count; none shows no chip,
and the tab's accessible name says "Tasks, n need you". A typed search is read once typing rests
for 150 ms (a pump wake); until then the list and its rows stay as they were, and only then does
`Threads::search` clear them for the new read. Enter carries the field's words: it drops a search
still waiting and searches the entered words at once, so the list read on entry is the one the
field shows, trimmed.

A card's time is read against `Cards::shown_ms`, the projection's clock. The candidate page carries
the time last told, so an unchanged page compares equal without a copy; only a change, or a visit
that forgot what was told, stamps the current time. A later clock alone doesn't post the overview,
but entering the tab forgets what was told, so each visit posts it again and its times are read then.

Known limit: a fresh design would keep `Attention` beside `Runs` in the Chat model, so the view could
read the overview as it reads chat rows; it stays on the Shell, which the bar, the peek and the
tray also read.

### Answering in place

Pressing a Needs you card opens a reply field on it; one card's field is open at a time. The field
is a custody editor (`BoxEditor::card`, `Field::Card`) on its task's slot (`SlotKey::Task`), so
its words are that task's one draft: the task's own box shows the same words, and words the card
or the box sent come home to it. It enters under `Cards::reply_pane`, custody's projection while
the overview shows, and is read-only until custody's takeover lands. Everything it does is
`TasksInput::Card(thread, BoxInput)`, which the pump decides as the box's input
(`Shell::box_input` with `Route::Card`). It routes as the box's events do (`ChatMount::editing`),
over the Tasks visit: its leave and write answers go with the last visit it showed, and the pump
counts them before it admits the tab's other asks, so a field whose host lost the tab, or its
admission, still hands custody its words. An entry with no visit is answered as stale, and the
field enters again under the next projection, which a new Tasks visit always brings.

A press goes on only from a card last posted under Needs you on the current Tasks visit, with the
overview open and words (`Model::card_ready`); another reply holding input's target is `TurnBusy`.
Then custody decides it as any press, reading the working task as it would be with the card's task
the target (`Runs::working_beside`), and lends nothing until it does: a stale source, a held item,
a busy slot or a pair that can't take turns keeps the words with the box's notices, told by the
card's task (`BoxTold::Unsent`, never `Kept`, which is the box's) and shown under the card
(`TasksState::told`) also if its field closed first, and moves nothing. A press that waits for its pair's `TextReady` lends
only when its resume goes. Only a reply custody lets go or asks about lends input's target to the
card's task (`Model::card_lend`, below); one whose task can't be targeted is `TurnBusy`. A reply that would stop another task's run asks the box's question
under its field (`typing::replace_question`): the pump keeps custody's `Offer` and the one-use
`TaskReplacement` (`Overview::ask`), and the card's task stays the target. `Cards::asking` carries
only the card's thread and the working task's optional title; `Overview::answer` matches the visit
and editor, not a view-supplied offer. Not now takes the focus and gives it back to the field on
closing only if it was there. Not now, an edit while it shows, and the field closing or leaving on
it close it with `Custody::decline`, stopping and sending nothing; another card's reply closes a
question no field shows before it goes. Send and stop it is `Custody::confirm` from the source it
asked at, once; after an edit it only closes the question. The question also closes once it no
longer stands (`Runs::replacement_stands`) or the visit is gone, and the target is then released.
A sent reply's clear empties the field and closes it; a refusal after the frame (`TurnRefused`),
or a pair that closed before the brain answered, brings the words home through custody like the
box's, also when the field has closed. Custody's `Told::Home` names the field that sent them, so
the pump tells that card (`BoxTold::Unsent`): "Not sent. Your message is kept." or "Delivery
unknown; check history.", then the brain's reason if it gave one, shows under it whether or not its field is open, without opening it or
taking the focus, until the field is edited, sends, or is opened again, or the card leaves a
ready list (`TasksState::show`). A list offline or loading keeps it, so the "Delivery unknown" a lost
pair gave a card still shows when the card comes back on the new pair. The notice is keyed by task, so another card's field never shows it.
A focused field's keys reach only that field, so the reply reports Esc itself, through the
host's `focus::Escape`, as the box does. Esc on the card's question declines it as Not now
does; only the next Esc stops what moves.
`Runs` keeps one target, so the reply selects the card's task, and the task stays the target until
the brain answers that turn: one `select_thread` there and one `back_to_kumo` back, since each
forgets held texts.

```mermaid
sequenceDiagram
    participant V as Card field
    participant P as Pump
    participant C as Custody
    participant R as Runs
    participant B as Brain
    V->>P: Card(task, Press { source, words })
    P->>C: press (Field::Card, task under Needs you)
    C-->>P: Send(permit)
    P->>R: card_lend: select_thread(task)
    P->>R: submit_claimed
    R->>B: TextSubmit for the task
    P->>V: Clear (field empties and closes)
    B->>P: RunState naming the run, or TurnRefused
    opt Refusal before the run is named
        P->>C: heard(Refused): the words go back to the task's slot
        C-->>P: Home { from: Card }
        P->>V: Unsent: "Not sent" under the card
    end
    P->>R: turn_owed() is false, so back_to_kumo()
```

Release rules, in `tasks_settle` (`Model::follow_intent`):

- Once `Runs::turn_owed` is false (the run was named, the turn refused, nothing was sent, or the
  pair dropped), the tab's intent is applied again (see A task open): the target returns to Kumo
  from the overview, or stays on the task if it was opened meanwhile. A move something else
  already made, such as a confirmed delete, stays, since `apply` compares the target first.
- Until then, and while the card's question is open, a hold goes to the task, not Kumo; a box's
  press and a second reply are refused as busy rather than sent to the task.
- Only a card last posted under Needs you on the current Tasks visit can answer, and only while
  the overview is open. If Open takes the user to a task or New first, the pump ignores the queued
  card press without changing the question or lending input, and custody keeps the words in the
  task's slot.
- Each change of the tab's intent stamps a new pane (`Pump::show`, `Cards.pane`). Only
  `Pump::show` writes the intent; readers use `Pump::open`. Once a task or New shows on the Tasks
  tab with both visits current, `Header::chat_mount` sends `TasksInput::DetailEntered` with that
  pane and the box's visit. Bare Chat Enter is never an entry. The pump takes an entry only for
  the current Tasks visit, box visit and pane, so a late or stale one changes nothing. A taken
  entry records the box's route (below). If a card's question is still unanswered on that visit,
  it also closes the question as Not now does, so the detail's box gets input back. A question
  already answered by Send and stop it keeps its turn.
- The box sends only from the slot its editor entered. Each press carries the editor's custody
  `Source`, and custody decides it against the slot the user is looking at, so a press made before
  the view showed the current pane (queued behind Open, Next or All tasks) is `Stale` and its words
  stay in the box. A press waiting for its pair (`Waiting`) or for a speech drain (`DrainSend`)
  keeps its slot: the pair's `TextReady` hands a ticket only to the box that pressed, whose
  `Resume` custody decides again as a press, and one from a pane input has left sends nothing.
- The box presses the words its own field holds, whatever a native submit carries.

Enter and Send capture the same shared card draft until the words change. Enqueue spends that
draft once, even if the loan ends and the old card becomes eligible again before another posted
reply arrives. An enqueue closes the unchanged field. A local refusal leaves its words and
notice there. The pump keeps only the routing receipt for the accepted pair, turn and task.
On a matching peer refusal, Runs can return its still-owned words; Esc or a confirmed delete
discards them even if a refusal comes before the delete's answer. Only the unchanged card gets
back the words and a notice. Nothing sends them again automatically. An edit, another card or an
explicit retry of restored words uses a fresh draft. Closing and reopening the same card keeps
its draft. Losing the pair, deleting the task or naming the run retires the receipt.

"Previous tasks" and "More tasks" (`tasks_view/pager.rs`) sit under the overview, list or board,
or, with a task open in a wide window, in the sidebar. Each shows while the shown page offers its
turn. A press carries the `Pager` it was offered with: the visit, the open target and the
`Paging`. The pump turns the page only if that is still what it offers, so a double press, a
press on an older page or one from another visit reads nothing. Every turn is disabled while a
read is out or a delete waits. A failed read keeps the shown page and adds "Couldn't load that
page." (a polite live region) and Retry, which sends that read again with a new request. A turn
that goes or is disabled while it holds the focus hands the focus to the Tasks tab.

A reader's own scroll also turns the page (`tasks_view/reader.rs`): a signed movement into the
list's real end turns to the page after it, and one at its start turns back. A page lands exactly
at an edge, where pushing further moves nothing and sends no sample, so there the wheel's own
event (`on_wheel`, a mouse's or a touchpad's) turns it. That event doesn't tell fingers from the
system's glide, so a push counts only if its scroll began on the shown page, and against where the
reveal puts that page until the list reports its place. A new scroll starts after `WHEEL_LATCH`
without an event, as the engine tells one scroll from the next. Keys send no wheel, so a key
against the edge turns nothing. A scroll waits while an editor or a question holds words, or a
failed page offers Retry.

Both a scroll and a button send the same turn. Browse accepts it once from the shown page.
The pump keeps its seek until that page lands, then asks the list to show the start for More
or the end for Previous on the next frame, after layout. Until that scroll is sent, a glide
can't turn another page. The reveal belongs to the list, so switching tasks keeps it in the
sidebar. A failed turn stays put; Retry reveals the requested page only if it lands.

shortcut: card times refresh with each change or visit, not on a timer.

### Tasks in a wide window

From 720 points wide (`tasks::wide`, the window's one breakpoint) the overview lays the same
groups out in columns, under the same search and New task with a "Tasks" heading. Below that, so
at the 520-point minimum, the window shows the panel's list. `tasks::columns` gives the columns
left to right: Needs you, Working and Done always, so a card never moves sideways as another column
empties, and Sleeping last while the overview carries its group. `Column::groups` stacks Earlier
under Done. Above the columns, a tile per column counts every listed task the column would show
(`Column::count` over `Cards::tally`: Done's and Earlier's together), not only this page's. A
column's header counts its own group, so Done's tile reads Earlier's count more than Done's
header, which is intended. A column
card shows its title, its line and its time, and the whole card opens its task, a Needs you one too:
there is no answer in place in columns. While Sleeping is shown, Hide sits on its column and "Hide
sleeping" at the foot.

```mermaid
flowchart LR
    W[the window's content width] --> X{tasks::wide}
    X -- under 720 --> L[the panel's list, All tasks and Next]
    X -- 720 and up --> C[tasks::columns over Cards.groups]
    C --> T[tiles, then Needs you, Working, Done with Earlier, Sleeping]
    X -- 720 and up, a task or New open --> S[the 220-point sidebar]
```

A task or a new task open in a wide window brings in a 220-point sidebar beside the one
conversation: "‹ Overview", then the overview's groups, each task a row with its mark, title and
time (its phase while working), the open one selected. It does what All tasks and Next do, so the
task's head drops their bar and keeps its name, Rename and Delete… and state. The sidebar is a
sibling of the conversation, so showing it never remounts the native field.

shortcut: a working column card leaves out when its run started, which no fact the shell holds
says.

### A task open

Pressing a card other than Needs you, a reply field's **Open the task**, **Next** or **New task**
posts `TasksInput::Open(Open)`. The pump keeps that intent in `Pump.open`; `Runs` alone keeps the
target. shell-core's `tasks::apply` makes the target follow the tab and the intent, and is called on
each Tasks visit's Enter and Leave (a hidden panel leaves) and on each `Open`. It compares
`runs.target()` first, because `select_thread` and `back_to_kumo` each cancel a hold and forget held
texts. A cancelled hold leaves its one gesture cancel owed (`Runs::pending_hold_cancel`);
`Shell::retarget` finishes it through Voice before the rest of the event runs, so the selection
that moved the target can also send. `tasks::reconcile` then runs in every `tasks_settle` while the tab shows, so a link event
that moved the target (a new task named on its first `RunState`, a refusal back to New) moves the
intent with it, and Browse's `select` runs only when the open thread changes. Neither runs while
the target is lent (`Model::lent`: a card's reply, or Carry on from Kumo's chat); its release
applies the intent.

A task that no brain kept was never made. When custody takes its provisional name back (`Told::Moved`
from the task to New: the pair was lost, or the brain turned the turn down), `Model::task_unmade`
moves the intent to New too, whether or not the tab shows. So Tasks never opens a task id the store
doesn't have, or one it gives to another task later.

```mermaid
stateDiagram-v2
    Overview --> Task: a card, Open the task, Next
    Overview --> New: New task
    Task --> Overview: All tasks
    New --> Overview: All tasks, or the tab left while its first message is unnamed
    Task --> New: the brain never kept its first message
    New --> Task: its first RunState names it
    Task --> Task: Next
```

- **One conversation.** The Chat tab's conversation and message box are the ones a task open
  shows. `Model::member` picks Browse, with its own `ChatRows`, while the target is New or the task
  Browse has open, and Kumo's member otherwise, so a task open leaves Kumo's history loaded. Browse's
  history replies, `EventsChanged` and the run handoff reach it as they reach Kumo's. Leaving the
  tab pauses Browse (`Threads::pause`): its list reads stop, and the open task's history stays for
  the return, which reads nothing again. The view shows the conversation once the pump's page reads
  what the box addresses (`caught_up`), so a tab switch never shows the other thread's rows.
- **The header.** All tasks (link), Next: <the first other Needs you card> (link), then the
  task's name with Rename and Delete… on one line, and its state under it (see Rename and delete). Kumo's state word names the open task ("Listening · Clouds deck"), and
  the box reads "Message <task>", or "Start a task" for a new one, whose conversation says what
  it's for until its first message. A task just named has no title until Browse lists it, so its
  head shows no name and the box reads "Start a task" until then.
  New task hands the box the focus once the view addresses New, as the Chat tab's Composer focus
  does. The next target shown spends the press, so one that never reached New (a tab switch
  first, a dropped visit) can't take the focus later.
- **Drafts (M4).** Custody keeps the box's words per slot (Kumo, New, a task): a box that leaves
  parks its words in its slot, and the box that enters next gets them in its takeover, so words
  typed to Kumo never reach a task. New and its task share a slot only when the pump moved between
  them (named, or refused back), not when a switch passed through the overview. A send's clear
  and a refusal's words go to the slot they came from, whichever box shows now: they refill a field
  untouched since the press, or become that slot's Not sent item (custody.md).
- **One field per address.** The native field is keyed by what the box addresses
  (`surface_view::seat`, `typing::field_input`): each move to another target makes the field again, so
  no undo or input-method state crosses targets; custody keeps each address's words apart in its
  slots. The move leaves first (`BoxEditor::hold`): the old field still listens and stays editable
  (`BoxEditor::hears`), and at the next display frame, a turn after that commit, the field is made
  again, read-only until its takeover lands, and the box enters the new slot. So an edit or
  input-method commit the old field hears until then is late words for its own draft, and its Enter
  sends nothing (custody.md, "Late words"). New and the task the pump named from it keep one
  field, and so does a return through the overview to the same target. The new field takes the focus when the old one had it (`auto_focus`), and a move that asks
  for the box (activating Chat, New task) focuses it once that frame's update has rendered
  (`typing::focus_box`). A key the platform delivers only after the field is made again, and an input-method composition not yet committed,
  aren't read back (custody.md, "Not here").
- **Done (M5).** A Done task open on the shown tab is acknowledged with
  `Attention::acknowledge_open` as it opens, as the tab returns to it, and when
  `TaskAttention.completed` names it. The check repeats with each overview change while the task
  shows, so a completion missed while the tab was hidden is acknowledged once Browse lists it on
  return. `Pump.acknowledged` keeps the last queued acknowledgment with its pane and the session
  generation it went on: the same visit and pane showing the same or an older run again sends
  nothing, while a new visit, a reopened task or a reconnected pair may send it again. A queued
  write can be lost before the store applies it, and the store matches thread and run exactly
  and idempotently, so a retry changes nothing when the first one landed.
- **Away.** A task deleted while the tab is away won't open on return.
- **Empty.** With no task to list and no search, the tab shows "No tasks yet", its line and New
  task, centred, with Search hidden; a search that finds nothing keeps Search and its no-match line.
- **Short dock.** Under 360 points tall (`SHORT_HOST`), Search and New task scroll with the cards.
  Crossing that height makes a new Search field: its words stay, but its focus, selection, undo and
  unfinished IME text don't, and the focus goes to the Tasks tab. In a host short for its text size
  (`short_for_text`), a closed card shows one line of its title and at most two of its last message,
  fewer where the list couldn't hold them (`closed_lines`); its accessible name keeps them whole, and
  opening it shows them. Tab depends on this: only cards near the view are mounted, and a focused
  card taller than the view doesn't scroll. A dock of 144 points (720p at 300%) is still too short for
  Tab to reach the first card from New task; the wheel does.

shortcut: the new task's line leaves out the model it starts on until the model picker (N-5). A new
task a hold started isn't owed to `apply`, so leaving it before it is named returns to an empty New.

### One task at a time

Typing to Kumo or a task while another task works asks first: the box's question ("<task> is
working. Sending this stops it.", Not now / Send and stop it) spends one `TaskReplacement`.
Editing the words while it shows tells the pump (`compose::Input::Edited`), which closes a send's
question as Not now does, with the words kept, since it asked about them as they were; a repeat's
and a Carry on's question stay, since they ask about a stopped conversation, not the box.
A hold asks nothing, since it can't show a question: the hold owner's `Facts.warns` says the
host shows the warning, so `voice::owner` keeps the working task in the ticket and begins it
with `begin_warned_screen_hold` (`TaskHoldRecognized`). The peek's second line then reads
"Asking now stops <task> · Esc cancels" while `Runs::hold_replacement` names it; Esc cancels
the hold first, and the task stops only when the brain admits the hold's words. When the system
refuses Esc, a waiting question's Stop button takes that line's place ([Esc that isn't held](shell-composer.md#the-message-box)).

`Runs` records the run a replacement stopped and where its words went (`stopped_by`) once the
brain names the replacing run: a typed turn's first state, or a warned hold's adopted run. A
replacement the brain refused records nothing, and the record goes with the pair. A task open
whose latest run was stopped shows a polite line under its head. The head's block and that line
each keep 8 points under their last row, so the fade along the conversation's top meets the
bar's foot, not its button. The line comes from Browse's row:
"Stopped when you sent to <task>.", "Stopped when you asked in chat." or, for a stop this
connection didn't make, "Stopped before it finished.", with **Carry on**. Carry on posts
`TasksInput::CarryOn`; the pump pins it with `Runs::offer_carry_on` and presses it through custody
on the task's slot (`press_canned`), sending "Carry on." as a new turn in that task, or, while
another task works, opening the box's question with the same `CarryOn` (`Question::Canned`), which
Send and stop it spends. The slot stays reserved until the brain names the run, so the task's box
pressed meanwhile is busy. A refusal, also one the brain gives after the frame ("Not sent. Try
again."), shows under the line, politely, only while the head shows that task stopped on the run that offered
the press (`Stopped::refused`), and goes once the brain names the run of a Carry on that went;
no box is told and nothing comes back to one: `Runs::carry_on` forgets the sent words. The button is spent once
per projection and hands the focus to the box. The peek's warning goes as soon as the task it
names stops working (`Chat::hold_stops` checks `hold_warning`).

### Kumo's line when its turn stopped a task

When the user's turn in Kumo's chat stops a working task, the brain stores a `task_stopped` note
there ([ipc.md](ipc.md)), which shell-core maps to `Notice::TaskStopped`. Its row reads
"<task> stopped so I could answer." and, only while the task still waits on that stop, "It's
waiting in Tasks." with **Carry on** (`Chat::stopped_row`, drawn by `chat_view/row.rs`).
- **The name** is the task's title now, from the rows that name a task in the chat
  (`Model::task_rows`: Kumo's own list, then Browse's), so a rename shows the new name. With no
  row (before the list lands, past the list's first page, or once the task is deleted, which
  `thread_deleted` drops from both lists) it reads "A task stopped so I could answer." with no
  button. The box's question names the working task from the same rows (`working_name`), so it
  is named in Kumo's chat too while a note keeps the list read.
- **Waiting** needs Kumo's current row of the task (`Threads::current_row`: read on this pair by
  a list read sent after the task's last run state) whose latest run is the note's run,
  interrupted. A run state moves only its own thread's row, so Kumo's own answer leaves the line
  as it is, and a row a run state may have moved never offers Carry on.
- **Reads.** Kumo's chat (`View::Chat`) reads the thread list only while its loaded history holds
  a `task_stopped` note: one first page when the note loads, then one more after each run state
  or `ThreadsChanged`, one at a time, since a read in flight earns at most one more. With no note
  it reads none. Only the first page is read, so a task past it reads unnamed.
- **Carry on** is named "Carry on <task>" for a screen reader when the task is named. Its press
  hands the focus to the box and posts `chat::Input::CarryOn(event)`. The pump lends input's
  target to the task (`Shell::lend_task`, the lend a Needs you card's reply uses), finishing the
  hold that switch cancels before the press is dispatched, then pins and sends
  "Carry on." as the open task's Carry on does, asking first while another task works. A hold
  while it is lent goes to the task, as for a card's reply, but the conversation stays Kumo's:
  `on_task` shows Browse's task only while input is its own, so a task left open in Tasks doesn't
  take over. The lend ends in `tasks_settle` once no turn to the task is owed and no question
  about it is open, and input follows the tab again. A press once the task moved on sends nothing.
  A refusal, a press while the first one goes included, shows under the note
  (`StoppedRow::refused`) and nowhere else, only while the note still offers Carry on, and goes once
  the brain names the run of the Carry on that went.

### Rename and delete

Nothing new crosses the pipe: the pump drives the brain's existing `DeleteThread`,
`ThreadDeleted` and `ThreadOp::Rename` through the rules shell-core already keeps (`shell/chat/edits.rs`).

`Threads::renamed` records a task rename only once the link queues it and leaves the displayed
title unchanged until a list reply. When a page ends that record, and why a Save on an
unconfirmed task is always sent, is in [Labels and inline rename](panels.md#labels-and-inline-rename).

| State | Owner |
|---|---|
| Delete slots, the fence on a deleted task's runs, input leaving it | `Runs` |
| Each confirmed delete until the brain answers, resent once per connection | `LinkHandle` |
| The connection whose scenes were heard, the retry wake, the refused task | `tasks::Pump` |
| A card's `Pending` and `deletes_full` | `Cards`, projected by `tasks::overview` |
| The open Delete… question (one per host), the rename editor and its words | `TasksState` (view) |

- **Delete… asks first.** The open task's Delete…, or a refused card's Try again, opens the
  question (`ui::question`: Cancel first and focused). Delete takes the question before it posts
  `TasksInput::Delete`, so a second press finds nothing. The pump admits it only from the shown
  Tasks visit, for a listed task, and `Runs::confirm_delete` refuses a full table or a task already
  holding a slot, so a stale or repeated press changes nothing. The confirm retires only a hold on
  that task (custody's `retire_on`, carried out as in [custody.md](custody.md#the-pump)), takes a
  slot (input on that task returns to Kumo, so the tab follows to the overview), and the link holds
  the delete without cancelling another task's hold (`LinkHandle::hold_delete`).
- **When it goes.** Held deletes go once the connection's `ScenesV1` (or legacy `Scenes`) is
  heard, so the brain's removal of the task's scenes follows a known membership; a full control
  queue retries 250 ms later on the pump's wake. A new connection resends what's unanswered.
  Browse's list waits for the answer for at most `DELETE_HOLD` (20 s [guess]) after the send on
  that connection; then a wake reads it again and the Deleting card stays from the rows read.
- **The answer.** Hidden or Removed: `Runs` fences the task's runs and returns held credit, the
  link settles the delete, Browse drops the task and the drawing owner drops a replacement it was
  waiting for. NotHidden: the card says "Couldn't delete the task. It's still here; try again."
  with Try again, which asks again; its page is read again and nothing else comes back (input stays
  with Kumo, no draft returns). The next confirmed delete clears the refusal.
- **While it waits.** The card reads Deleting… and can't open; with all four slots held, Delete…
  is disabled with "Wait for the other deletes to finish." under the name. The card's delete line
  and the header's note are polite live regions, and the card's accessible name carries them.
- **Focus.** The confirm takes away the control that asked (the header, or Try again), so the
  focus moves to the Tasks tab on the next frame.
- **Focus when a part goes.** `ui::focus::keep_focus` hands the focus on
  when a part is removed with it inside, and only then: a Needs you card's reply (sent, or its
  card leaving), the list or the board, the sidebar and the head's All tasks bar as the window
  crosses 720 points (to the Tasks tab, `focus::Home`, which each host provides where it mounts
  its header), and the one-task question (to its field). It keeps whether the focus is in the part
  with the part's `on_focus_in` and `on_focus_out`, which the core fires on Windows for views and
  fields, since the platform reports a focused view's focus and clears it when the view is
  removed. It reads that as the condition turns false, before the commit that removes the part
  (the part's own focus-out comes after), and moves the focus a frame later. The part's owner,
  not its visibility effect, owns that pending handoff: a remount doesn't cancel it, and a
  visibility pulse that leaves the same part mounted doesn't move focus. Focus already elsewhere
  when the part goes, such as Search or the message box, never moves. The reply's part belongs to the
  overview, not its card: a page that drops the card drops the card's watch with it, so the
  overview watches the one open reply, and `TasksState::show` closes a reply whose card left
  Needs you, so it doesn't reopen and take the focus if the card comes back. The message box's
  screen button and chip use `hand_on_focus` instead: the field is always mounted, so it takes the
  focus in the same update, through `if_focus_unclaimed`, and never from a control that took it first.
- **Rename in place.** Rename swaps the name for a field, focused with its words selected, with
  Save and Cancel. Enter or Save posts `TasksInput::Rename`; the pump checks it with
  `Threads::prepare_rename` (the brain's own `ThreadTitle` rule: not blank, at most 80 characters,
  one line; titles needn't be unique) and answers `Next::Renamed`. No reason closes the editor and
  hands Rename the focus: the rename went, or nothing changed. A reason keeps it open with the text
  under the field in a polite live region: the title's rule, offline, or a full control queue. In
  a short dock the heading stays where it is while the field is open, and the field is revealed as
  it opens, with room above it for its focus ring. The
  brain doesn't answer a rename; Browse reads its list again until the new title shows.

```mermaid
sequenceDiagram
    participant V as Tasks view
    participant P as Pump
    participant L as Link
    participant B as Brain
    V->>V: Delete… asks (Cancel focused)
    V->>P: Delete(task)
    P->>P: Runs::confirm_delete (slot, back to Kumo)
    P->>L: delete(task), sent after this connection's scenes
    L->>B: DeleteThread
    B-->>P: ThreadDeleted(Hidden, Removed or NotHidden)
    P->>P: fence and settle; drop the task, or mark it refused
    P-->>V: Cards (Deleting…, gone, or the refusal with Try again)
```

shortcut: Esc doesn't close the rename editor yet (Cancel does); the shared Esc order's
`Panel::Rename` step comes when NativeShell's Esc reads the editor.
