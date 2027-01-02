# Input custody

`kumochi_shell_core::custody` owns the user's unsent words: which conversation they are for, who holds
them, and when a press may send them. It is plain state with no I/O and no UI type, so every rule is
unit-tested. The NativeShell pump keeps one `Custody` beside `Runs` ("The pump" below); each host's message box
is an editor on it (`BoxEditor`).
A sent turn's words live in its claim, not in `Runs`, so only custody's own rules decide whether they
come home (runs.md, "Claimed turns").

Custody lives on the pump; editors live on the UI thread. Nothing here assumes the two run in one step:
every write custody issues is answered by the editor, and every event the editor posts carries where its
field stood when it was made.

## Identities

| Identity | Minted by | Rule |
|---|---|---|
| `SlotKey` (`Kumo`, `Task(thread)`, `New(NewId)`) | the pump, `new_draft` | One per conversation. Selection never changes it; only a run's name (`New` → `Task`) or its rollback does, and custody reports each as `Told::Moved`. |
| `EditorId` | the view, at mount | One mounted editor: a host's box, or one card's reply field. |
| `Gen` | custody | A slot's draft generation: a handoff that counted edits and every write but a takeover mint one; a takeover keeps the slot's. |
| `WriteId` | custody | One write to one field, answered once. |
| `Source { editor, basis, edits }` | the view, when the event is made | Every press, confirmation, restore, answer and handoff carries it. An event whose editor no longer writes the slot, whose basis isn't the generation it last answered for, or which counts fewer edits than one already seen is stale. |
| `Pane` | custody, when the intent changes and on delete | A mount projected under an older pane is stale. |
| `Permit` | custody, on a press that may send | Reserves its slot until `sent` or `unsent`. |

## Who holds the words

One holder at a time:
- a mounted editor's field holds the live draft of its slot;
- the slot holds them while no editor is mounted (`parked`), and holds the one unsent item;
- a sent turn's claim holds its words until the brain says whether it kept the turn. Esc, Stop and a newer
  send don't drop them; a delete, a clear and an erase do. A hold's claim holds what the brain heard of it
  by the same rules, whatever ended the hold.

| Move | Transition |
|---|---|
| parked → editor | `enter` returns `Entered::Took { write, source }`, the takeover with the parked words |
| editor → parked | `leave(source, words)`: the field's final snapshot, always kept; with `source.edits > 0` the generation moves, even for an empty snapshot |
| editor → editor | `enter` while another editor writes returns `Deferred { writer, source }`; that editor's `leave` returns the takeover `Write` |
| left field → parked or taker | `late(source, words, typed)`: the whole field of an editor that left, edited since; see "Late words" below |
| editor → claim | `press` returns a `Permit`; `sent(permit, turn, words)` once Link accepted the frame returns the clear |
| claim → home | `heard` and `lost`, through the home rule below |

### The write handshake

Every `Write` has an id. Without `if_at` (a takeover) the editor applies it; with `if_at: Some(source)`
only while its field is still exactly at that source. Either way it answers `answered(id, Applied(source))`
or `answered(id, Declined(source))` once; overlapping late words get `Conflict(source)` instead.
The answer precedes any later press or leave. A slot has at most one write
in flight, and until its answer nothing the writer sends is current.

A takeover's words stay the slot's until it is applied. An editor that unmounts before its takeover reaches
it leaves with the `source` its `Entered` gave it and never answers that write; a takeover still unanswered
at the leave, or declined, never reached the field, so the leave parks its words ahead of the snapshot.
Such a leave hands back an empty field and changes no draft, so it moves no generation: a refused turn
from that slot still finds it untouched and refills it.

`Applied` means the box's draft holds the write's words at that source. A takeover makes a read-only
box editable and goes to its field at the next mount. A conditional change to a mounted field is
instead **staged**: `BoxEditor` keeps the request, its proposed text and its answer until the field
shows the stamp. An edit is still on the old words until then. NativeShell drops an app's value as stale
when the user typed since the engine last saw the field, so a key typed in that gap leaves the field
showing its older text plus the key. So the field says which write it shows: each value carries the
box's stamp (`StampedValue`), a new stamp reaches the field even with unchanged words, and every edit
reports the stamp the field showed when it was made (`StampedEdit`). The box remembers the words each
stamp showed, a write's until the field reports an edit under it and that edit's text after, so an
edit made on an older stamp is merged: the field's change to those words goes onto the draft as one
edit, and the box sends the draft again under a new stamp. Every later edit under that stamp is merged
from the same two texts again, the words it showed and the draft the first was merged onto, until a
write sets the draft, so a Backspace or a composition step never moves the written words. The
write's words and the keys both stay,
once each and in order, whether a takeover's, a late write's, a clear's or a fill's: where both
changed the same place the write's words come first, and elsewhere each keeps its place. A box still
waiting for its takeover holds such edits and merges them onto the takeover's words when it lands.
Enter made on an older stamp sends nothing, since the field doesn't show the draft yet. Without the
stamp a move back to the dock on the Windows desk, with keys 22 to 39 ms after the click, turned a
takeover of words the window had shown (`kumo abc`) into the dock's older field plus the keys
(`kumo adef`); with a drop and re-send in its place, keys typed at once kept only the first
(`kumo abcd`) (OSC-939).

**What an edit replaced.** Two edits can leave the same text: typing `apple` over a sent `a`
and adding `pple` after it both leave `apple`, and typing `a` over `a` leaves the text as it
was. So an edit can also say the range of the text before it that it replaced, in UTF-16 units,
and how much it put there (`StampedEdit::splice`). From each source it sends from, the box
follows what the edits since made of the words it held there (`Sent`): still whole at the start
of the field, every one replaced, or neither, which is words changed in part and words after an
edit that gave no range. Words an edit showed replaced stay so: a later edit with no range
never undoes it. The box checks an edit's range against the two texts and ignores one
that isn't the edit between them. An edit that puts the same words over a range counts as an
edit. A composition's edits reach the draft as one, with the one range that covers them; that
range is checked against the text before and after the composition, not each step. Where one of
a composition's edits gives no range and the one beside it does, the two can't join, so the
draft takes what came before as an edit of its own, there, and the rest is counted from it. Neither desktop's field
reports a range for a composition, committed or cancelled, so a clear that lands after a commit
declines and the sent words stay in the box with the new ones: the text can't tell words added
after the sent ones from words composed over them, and the words a composition showed last
need not be what it put in. The box
keeps a record for each of the last sixteen sources it sent from until a write lands (a press
custody refuses never hears of a clear, so the oldest goes first), which changes the words under
every range and ends them, all but the records of sent words already replaced: those are gone
from the field whatever a write brings. An erase is known apart from the ranges, as before them: the source
of the last edit that emptied the field, which a write doesn't end. Both desktops' fields say
the ranges they are sure of (shell-nsh.md, "The NativeShell pin"). After an edit that says none
the clear declines.

Shortcut: when the field and a write changed the same words, the write's stand and the field's
change is lost; merge within the words if that bites. The box remembers its last eight writes'
words the field hasn't reported on, and an edit on an older one is sent the draft again unmerged.

An edit made on the words a box left with, while it is gone or has entered another conversation, is
late words for the draft it left (below), and the box's own field is sent its words again. An edit under any stamp from before the box
entered its current conversation, the box's re-sends of the words it left included, never reaches
that conversation's draft: a box can enter another slot while such a key is already on its way. A field is made
again for each conversation, and a new field gets the box's stamp with its first value even while its
words are empty, so its first key is made on the newest write; a box's stamps start at 1, and 0 is a
plain value's.

**Input methods.** A composition holds the request, not an answer or a precomputed replacement.
The box counts only the last text at composition end, not marked intermediates. A cancelled mark
may have no edit. Then it decides the request on the actual draft. Even if the native composition
started before the editor heard about it, the field rejects the staged stamp after the composition
ends. An intervening edit or mark makes the editor reconsider the request; only an accepted stamp
installs the proposed text. A fill that no longer fits stays behind Restore. A clear is decided
on what the composition left: after a commit it declines, so the sent words can stay in the box. A stale result cannot settle another attempt.

The dock, window and reply fields share this rule. A lost link does not own the field's answer.
On leave or teardown the editor cancels any delivery not already claimed by the native field,
settles it once and only then hands off its snapshot. If the native field already claimed the
stamp but its event is still queued, the snapshot includes that write. A clear the field never
showed is decided on the draft the box leaves with, since its words went: a new task's name can make
its field again before the New box showed the clear. Any other write goes back to custody. The old
field still shows the sent words, so its late text comes without them by the rule any clear uses:
off while they're whole at the start, kept with the rest where an edit changed them or gave no range,
as a composition gives none. That can last as long as the composition does. No key is lost.

~~~mermaid
sequenceDiagram
  participant P as Pump (custody)
  participant V as View (editor)
  P->>V: Write { id, if_at, words }
  Note over V: applies only at exactly if_at
  V->>P: answered(id, Applied(source) or Declined(source))
  Note over P: Applied: the slot takes the write's generation; an item it carried is spent
  Note over P: Declined: nothing moves; an item it carried stays
~~~

- **A leave never loses words.** The writer's final snapshot is parked. At exactly the source of the write
  in flight, the snapshot is what that write replaces, so what the write makes is parked instead: a send's
  clear parks nothing (the claim holds those words) and leaves any returned item where it is; a carrying
  write parks the item's words. At exactly a waiting permit's source, the snapshot is the words being sent:
  the permit holds them, `sent` spends them and `unsent` brings them home.
- **A withdrawn write is put back.** Main clear drops an item even while a write carries it to a field. If
  that write lands anyway, its `Applied` answer returns a resync write that puts back what the field held
  before. Declined, nothing changes. Erase and a delete instead forget every editor on what they clear, so
  no answer is heard; the view mounts again, and the takeover replaces the field.
- **A declined clear blocks an immediate resend.** The box's clear takes just the sent words off a field
  typed on after them and keeps the rest, and a draft that replaced every sent word stays whole as new
  words. It declines when an edit changed part of them or put words before them. Then the sent words
  stay in the field: until the user's next
  edit, a press there is `Kept(Sent)` and Restore waits; this follows the words into another editor
  through `leave`. The field still shows them, so a send after that edit repeats them (shortcut: custody
  can't see the text; upgrade if a repeat after such an edit bites). A pictured
  send works the same way: when Link takes the frame the clear goes to the pressing field even if it was
  typed in meanwhile, and its answer decides. Where no clear can go (the field left, or another write is
  in flight), whatever the slot holds is marked as holding sent words. Custody can't see the text, so a
  field edited before it declined still counts as holding them until its next edit.

~~~mermaid
stateDiagram-v2
  [*] --> Parked: enter makes the slot
  Parked --> Field: enter (Took)
  Field --> Parked: leave (final snapshot)
  Field --> Field: enter elsewhere, Deferred, then leave hands over
  Field --> Reserved: press (Permit)
  Reserved --> Field: unsent (Link refused)
  Reserved --> Claimed: sent
  Claimed --> Field: refused, never kept or pair lost, untouched spent generation, write applied
  Claimed --> Item: refused, never kept or pair lost, field moved on
  Claimed --> Parked: refused, untouched, no editor mounted
  Item --> Field: restore, write applied
  Claimed --> [*]: kept, answering, done, delete, main clear, erase
  Item --> [*]: delete, main clear, erase
~~~

### Late words

A field that stays mounted can still hear a key after its editor leaves: a pane change that enters the
same slot again, a hand-over to another host, a card's pane, a field about to be made again. So while
the field still shows the words it left with, it stays editable (`BoxEditor::hears`): a native field
made read-only would drop those keys before anyone saw them. Once the editor enters again its field is
emptied, so it is read-only until its takeover lands; a key typed there would replace the draft it
left. A key the platform queued before that read-only landed still arrives, and is held for the
takeover's words. When none comes, as the entry is refused or the box leaves before its answer, what it
held goes once to the draft the field left, as late words (OSC-2182). Only an edit of the words it left
counts, also when the box sent them again under a new stamp; a key on the field the entry emptied is
dropped. Limit: after the other box handed the draft over, the slot takes late words from that one only,
so what this one held is lost if it leaves again before its takeover lands. The editor keeps the source
it left at and posts each late edit as `late(source, words, typed)`, its whole field with `source.edits`
one higher per edit. Its own draft doesn't change, and a late Enter sends nothing.
`typed` says which keys came first: `Before` the taker's own from the leave on, `After` them once the
field's host opens again (`BoxEditor::reopened`), as a dock that Chat comes back to hears keys before its
box has the draft.

The slot remembers its last writer's leave and the generation that leave left it at, but only when the
leave parked that field's own snapshot. A leave at a write's source parks what that write makes (a
clear's nothing, a carrying write's item), and one at a waiting permit's source hands the words to the
permit; then the field's text isn't the draft, so the slot keeps no record and takes no late words. The
exception is a late write's source on a field typed on since: late words merge only in the field, so
its own snapshot is parked and recorded, and the late write's words are lost. It takes late words
only from the recorded source, with more edits than any it took, while it still stands at that
generation:

- with no writer, they replace the parked words and move the generation;
- while the takeover of those words is still out, they replace its words, and once it is applied a
  late write conditional on the taker's fresh source follows;
- while a late write is out, they wait for its answer, the newest whole field only: applied, they
  follow it as the next late write; on conflict, the newest whole version waits behind Restore;
- once the taker applied its takeover, a late write goes out at once, unless a press waits to send:
  merged in, the late words would bring back the sent ones, so they're dropped.

A write marked `late` lands on a taker still at the generation its source names, typed on since or
not: the box merges the late words onto its draft from the words of the write it applied there, as it
merges an old-stamp edit. When both changed the same words it reports a conflict: the taker's text
stays in place and the slot keeps the other version as an unsent item. When both only added words at
the same place, the write's `typed` orders them: a key from before the move goes in front of what the
taker typed there, however late it arrives (OSC-2172: "0069 0070" read "006 00970"), and a returning
dock's key goes behind. A late write waits for a composition in the taker's field to end. Limit: the
newest key speaks for a whole late write, so when one from before the move and one from after the
return wait for the same answer, both go behind. A stale generation is simply declined.
A successful join carries its splice so the native editor can keep the selection on the
same letters. A caret where late words only go in ends past them, so the next key follows them:
the field they were typed in had the keyboard first (OSC-2171: a key 5 ms after the click that
moved Chat to its window read 13 places late). A selection that ends there doesn't grow to take
them, and a caret in front of words they replace stays in front. The join finds each side's place
by comparing texts, so it can't tell a letter typed in front of the same letter from one typed
behind it, and what the other side typed at that letter's end can then split the pair. It answers
where its
field then stands, so the next late write names that. Each applied late write moves the generation the
next late edit waits on. Anything else changes nothing: a later send, write or leave moves the slot
past the leave. So late words never reach another conversation's draft, never replace newer typing, and
never bring back sent words or replace words coming home. A key the taker typed before the late write
showed in its field is made on an older stamp, so it joins the late words ("The write handshake").
Shortcuts: keys typed while another write is out or a press waits, after a leave that kept no record,
or in a late write a taker that typed leaves before applying, are lost; queue or merge them if that
bites.

~~~mermaid
sequenceDiagram
  participant A as Dock field (left)
  participant P as Pump (custody)
  participant B as Window field (took)
  A->>P: leave(source, "hello")
  P->>B: Write (takeover, "hello")
  A->>P: late(source + 1 edit, "hello, late")
  Note over P: the leave's source, newer, slot still where the leave left it
  B->>P: answered(Applied(fresh))
  P->>B: Write { if_at: fresh, "hello, late" }
  Note over B: merged onto what it typed since its takeover
~~~

A move to another conversation makes NativeShell's field again (`BoxState::seat`), and NativeShell
drops a field's listeners at the render that replaces it. So the box leaves first: in the update that
moves, its editor leaves while the old field still listens and still takes keys, and only at the
next display frame, a turn of the engine after that commit, is the field made again, with the
editor entering the new slot and taking the focus (`typing::field`, `typing::focus_box`). A key the
old field hears until then is late words for the draft it left.

Reopening a dock is different from leaving an active box: keys on arrival belong to the chosen
landing, not the editor retained by the hidden dock. Until the admitted box shows that slot, only
stamped words already belonging to it can be edited. A landing without a composer keeps the old
box read-only. The opening's stamp floor also keeps keys already queued for the other draft from
becoming late words or a send after the dock is shown.

~~~mermaid
sequenceDiagram
  participant F as Old field
  participant E as BoxEditor
  participant P as Pump (custody)
  Note over F,E: update 1: the move
  E->>P: leave(source, words)
  Note over F: still listening and editable
  F->>E: key queued before the next frame
  E->>P: late(source + 1 edit, words)
  Note over F,E: next display frame (a later turn): field made again
  E->>P: enter(new slot)
~~~

A key the platform delivers only after the field is made again reaches the new field, which is read-only
until its takeover lands, so it is dropped and never written anywhere. Shortcut: on a tab switch the
Windows desk lost one only when keys shared an input batch with the click, and none at any delay from
0 ms up. A key that reaches the field before it turns read-only is held and merged onto the
takeover's words ("The write handshake"). Upgrade: let a waiting field take keys, which the box
already merges.

### The view's duties

- Answer every write a mounted editor gets once, in order, before any later event from that editor.
- Post `leave` with the field's final snapshot whenever an editor stops writing: on unmount, and when asked
  to hand over. NativeShell disposes what a view made before its cleanups run, so the box keeps its editor's
  state under its own owner and lets it go only after leaving (`BoxEditor::unmount`). `Entered::Deferred { writer, source }` names the editor to ask; if it stays mounted it
  enters again and waits behind the newer one. Several waiting editors take over newest first, so none is
  orphaned. An editor that just took a slot, or waits for one, is read-only until its takeover write
  arrives, and leaves with its `Entered` source if it unmounts first.
- Return every `Permit` through `sent` (Link took the frame) or `unsent` (Link refused it); the slot can't
  start another send until then. A lost pair releases its permits as refused, and a later `sent` or
  `unsent` for one changes nothing.
- After erase or a delete, mount again: those vetoes forget every editor on what they cleared.
- Show every write that sets the field's words, even when they are empty or unchanged: an editor
  that took over must not leave a late edit it refused on screen under its own draft. Send each write
  with its stamp, take an edit made on the newest one, merge one made on an older one from the words
  that stamp showed, and send the draft again over it. Take Enter only on the newest stamp.
- Post an edit a field hears after its editor left as `late`, from the source it left at with one more
  edit each time, until a write lands; change nothing of the field's own draft.
- Apply a conditional write only while the field is still at its source. A late one also lands on a
  field typed on since at the same generation, merged from the words of the write applied there. A
  box's clear also lands on a field typed on since the press, by what its edits made of the sent
  words ("The write handshake"): replaced or erased, the new draft stays whole; still whole at the
  start, the clear takes them off and keeps the rest; changed in part, or with no word of what
  the edits replaced (one gave no range, a write landed since, or the press's record is gone),
  it declines and the box keeps every word. That may repeat words already sent, which is
  accepted; it never loses new ones (sent `a`, retyped as `apple`, once kept `pple`).
- Post a `Resume` for a `Ticket` only from the editor that pressed, with its current source and words.
- Every `enter` is answered. The pump answers one for a visit that isn't current as `Stale`, and the view
  answers one it has no visit to post with the same way; a refused box enters again as its host's next visit
  begins.
- Restore posts the field's words with its source; custody puts the item first and the field after it.
  NativeShell shows the item's notice and Restore under the box (`typing::held_row`).

## Pressing

A press is decided once, from the editor's own slot and fresh `Facts`:

| Check | Result |
|---|---|
| the editor isn't the slot's writer, a write to it is in flight, its source isn't current, or the slot isn't where the user is looking (the box: the intent's slot; a card: the overview, with its task under Needs you) | `Stale`: nothing changes, the words stay in the field |
| no pair, or Kumo with no main thread | `Kept(Offline)` |
| nothing is connected that could answer (`Facts::connected`), and no model on this computer is saved | `Kept(NoModel)` |
| the slot holds an unsent item | `Kept(Held)`: restore it first |
| the field still holds sent words its clear didn't reach | `Kept(Sent)` |
| the words were for the model on this computer and `Facts::to` is a cloud model the user hasn't sent them on to | `Reminded(Reminder)`: nothing goes, the words stay, and the box says whose they were ("Words for the model on this computer") |
| the same words, while it isn't known who would get them | `Kept(Changed)` |
| a permit is out for the slot, or it has a turn the brain hasn't named | `Kept(Busy)` |
| the pair waits for `TextReady` | `Waiting`; `heard(Ready)` returns a `Ticket` the editor posts back behind its queued events, and `resume` decides it again as a press |
| another task works | `Asked(Offer)`; `confirm` answers exactly that offer once, from the same source, pair, turn and working run |
| otherwise | `Send(Permit)` |

One pending intent exists in the whole shell. A fresh press, its editor's `leave`, another editor entering
its slot or its host, and a lost pair end it; `withdraw` (Esc, a committed main clear) ends one
waiting for its pair, whatever its slot, and leaves a question's for its own answer. `withdraw_of` (the box's Stop) ends only the intent it names. An edit doesn't end it, but leaves it unusable: a
confirmation or resume needs the exact source the intent was made at, so its ticket is `Stale`. `intent(shown)` doesn't: an offer outlives a move of the intent (Open
New, then confirm the still-visible card question), and a resume rechecks where it goes. `resume` and
`confirm` both take what the press is now (`Kind`): one whose screen check or attached image went, or
came, since it was made is `Kept(Changed)`, never sent as the other kind. `withdraw_slot` ends a
field's waiting or asking press when its slot's image comes, goes or changes; a canned press stays.

The line that says why shows only with the draft it was about (`BoxTold::Kept` names its slot), and an
edit there ends it; each draft keeps its own. `Offline` and `NoModel` also end by themselves: the pump
takes the line back (`BoxTold::Over`) once the pair is back or a model can answer. The words stay, and
nothing is sent.

**Canned presses.** Carry on and a repeat send a control's own words, not a field's: `press_canned(slot,
facts)` decides them with no source, so no `addressed` check (the pump checks the control's own visit),
and an unsent item or sent words in the slot's field don't hold them. They reach `Offline`, `NoModel`, `Busy`,
`Waiting`, `Asked` and `Send` like any press, and a sent one reserves its slot until the brain names its
run. `confirm_canned` and `decline_canned` answer the offer by its id alone, and a waiting one is decided
again by `resume_canned` with the ticket `heard(Ready)` returns. A refusal shows on its control, except
`NoModel`: the box of the conversation that shows the control says it, since that line is read out and
brings the card with **Open Connections** into view, and the box's draft stays.

**Words for the model on this computer.** A slot remembers when its draft or its unsent item holds words
that were for the local model, so they never follow a changed model to a cloud one by themselves:
- `Reader::of` says who a press goes to now, from the brain's committed answers: `Local`, `Cloud` with its
  connection and model, or `Unknown` while an answer or a write is outstanding. A pick of the local model is
  `Local` from the moment it's made, since the brain checks such a send again. A card's task is read from
  its row (`Reader::of_row`).
- A plain turn or a confirmed replacement whose reader is `Local` goes as `LocalText`
  ([ipc](ipc.md)). Settings and turns come on different pipes, so the brain may take a switch to a cloud
  model first; it then refuses the turn with `LocalUnsent`, and the words come home as local ones.
- Words sent on under the line go as `LocalText` too, naming that cloud model (`Audience::SentOn`), so the
  brain refuses them for any other. With a picture, its `ScreenChoice` names that model instead, and an
  attached image goes only when it's for the very model the words may go to. That yes is for one send: if
  it comes home, the words are the local model's again and the next press gets the line, for the same model
  too.
- A claim records whether the local model may have had its words, and every way home keeps that: the field,
  a parked draft, the item and Restore, a lost pair, and a hold's words. `End::UnkeptLocal` marks them always,
  since only the local server fails so. An unknown reader counts as local while a default could be.
- A late edit keeps the local mark of the field it came from, even if the new writer emptied its
  field before the edit arrived. This holds both for a join and for words kept behind Restore.
  It also keeps the mark of sent words the field's last clear took, since a field that never showed that
  clear can bring them back. So a late edit after a local send may show the line for words that are only
  the person's own; it never goes without the line when it holds the sent ones.
  A press blocked during composition or native delivery leaves the reminder in place.
- A press waiting for its pair or its question marks its words too, and `goes(permit, to)` is asked just
  before each frame is written, so a default changed in between sends nothing. The permit keeps whose its
  words were, and the model the user sent them on to, from the press: emptying, retyping or leaving the
  field meanwhile changes only the draft.
- `Reminded` carries a `Reminder`, and the box shows "You wrote this for the model on this computer. Press
  Send again to send it to …". Only a press that carries that line back (`press_under`) for that same model
  sends the words; a different model brings a new line.
- The brain keeps words sent on as local ones until a request carrying them may have written some of
  itself to that model ([store](store.md#who-a-run-is-for)). Try again and Ask again on a turn that isn't the cloud's
  (`Mine::for_local`) follow the same rule outside the box: the first press sends nothing and the row
  names the model that would get the words now, and only a press under that name sends them, as
  `RepeatSentOn`. Another model gets a line of its own.
- Edits keep the mark. An emptied field ends it (`emptied`), as does the clear of a sent one.

```mermaid
stateDiagram-v2
  [*] --> Local: words for the local model come home, or wait
  Local --> Told: press for a cloud model, nothing sent
  Told --> Told: an edit, or another model (a new line)
  Told --> Sent: press under that model's line
  Local --> Sent: press for the local model
  Local --> [*]: the field is emptied
  Told --> [*]: the field is emptied
```

NativeShell's `BoxEditor` keeps the line and posts `PressAgain` with it. Only a separate press answers it: a
click on Send, or an Enter let go and pressed again. A field reports a held Enter's repeats as presses, so
under the line its Enter answers nothing (`submitted`), and a window key bound while the line shows over the
focused field (`answers`), which drops a held key's repeats, takes the new press.

**One un-named turn per slot.** Ordinary turns don't wait for the previous run: once the brain takes a
turn it refuses it or names its run in the same step. But taking it can wait past a round trip, behind
scene-store write debt, sixteen ending runs, queued data over its cap, registration or a typed picture, so
no time bound is promised. Until the brain names the slot's turn, a second press there shows "Still
answering…". Once it is named or stopped, a newer send from the same slot goes, and the earlier turn's
claim keeps its words until the brain's word on it, so a slot can have several claims. Words that then come
home find the field moved on and wait behind Restore.

### A new task's link

A New draft can be linked to an app, by the app's name alone ([ipc](ipc.md#the-app-a-task-is-linked-to)).
`Boxes` (`shell-nsh/src/shell/chat/boxed.rs`) keeps the link beside custody, keyed by the draft's
`SlotKey`. A double tap while Kumo sits on an app sets it ([kumo](kumo.md#the-seat)), which waits behind
`PULL_ENABLED`.

- **The box shows what will go.** "Linked to Notes" and **Remove link** sit over the box while its next
  words would carry the link. Only a New draft has one, and a second app replaces the first.
- **It goes with the words, and comes back with them.** A sent link leaves the box. It shows again only
  if those words come home, refused or rolled back from a named task. Nothing comes home from a deleted
  task or after an erase, so neither does the link.
- **A hold with no box showing takes none.** Once the panel or window that showed New closes, or the window
  is minimized, input is for Kumo's chat, and so is a hold. The link stays on New. A window open on New
  counts as showing even while another app covers it or it is on another desktop.
- **A hold takes it as its keys come up**, so a link removed or replaced while the hold listens is what
  counts. The box hides it from then on. It's the draft's again if the hold ends before a run is named, or
  if its words come home after.
- **Setting one takes a waiting send back**, since it was pressed before the box showed the link. Removing
  one doesn't: the send goes on without it.
- **One set after the words went is for the next new task.** Until a run is named, New still shows the
  draft they left. When that draft becomes the task, the link moves to a New draft of its own, ahead of any
  that waits. If those words come home after all, they come without the link they went with.
- A New draft that holds only a link isn't empty, so a draft that comes back waits behind it. Once New's
  draft is empty and its box has left, the next one that waits shows (`Boxes::show_new`). An open box keeps
  its draft, since custody hears of a field's edits only as it presses, answers or leaves.
- **A sent link stays in memory** until its draft sends again, an erase or quitting, also once its task is
  deleted: one app name for each linked task, never logged or stored by the shell.

### Attached images

The images that will go with a conversation's next typed message, up to `MAX_IMAGES` in the order they
were added, are `attach::Attachments` (`shell-core/src/attach/pending.rs`), beside custody and keyed by
the same `SlotKey`. NativeShell's message box draws them ([shell-nsh.md](shell-nsh.md), "The box's
images"). Each image goes through these states:

~~~mermaid
stateDiagram-v2
  [*] --> Preparing: its file is picked, alone or with others
  Preparing --> Ready: sealed
  Preparing --> Failed: refused
  Failed --> Preparing: Choose an image, in its place
  Failed --> [*]: Continue without it
  Ready --> [*]: taken by its send, with the others
  Preparing --> [*]: removed
  Ready --> [*]: removed
~~~

One that fails leaves the others, and nothing goes until it's replaced or left out. When a
conversation's images are no longer backed, or an attached send's words come home, one line takes the
whole set's place until the user chooses again or goes on without them.

A conversation's images share one binding, so they can never go to two recipients. It is what the
first was picked for: the pair, the link's `account_revision`, the saved
Anthropic key's revision when they go to that key, and the model (connection and slug). Every settle,
press and write checks it against a fresh `Context`:

| Now | The images | A press |
|---|---|---|
| the same pair, account and model | all ready | `Attached` |
| its own file window is open | as they were | kept: finish choosing, also without an image |
| the model is unanswered, a default write is out, no catalog lists it, the brain hasn't said whether it takes an image, its account is changing or its key unconfirmed, or another conversation shows | kept | kept: not ready |
| another model, none, or one that takes no image | wiped, with a line | kept: choose |
| another pair, or none | wiped, with a line | kept: choose |
| `account_revision` moved | every conversation's wiped, with a line | kept: choose |
| a check found another Anthropic key, or none | every one picked for the old key wiped, with a line | kept: choose |
| its conversation was deleted or erased | wiped, no line | — |

- **A press sends what its box showed.** Each box press carries `Seen`: the set the box showed, by a stamp
  that changes as any image comes or goes, and what a press on it would have been. `press_kind` compares
  it with the set now: a refusal the box showed stays refused though the images have become ready since,
  and a press on a set that changed is refused (`AttachOther`). Neither ever goes as plain words.
- **`account_revision` is not `choice_revision`.** The second also rises for an effort change, another
  chat's model and hold-to-talk off, none of which changes who gets the image. The link counts the first
  only for an erase and the account and connection operations that could (`changes_account`). A model or
  settings write is judged by the brain's answer instead: the same model makes the image ready again.
- **An account in the middle of a change is nobody yet.** `account_revision` moves when a change is asked
  for, but the shell lists the old account's models until the brain answers. So `Recipient::of` names no
  model until `Connections::settled` says the account works with no change asked for, running or
  unconfirmed, and no image can be picked for it or go to it meanwhile.
- **A sent image follows the same rule.** A change queued before the brain answers the turn takes it back
  first (ipc.md, "Attached images"), which isn't a Stop. The words come home once as not sent, whether the
  brain refuses the turn or its run had begun and then lost the image unsent (`ImageUnavailable`), and the
  box asks for an image again.
- **Picking takes three steps, each named by the image's id** (`shell-nsh/src/shell/chat/attach.rs`). The
  picture button asks (`AttachInput::Choose`), and the pump opens at most one file window in the app
  (`Next::PickImage`), and none while an image is being prepared in any conversation or a screen capture
  can still run. Its answer comes back as `NativeEvent::ImagePicked`: a cancellation changes nothing, and its
  files join the others in the order the system gave them, the first in the failed one's place. The window
  takes several only while there's `room` for more than one. Files past that aren't added, and the box
  says how many were (`Attachments::cut`) until the set changes. All are read and sealed off the pump's
  thread by one job, one after another (`Next::SealImages`, then an `ImageSealed` each), since a worker may
  take 512 MiB. A reader that outlives its cancellation or deadline makes the next one `Busy`, which fails
  that image alone. No file is read if the connection, account or model changed
  while its window was open, even if it changed back. An answer for an image that has gone does nothing.
  Replacing, removing or wiping an image cancels its seal.
  Quit and restart drop all picks and images, cancelling any seal and discarding late answers.
  [The reader](processes.md) can outlive cancellation but can't pass on its bytes.
- **What the box draws is `ImageShown`** in the pump's `Composer`: the chips, whether a file window is open,
  why the button is off (`NoPick`) and what a press of Send would be. It is none unless
  `Attachments::offered`, which needs both `ATTACH_IMAGES` and `platform::picture_workers`.
  Windows caps the worker's memory. The [Mac helper](processes.md#the-mac-picture-helper)
  uses a memory watch, not a hard cap. Its live signature is checked at launch, not when
  the button is offered. A failed start blocks Send until the person deals with the image.
- **A key check changes no account.** An inconclusive one keeps the last model list, but the brain takes
  no image until one succeeds, so the image waits. The view names the key it found by its revision, and
  only another key, or none, wipes it. The check still revokes held input.
- **A withdrawn model keeps the words and image in the box.** When the settled connection's
  catalog no longer lists the choice, Send says the model is unavailable instead of asking the
  person to wait. Picking a different model still removes the image.
- **The words never go alone.** `Attachments::press` decides once for the box and a card's reply, on a
  fresh press, a resume and a confirm. Only a conversation with no image at all sends plain words; a
  refused or wiped image keeps blocking until the user chooses another or goes on without it. A card has
  no place to show the image, so its reply is kept and says to open the task.
- **A changed image takes its conversation's send back.** `attach_changed` runs whenever an image comes,
  goes or is replaced. It closes a question and an undecided press, and recalls a permit already given
  (`Custody::recalled`), so a send waiting for speech to end or for its cover goes back unsent and its
  words stay in the field.
- **The write takes the images last.** `Attachments::send` offers them all to the write, and they leave their
  conversation only once the link has queued them with its words (`LinkHandle::send_attached`).
  That write takes the sealed JPEGs themselves, never a path to read again. A send the
  runs or the link refuse leaves both where they were.
- **One attached send a pair.** The brain holds one turn's images until its run takes them and refuses another's, so
  another attached press on that pair is `Kept(Busy)`, in any conversation, until the first is named.
- **No replacement.** `ReplaceTask` carries no image, so an attached press that would ask is refused.
- **Nothing old acts.** Each image has its own `AttachId`: a chip's button, a file window's answer or a
  seal that names an earlier one changes nothing, and its bytes are wiped.
- A rekey (`Told::Moved`) moves the images with their words. A New draft that holds only images isn't
  empty, so a draft that comes back waits behind it.
- `Told::Home` carries the send's `Kind`: words home from an attached send bring no images back, so their
  conversation gets a line instead and they can't be sent alone by accident.
- A file's name is kept for its chip alone, without its folder; no `Debug` prints it.

Each image is at most 2 MiB, and all of them together 48 MiB. A new one that doesn't fit is refused; none
already held is dropped.

## A sent turn's outcomes

| Outcome | Matched by | Result |
|---|---|---|
| `TurnRefused` | pair, turn and the wire target exactly (`None` included), once | Home as not sent |
| Named | pair and turn, once | A New draft becomes `Task(thread)` (`Told::Moved`) unless that task already has a slot; the promotion is provisional. |
| Named, read after the pair closed (`Heard::NamedLate`; `hold_named` for a hold's, by gesture) | pair and turn, once | The run is the claim's, so the brain's word on it finds it. A New draft stays New. A hold's own lost notice goes only once that word stores its turn, or its words are here; a loss before either still says it wasn't sent. |
| Kept (`TurnKept` with `kept`; `HoldStored` for a hold's, by gesture) | pair and run | The claim ends: the words are in the chat, whatever the answer does next. The promotion to the thread its own run named is confirmed, and no other: a turn stopped before its name may have moved with a later one from the same New draft. `HoldStored` comes on the data pipe, so it may be read before the control pipe names the run: the live hold keeps it, and confirms the promotion when the run is named. |
| Shown stored (`shown_stored`): text, work, a step or a notice from the run, its move to the model on this computer, or a history page naming it (`LinkEvent::shows_stored`); a list row or a notice of the task the turn made (`LinkEvent::lists`) | pair and run; pair and thread for a row | As kept, since the brain asks the model nothing before the turn is stored. The receipt may have gone down with the other pipe; a hold's goes ahead of its run's data on the same one, so only the control events count for it. A row proves only the turn that made its task. Output read before its run is named isn't counted, so if the rest is lost those words can come back as delivery unknown though they were saved. |
| Thinking, `RunEnd` and what a hold's screen carried | — | Nothing: they come for a turn never stored too. |
| Never kept (`TurnKept` without it; `Heard::Unkept`) | pair and run | Nothing yet: the failure that goes with it may say why. The claim remembers it, so a loss before that failure still brings a typed turn's words home as not sent. Words that join others behind Restore, or beside a fill on its way, leave what those already say; if any of an item's words may be delivered, all of it says so, whatever joins it or is said of it later, and once restored. A hold's loss always says it wasn't sent. |
| Then failed (`End::Unkept`; `End::UnkeptLocal` when the error is the model server's on this computer, whose words they then stay) | pair and run | Home as not sent. The promotion is proven never stored: it rolls back to its own `NewId` (`Told::Moved`) as soon as no claim addresses the task, now or when the last one is refused, ends or is lost. |
| The pair is lost | pair | Unconfirmed promotions go back to their New drafts first (`Told::Moved`), so a thread number the next brain reuses never shows them. Its waiting permits are released as refused, and every claim comes home as delivery unknown, or as not sent when it is a typed turn the brain said it never kept. Nothing is sent. |
| The pair is lost with a clear of Kumo's chat or an erase unanswered (`forget_sent`, told first) | slot | It may have happened, so what it covers never comes home: the claims of Kumo's slot, or of every slot for an erase, end with nothing to return, and their unsent items go. It may not have, so editors and drafts stay. A refused clear or erase covers nothing. |
| Answering or done | pair and run | The claim ends, and a promoted New is confirmed. |
| Failed or interrupted before the brain's word (`End::Other`) | pair and run | The claim waits: the word can still come, since a stopped or replaced run ends before its write is answered. A canned press's ends. |
| Esc, the box's Stop (`veto`) | — | A sent turn's claim is marked stopped and waits for the same word, a refusal or the pair's loss; it no longer counts as the slot's un-named turn, and a run that names it promotes no New draft. Esc covers every claim, retires any hold and closes the waiting intent; Stop (`Veto::StopFor`) covers only its pair's turns sent by the press; it retires only a hold recognized by the press, by gesture and pair, and leaves the waiting intent to `withdraw_of`. |
| Delete, main clear, erase (`veto`) | — | The claims end with nothing to return, stopped and replaced ones too, and the slot's item goes. While a confirmed clear or erase is unanswered, the words of a turn it covers that is refused or never kept wait for its answer (`heard_under`). |
| A clear or erase the brain refuses (`decided`, each settle) | slot | The words that waited for it come home as not sent, with the reason the brain gave for their turn. Those of a pictured send come back without its check, and the box says so. |

**Home** is one rule. If the slot is still at the generation the send spent, untouched, with no item, no
write in flight and nothing parked: with no editor mounted the words are parked; with one, they are offered
as a `Write` conditioned on that editor being untouched at the spent generation, and held as the slot's
item until its answer; `held(slot)` reports the item only once no write carries it, so the notice doesn't
flash for that round trip. Otherwise they become the slot's one unsent item, shown with Restore.
Words a permit held after their field left spent the generation that leave left the slot at, so a later
box that typed in the draft and emptied it gets them as the item, not refilled.
`idle(slot)` says a slot holds nothing at all (no editor, draft, item, permit or sent turn), so the pump
can stop showing it without losing words.
`restore(source, field)` offers the item's words, then a blank line, then the field's words, and the item
stays reserved until the answer. Nothing evicts an item: a press is refused while one is held, and words that come home
to a slot that has one join it. Canned words (Carry on, Repeat) never come home.

**Where the pump learns of a rekey.** `heard`, `lost` and `veto` report every rekey as
`Told::Moved { from, to }`, before any words that come home in the same call, so the pump never mirrors
the rule. `Runs::met` differs on purpose: on a new incarnation it sends the view back to Kumo, while
custody keeps an unconfirmed task's draft under its New key. The view follows `Runs`, and the draft stays
reachable as that New draft.

## The spoken path

A hold is named by its gesture and its pair. The shell mints gesture ids for its whole life and never
reuses one, but a late event from an earlier pair must not move a hold on the next, so every call that
moves or ends a hold names both.

~~~mermaid
stateDiagram-v2
  [*] --> Staged: hold, admitted for the box's slot
  Staged --> Open: opened (recognition enqueued)
  Open --> Released: released (KeyUp accepted)
  Released --> Adopted: adopted (Thinking named its run)
  Adopted --> [*]: its run answers or ends
  Staged --> [*]: retire, Unpublished
  Open --> [*]: retire, Published; or a negative status
  Released --> [*]: retire, Published and late; or a negative status
  Adopted --> [*]: retire, Adopted with its run
~~~

`intent` leaving the hold's slot, a `veto` that covers it, `lost`, a newer hold and `end` retire it,
returning a `Retirement` whose case its state decides: nothing, local teardown only, one cancel (`late()`
when the brain may still name its run), one cancel then quiet of exactly the adopted run, or local teardown
on a lost pair. `end` is for endings decided here: Link refused the recognition, the key came up before it
opened, the device failed, or Enter cancelled voice. None of them touches a typed claim.

The executor reports the cancel's enqueue to `published`: only `Accepted` for an adopted hold returns
`Follow::Quiet(run)`; `Failed` returns `Follow::Seal`; a report for a retirement that owes no cancel, or a
stale one, changes nothing. A new hold replaces a live one: it is admitted first, and only then is the old
one retired, in full, as the `Ok` of `hold`. It is refused, leaving the live hold untouched, with no box to
hold for, or while a retired hold's cancel is owed on the same pair, until the cancel is accepted or covered
or the pair closes. A typed press never reads that debt. A negative status ends an un-adopted hold with no
cancel.

`adopted` from a New box promotes the box to the run's task as a typed name does: provisionally, reported
as `Told::Moved`, and rolled back by the same rule.

The words outlive the hold. `listens`, once the recognition is enqueued, opens a claim on the hold's slot
with who the hold was for, and `words` fills it when the brain says what it heard (`HoldWords`, at most
16 KiB). From there it is a sent turn's claim ("A sent turn's outcomes"): a Stop, an Esc, a move to another
conversation or a newer hold retires the hold and leaves the claim, and a rekey, a clear, an erase, a delete
and a lost pair treat it as any other. It differs in this:
- it never holds up a press, and a run named after its hold was retired promotes no New draft;
- `adopted` gives it its run, also once the hold was retired;
- `stored` ends it. `refused`, a Cancelled or Failed status before any run, and a run whose turn was never
  kept bring its words home (`Told::Spoken`) with the brain's reason if it gave one. Empty ends it;
- the refusal comes on the control pipe and the words on the data pipe. Refused first, the claim waits for
  them, holding nothing up; the next hold's words end it, since the brain tells holds' words in order.

A hold stopped before the brain recognized it has no words to give back.

`spoken_home(slot, words, to)` brings them home. Custody can't see a field's text, so these words never replace a draft:
- with no editor, no item, no write or permit out and nothing parked, they are parked at a fresh
  generation;
- with a quiet writer (no item, write, permit or sent words in its field), a fill conditioned on the
  writer's counted source carries them. NativeShell's editor applies a fill only to a field that is empty
  at that source. The fill is a write purpose of its own: its words stay out of the item while it is out,
  so words that come home meanwhile are never spent with it. Declined, or left at by a field that
  wouldn't have taken it, its words join the item, shown with Restore, and the field's own snapshot is
  what parks; an empty field leaving at its source parks the spoken words;
- otherwise they join the item.

`given_back(slot)` says what brought the slot's draft back (`Back`), while the draft is those words, untouched
as far as custody has heard: such a hold, a turn the brain turned down, with its reason if it gave one, or a
typed turn a lost brain never answered for (`Back::Unknown`), when the words went back into an untouched box
or its parked draft, or a Restore put them there. A lost picture never hides that last one, and a committed clear of Kumo's chat ends it,
since there is no history left to check. The
draft still stands at the generation they landed at, with no edits counted. It outlives a leave and a
takeover. An edit, any other draft and a send end it, as does a `Reminder` for them ("Words for the model on
this computer"), whatever becomes of the press under it; a press the brain then turns down begins it anew.
The pump gives the brain's reason with `turned_down`, for the words its `heard` just brought home. An item
turned down keeps the reason (`held_for`) until Restore brings both into the field. The
item has one reason for all its words, so a lost hold's words that share it with a turned-down message are
said under that message's reason; on their own there they begin no line, unless their hold had a picture. A
field's edits reach custody only as it presses, answers or leaves, so the box also stops saying it itself at
the first edit.

A hold's picture never comes home, and the box says so wherever the hold's words are: `given_back_pictured`
for the draft, `held_pictured` for the item, whose line says it until Restore, and then for the draft the
words joined. There it is all that's said (`Back::Restored`), unless the brain turned the words down. Each slot has its own record, so a loss elsewhere changes nothing. The item counts its lost
pictures, so a carry spends only those of the words it took.

A carry (a refill or a Restore) spends only the item it went out with: words that joined the item while
it was out stay held.

## The pump

NativeShell's chat model (`shell/chat/boxed.rs`) wires custody in and decides nothing itself:

- A run state for the held session becomes a `Heard` only through `Runs::heard`. A failure brings words
  home only when `TurnKept` said the brain never kept that run's turn; the error alone never does, since a
  kept turn's answer can fail with the same one.
- Every settle calls `box_settle(pair)`, which first gives back any permit the pump dropped untaken, then
  calls `paired(pair)` with the generation of the session the shell still has: whatever custody holds on
  any other pair is lost, and its words come home. A dead pair's session closes, and wakes the pump, before
  the link's loss is heard, and the brain's last frames can still be queued then. So a closed session
  stays the shell's until `LinkEvent::State`, a new `Connected` or the shell's own end of the pair, and
  neither a hold on it nor its words are lost before that. Until then the brain's last frames on it settle
  the turns sent on it as they do while it is open: a run's name, `TurnKept`, anything else that shows its
  turn stored, a refusal and a run's end.
  Whether `Runs` applied a run state decides for its name's draft too, so a pair closing meanwhile can't
  move the tab without its draft.
  Sends and output need an open session (`Shell::open_session`), and another generation's frames settle
  nothing (`Shell::holds_pair`).
- A permit's frame goes only while `Runs` still targets the permit's thread on the permit's pair, through
  `Runs::submit_claimed`; then `sent` takes the words. A refused frame and a box's press while a card's
  reply holds the target give the permit back through `unsent`, which frees the slot. A permit waiting on the
  drain is carried as an `OwedPermit`: one dropped without being sent or given back is given back at the
  next settle, and fails a debug build there.
- With the screen check ticked, custody decides the press as `Kind::Pictured`, so a stale source, a held
  item or a busy slot stops it there and a resume that lost its check is `Changed`, never plain. A
  `Send` it decides carries its permit through the screen's cover as an `OwedPermit`, so the slot stays
  reserved until the frame goes as `Claimed::Pictured` through `Runs::submit_claimed`, and then `sent`
  takes the words. Every end before the write gives the permit back once through `unsent`: Esc quietly,
  a failed cover, watch or re-check with `Kept(TypedScreenFailed)`. A refusal after the write brings the
  words home through custody with that one notice. A ticked press that would ask is refused
  (`Working`). While a card's reply holds the target, a box's `Send` or offer gives way `Busy`.
- Speech admits a press the pair refuses (`Proceed`) only when a run's speech is read now or a drain
  already stands on the pair; any other block refuses it as today. A `Send` so admitted cuts the speech
  only when `Runs::check_claimed` would take its words as the frame it would send (blank, size, with a
  pictured press read against the pictured limit, offline, turn capacity, a working task unless
  confirmed); otherwise the permit goes back and the box keeps its words with that refusal. It then
  waits on the drain as a `DrainSend`, the permit still reserving the slot, with a confirmed replacement's
  consent, so the drain doesn't refuse it for the task it stops and a queued pair gets its `ReplaceTask`
  only once it takes turns. At each wake the press goes only while the pair and target are still the
  permit's, and otherwise gives the permit back. The drain's refusal gives it back with the drain's notice.
- A press waits while a question or a pictured cover stands. Not now and Confirm
  find the editor's question at any later source; Confirm then answers the offer only from the source it
  asked at, so after an edit it just closes the question and sends nothing. Both carry the offer they
  were shown for, and only the question holding it takes them: a press queued before a newer question
  replaced it sends nothing and leaves the newer one standing.
- A Needs you card's reply field is an editor too (`Field::Card`) on its task's slot, entered while the
  overview shows. The pump lets its press on only from a card under Needs you on the current Tasks visit
  (`Model::card_ready`); custody then decides it as the box's, against the overview with the task under
  Needs you and the working task read as if that task were the target. Only a `Send` or an offer then
  lends the target to the task (`Model::card_lend`), so a reply custody keeps moves nothing. Its question is the overview's, answered with `confirm` and
  closed with `decline`, also when its field leaves.
- On `TurnRefused`, `Runs::refused`, then `heard(Refused)`; a card's reply is a claimed turn like the
  box's, so its words come home the same way. `Told::Home` names the field that sent them (`from`),
  so a card says its reply came back even once its field closed. Esc, main
  clear, erase and a hiding delete are `veto`es; Esc marks the claims stopped whether or not anything moved.
  Esc and a committed main clear also take back a press waiting on the drain: its permit goes
  back through `unsent`, so nothing is sent after the cancel. They take back a press waiting for its
  pair's `TextReady` too (`withdraw`), a card's as well as a box's, so its ticket resumes nothing.
  The box's Stop takes back only the ones it was pressed for, by identity (`withdraw_of`, the
  drain send's permit), so a second press from the same field survives it.
- Holds go through custody too. `Step::Begin` asks `hold` after the box's move is followed and any
  retirement it made is carried out, so that cancel is never owed against the new hold; `Owed` or
  `Nowhere` refuses the hold as a failed admission does. One executor, `Shell::carry_out`
  (`shell/hold.rs`), consumes each `Retirement`: a hold the voice owner still holds ends there
  (`Owner::end`, whose `Step::Cancelled` reports the cancel's enqueue), and any other gets its one
  `GestureCancel` from `owner::enqueue`. `published` then decides the rest: `Follow::Quiet` queues
  the adopted run's speaker stop unless that pair and run already have one (including a later
  hold's barge). The cancel debt belongs to the gesture; the speaker stop stays covered while
  the run is stoppable, even after `Done`. A refused cancel has already ended its pair. The settle,
  a confirmed delete (`retire_on`, only that task's hold) and a new hold all retire through it.
  A run named after its released hold was retired is stopped by name (`stop_named`: its own scenes
  cut on a drawing shell, else `tell_stop`), so its speaker stop follows, or a refusal seals the pair.
  A retired hold's cancel debt is gesture-scoped (`Runs::cancel_hold_of`, `owner::enqueue` with its
  gesture), so it never cancels a newer hold.
- `TurnKept` goes to custody as `Heard::Kept` and to `Runs::turn_kept`, which keeps the task New became as
  the target whatever its run ends with. For a turn never kept it goes to `Runs::turn_unkept`, which
  keeps the run until its failure, which `Runs::heard` then reads as unkept, typed or spoken.
- `HoldWords`, `HoldStored` and a hold's status go to its claim. When its words come home to the slot the
  box shows, the peek says so too (`Shell::spoken_told`); of another conversation's it says nothing. At a
  loss the peek is told at once (`spoken_lost`), and the words follow at the settle.
- The box shows the slot `Runs` targets. While a card's reply holds the target, it shows the detail
  the Tasks view has open, or Kumo's chat, never the lent task's slot.
- Carry on and a repeat are canned presses (`shell/chat/canned.rs`). The pump keeps the press with the
  control that issued it (`Issuer`: a repeat's row, Kumo's stopped-task note, or the open task's head)
  through its question and its wait; `heard(Ready)`'s ticket goes to that waiting press, not to a box.
  Their frames are `Claimed::CarryOn` and `Claimed::Repeat`. A refusal, before or after the frame
  (`TurnRefused`), shows only on that control: a repeat's row through `Runs`, a Carry on's under the
  head or note, and nothing once that control is gone. A Carry on's is keyed to the stopped run that
  offered it (the note's run, or the head's `Issuer::Head(task, run)`), so it shows only while that
  control still offers Carry on on that run, and it goes once the brain names the run of a Carry on that
  went (`carry_on_named`). No box is told.
- The pump's copy of a waiting canned press lives only while custody's one pending intent is still a
  canned press (`waits_canned`): `canned_settle` drops it, and a repeat's ask with it, once Esc, Stop,
  a clear, a delete, an erase, a lost pair or another press ended that intent.
- NativeShell has no turn Retry. One added later must be a custody press, so its refusal comes home.

## Not here

Native node reuse, real speaker quiet and pipe delivery are outside the reducer: the mounted and queued
fixtures in the NativeShell PRs that wire it in cover them.

shortcut: NativeShell can't read back what a native field holds, so an editor answers a write from what it
set, not from what the field kept; an input method's open composition across a send and a tab switch is
untested. Upgrade when the pinned NativeShell can read a field's value.

The order tests walk every short order from a few seeds, with writes and answers as their own steps. Their
oracle counts words, home slots and permit targets; it can't see what the view draws, and it has the user
take sent words out of a field before typing past them.

## Design changes from review

- **Takeover is atomic.** An entering editor gets the previous writer's final snapshot before it writes;
  a conflicting enter is deferred until that writer's `leave`.
- **Edits fold into the generation at handoff**, an empty snapshot included, and a returned item stays
  reserved until the exact writer and version take it. Remount and a stale restore don't consume it.
- **Only proven non-storage with no sibling owed rolls back a New**, and the rollback is kept apart from the
  text claim.
- **A lost pair detaches unconfirmed promotions** to their original `NewId` before a thread can be reused.
- **One un-named turn per slot** stays; naming is one classification exchange with no time bound.
- **Writes are answered, not checked.** The view's `stands()` duty is gone: it couldn't be kept from the UI
  thread. Writes carry ids, the editor answers each, a leave always keeps its snapshot, and a withdrawn write
  that lands is put back.
- **A permit reserves its slot** until Link takes or refuses its frame, so a pictured send's screen check
  can't let a second send start.
- **Rekeys are reported**, and a rollback deferred behind a sibling runs again when that sibling settles.
