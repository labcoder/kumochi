# Composing a message

[NativeShell shell guide](shell-nsh.md#shell-guide)

## The message box

The box sits under the conversation: the field, named and hinted "Message Kumo" (14/20, one line
growing to six, then scrolling inside), then a row as tall as a compact button
(`button::compact_height`), that ends in the talk keys while the
box is empty, Send once it holds words, or Stop while this chat's own turn works, a drawing still
moves or a hold waits on the speech it cut (another task's run and its drawing leave Send, which
asks first); `Composer::trailing`
picks one, and the three cross-fade in
`LIGHT_MS`, the faded ones taking no press and hidden from screen readers. While the dock's keys
aren't heard (`shortcut::heard_chord`: the `Report` has no `Keys` backend, or the keys were refused
or lost), the empty box mounts neither keycaps nor their accessible name, and a later loss
unmounts them. Otherwise the keycaps come from
shell-core's `Strings::keycaps` for `shortcut::heard_chord`, the live chord the peek names too, and
a screen reader hears "Hold Ctrl + Alt to speak". A newly saved shortcut changes them in place. Every chord's keycaps and the editor's sided names
(`Strings::shortcut_name`) come from shell-core's `platform::KEY_NAMES`, one table per keyboard:
a PC's Ctrl, Alt and Win, or a Mac's Control, Option and Command, each with its keycap and its
sided name, both in locales/en. So on a Mac the same line reads "Hold Control + Command to speak". The words are input
custody's ([custody.md](custody.md)): each host's box (`box_editor.rs`) is an editor of the slot
the pump shows, so closing the panel, switching tabs, popping out and going offline keep them. The
box never clears itself. While the field edits, the focus ring goes around the whole box, Send and Stop
included, at the card's corners.

In a short host the card and its editor shrink to the space left by the header and notices.
Both reserve one line at the user's text scale, independent of display DPI. The editor scrolls
inside the same 144-point cap. The bottom gaps can shrink too, keeping that line, the action
row and the focus ring in view when the column has room for those minima.

```mermaid
sequenceDiagram
    participant Box as Message box (UI)
    participant Pump as Shell pump
    participant Custody as shell-core custody
    Box->>Pump: Enter(editor, slot, pane)
    Pump->>Custody: enter
    Pump-->>Box: Entered(Took(write)), read-only until it lands
    Box->>Pump: Answered(write, Applied(source))
    Box->>Pump: Press(source, words)
    Pump->>Custody: press(source, kind, facts)
    alt Send(permit)
        Pump-->>Box: Clear { write, sent } once the frame goes
    else Asked (a task works)
        Pump-->>Box: Composer { asking }
        Box->>Pump: Confirm(source, words) or NotNow(source)
    else Kept
        Pump-->>Box: Kept { text }, words stay
    else Waiting
        Pump-->>Box: Resume(ticket) at TextReady
        Box->>Pump: Resume(source, ticket, words)
    end
```

### The box's images

`attach_view.rs` draws the pump's `ImageShown` ([custody.md](custody.md), "Attached images"): the
picture button left of the model chip, which adds some, and a row above the words with a chip for each, or
why one or all aren't there and **Choose an image…** and **Continue without it**. The row is always the
field's sibling, so an image never makes the field again. Nothing shows while the pump offers no image.

- **Off always says why.** One decision per control (`pick_off`, `send_off`) turns it off, names it and is
  its note: an open file window or question counts as much as the images. With one held and no
  words, the empty box ends in Send rather than the talk keys, and its hint asks for words.
- **The file window opens over the host that asked.** The press leaves its window in
  `Presses::over`, and `pick_image` opens over it once the pump agrees. Until it closes, the shortcut's
  double tap, the tray and the peek leave the hosts as they are (`moves_host`), and then the field takes
  the focus.
- **One row, whatever the count.** The chips sit in a sideways scroll view as tall as one chip, so the
  box's least heights don't depend on how many there are. Several are at most `CHIP_WIDEST` wide each,
  and always leave `NEXT_SHOWS` of the row, so the next one shows at any text size. The newest comes into
  view as it's added and once it's ready, unless another one's × has the focus. Tab goes
  through each × in order and then the words, and the whole chip of the one it reaches comes into view,
  not only the × the platform would show.
- **An image being prepared** says so when it's the only one. Beside others its chip shows the file's
  name by the spinner, so each × tells which one it stops.
- **A file's name** is one line that loses its middle at the width there is, so its extension shows; a
  screen reader hears all of it, its place among several, and in each × what it removes. It hears who the
  images go to only while they could go.
- **One status text is announced** (`status`), never the chips or the failure's line. It stays mounted and
  draws nothing, and tells each image once: that it's ready, that it failed, or that they all went. Those
  that end in one projection are told together, in their order.
- **Files that didn't fit** are said in the notice line above the box (`Said::ImagesCut`), after a
  refusal, words that came back and a lost drawing. It's announced once, and stands until the set changes.
- **One failure at a time** takes the row's place. Of several, it names the file and says the rest
  stayed attached.
- **Room.** The model's name gives way to row two's right end, losing its middle, which keeps its level.
  The card's least height grows by the image's row (`BoxState::composer_min`), and so does the room a
  dock needs before the chat's recovery card scrolls apart from the box.
- **A press carries what it was made on** ([custody.md](custody.md), "Attached images"), so Enter is
  refused for the reason Send shows. A held Return submits nothing: × and **Continue without it** hand the
  focus to the field, and only a fresh press sends.

| Change | Motion | Reduced motion |
|---|---|---|
| The button and × under the pointer or pressed | the shared control states | the press lands at once |
| The row arrives | fades in over `LIGHT_MS`; its height changes at once, so the words never drift | at once |
| The row leaves, or an image is refused or removed | at once | the same |
| Preparing to ready | the spinner and the picture cross-fade in place, `LIGHT_MS` | at once |
| The spinner | turns only while an image is prepared | still |

### The box's screen

`screen_view.rs` draws the pump's `ScreenShown` ([a typed send's screen](shell-capture.md#a-typed-sends-screen)) with the image's button and
pill: the screen button right of the picture button, and in the same row above the words the chip while
the next message includes the screen, or that it was removed. Nothing shows while the pump offers no
screen: where the system can't capture one (`CAPTURES_DISPLAYS`, or the brain's
answer), or with `TYPED_SCREEN` off.

- **A press hands back the offer it was drawn for** (`asked`), or takes the screen off once it's
  included, even if nothing could be offered now. It takes no picture, and gives the field the focus.
  A change to what a press asks remakes the button, so a press queued before it reaches a button
  that's gone: a late "take it off" can't include the screen under a new offer.
- **Off always says why**: the button's name and note are the pump's reason (`ScreenWhy::text`).
- **The chip says what goes where.** Its note and what a screen reader hears name the model the
  screenshot goes to, and that Send takes it.
- It moves as the image's row does, in the table above.

- **One decision.** Custody's `press` decides a box's press from the pump's `Facts` (the pair's
  admission, main and the working task) and the press's source; a card's reply is decided the same
  way. A repeat and Carry on are custody's canned presses, decided the same way with no source. An offer carries F-5.4's one-use `TaskReplacement`, bound to the pair, target, working run
  and draft; only `Runs::confirm_task_replacement` sends it, as a `ReplaceTask` naming that run.
- **The question closes by itself.** After every pump event `compose_settle` drops it unless its
  visit is current and `Runs::replacement_stands` holds: a finished task, another selection, a new
  run of the task or a dropped pair closes it with nothing stopped. Leaving the Chat tab, closing
  the panel or popping out ends the visit, so it closes then too. Not now takes the focus as it
  opens; the field takes it back as it closes, only if the focus was in the question (a user in
  another control keeps it).
- **Custody.** Each press carries the source it was made at, never the words a native submit
  reported, so custody refuses a stale press, and a write applies only while the field is still
  at its `if_at`. A sent press's clear follows what the field's edits since made of the sent
  words (custody.md, "The write handshake"): it keeps a draft that replaced them whole, takes
  them off one that only added after them, and keeps every word after an edit that didn't say
  what it replaced, as no input method's commit does: sent words can stay in the box then. Words that
  come home show in an untouched box, or else as the slot's "Not sent" item with Restore.
- **Writes reach the field.** The field, and a Needs you card's reply field, show
  `BoxEditor::value`: the draft, stamped with how many writes changed it. Each such write sends
  the draft to the core again even when its words didn't change, so a takeover replaces a late
  edit the read-only field refused instead of leaving it shown under a different draft. The core
  sends nothing when the field already shows those words. An edit on the newest stamp, declined
  writes and a clear that keeps a retyped draft never stamp; an edit merged from an older stamp
  does, so the field shows the merged words. The platform still drops a value the field's newer
  edit count outdates.
- **Over speech.** A press only queued speech keeps out cuts it, as a hold does (the hold owner's
  "Hold over speech"), and waits on that run's drain as a `DrainSend`, which carries its permit
  and the pressed words, so those words go when the pair takes turns even after an edit; only the
  field's clear is conditional ([custody.md](custody.md), "The pump"). It gives way unsent, its
  words home, when its pair or target goes, when an accepted send overtakes it, and when Esc, Stop
  or a committed clear of Kumo's chat cancels it, since no send may follow a cancel the user saw.
  A press waiting for its pair's `TextReady`, a box's or a card's, is taken back by the same
  cancels (`Custody::withdraw`), so neither its ticket nor a later ready sends it. The box's Stop
  takes back only the waiting send it was pressed for (`Custody::withdraw_of`, by identity).
  It is refused, its words kept, when a task starts working (`AnotherTaskWorking`), at the drain's
  deadline (`TurnBusy`), or when the drain fails for any other reason, which the drain reports as
  `HoldFailed` (a successor run's speech, a blocker that isn't speech, speech not proven, the
  queue no longer holding the run, a stop that came back stale or refused): `TurnNotSent`, "Not
  sent. Try again.", since none of them says why.
- **Notice.** A refusal stays above the box. With none, the same line says
  why words came back while the draft is those words untouched (`Composer::given_back`), so it goes
  as they are edited, sent or cleared. Of a lost hold's words it says what the peek would, since
  with Chat open there is no peek; so too of a hold the brain refused or never kept without saying why.
  Once Restore brought them back it says only that a picture wasn't kept, if one was lost.
  Of a message the brain turned down (`TurnRefused`, or a run that
  failed and gave its words home) it says the brain's own reason, in that error's words, or "Not
  sent. Try again." when it gave none; words waiting behind Restore (`Composer::held_for`) and a
  card's reply say it after "Not sent. Your message is kept.". The chat shows no answer for such a
  run. Of a typed message a lost brain never answered for, back in a box left alone or by Restore, it says "Delivery
  unknown; check history.", as the line beside Restore does. "Press Send again to send it to …" takes its place
  for good (custody ends `given_back` with the line), since it answers a press and says what to do
  next. Otherwise, while offline, a line above the conversation
  explains why Send can't be pressed. Both are polite live regions; editing clears a refusal, and
  Send's accessible name carries the offline reason too. The unsent item's line beside Restore is
  one as well. Their texts stay mounted and only change, as a platform announces a changed text,
  not a new one. What is said of words that came back or wait is announced as it comes up and not
  again when the box returns to that conversation (`said_once`).
  When a completed turn tried to draw but returned nothing new, this line and the peek's glance
  say “No drawing came back.” even if an older drawing is still visible. Chat announces it once.
  A redraw that lost the old drawing uses the same slot and takes precedence for that turn.
  Both stay on the connection and conversation that received the notice. When the presenter rejects saved stills
  in its recovery batch, those lines say once that a saved drawing couldn't be shown. An accepted
  typed, spoken, or repeated turn clears the turn's notice for its own conversation and
  the saved-drawing line in any conversation; a refused turn does not clear either. Higher
  priority refusals, questions and Stop or Retry controls still take their places. Ordinary
  reconnect, eviction, dismissal and erase do not report a drawing failure.
  The same chat line reports a reply that couldn't play aloud, once for the matching answer
  and conversation, if no drawing notice takes precedence. An unavailable output keeps its
  own wording. A muted reply, voice preview or requested stop doesn't produce this notice.
- **Keys.** Enter sends (`SubmitBehavior::Submit`); Shift + Enter breaks the line. During an
  input-method composition the pin's editor keeps Enter and Esc and reports neither. Esc goes to
  one decision in the pump (`shell/escape.rs`), with the panel and the pop-out as its sources: an
  open question, the box's or a card's, closes as its Not now does, stopping nothing, and a playing voice sample stops; else
  shell-core's `escape` order decides. A working run or a moving drawing stops first, through one
  stop path (`Runs::stop`, and for a drawing held or moving, the presenter's cut before the brain
  hears), even a sent turn's run that hasn't started yet; else a shown drawing clears; else the
  panel dismisses. The pop-out's Esc never dismisses; its field reports Esc to the same order,
  since the root never sees a focused field's keys. Buttons are nsh-base buttons, which Enter and Space
  press; a press on Send or Stop hands the focus back to the field, since that button leaves. A
  Windows field also reports an Esc with Shift or the Windows key held; the Mac's reports only a
  plain one. An Esc from the field that stops or clears takes the focus back too, since the pin's
  navigation takes it on Esc.
- **Stop.** The box's Stop stops only the work it was pressed for. The press carries a `StopFor`
  from the last composer shown: the pair, run, newest turn sent, waiting intent, drain and cover
  permits, and the hold that may own the run. The mounted route (`ChatMount::composing`) checks the
  visit first: with none it does nothing. Otherwise `compose::press_stop` ends every hold recognized
  by then through the view's `InputFence::stop_holds` before posting: it marks the newest one in the
  state the link shares and revokes the held input. So no captured audio can cross while the press
  waits for the pump, and no marked hold starts, even if Kumo goes quiet meanwhile. A Stop still
  shown from an older connection marks and revokes nothing.

  That hold can be one the box hasn't shown: a hold that cuts Kumo off can be recognized just as the
  person clicks. Stop ends it too, since losing a recording is better than sending words after Stop.
  A hold recognized after the press is new work and goes on, even if its keys were already down.

  The pump refuses a marked hold whose news comes after the press (`LinkHandle::hold_stopped`), and
  delivery drops one that waits on the drain or that custody holds. A
  lost visit ends only those holds. A press for a pictured cover cancels only that permit
  and ends the holds; a duplicate never falls through to the run. Otherwise, on the same pair,
  `Runs::stoppable_for` requires the shown run, a turn sent by then or a named gesture's run.
  The pump fences that run and `stop_named` stops its own drawing and speaker before `Veto::StopFor`
  retires the matching hold and ends only that pair's claims through the pressed turn. A barge
  or Esc can already have stopped the speaker. `HoldOwner::stop_speaker` shares one stop per
  exact pair and run. A local stop keeps its retry budget and cannot end the pair. The pump
  still sends any owed run stop and scene cuts, but neither that send nor retirement queues a
  second speaker stop. A refused send still seals the pair.

  A drawing can outlast its answer: the run ended, or Esc stopped only its voice. Stop shows until
  it rests (`Presenter::moving_runs`), and the drawing's own frames and wakes settle the box then.
  A step whose first paint is late still counts, since its motion starts from that paint.
  The press names the newest run the brain has named whose drawing moves, and `stop_drawings` ends
  each one through that run, never a newer one, beside whatever run the press also stops. A scene is
  cut whole, so newer steps of the same scene go with the old drawing. A send
  leaves these drawings alone. While another task works, the press spares that task's run and its
  drawing, but still ends a message just sent with **Send and stop it**.

  The next pump settle also ends a writing answer whose run is fenced, in Chat or a task.
  It keeps the partial text, lays it out as finished Markdown, shows Stopped and changes
  the scrolled-up reader's button to Latest. Waiting for `Interrupted` would leave the
  caret running: a fenced run's later states no longer publish an answer.

  The speaker can move on before the pump applies `RunEnd` or names the next run. Each settle
  keeps coverage for a stoppable run, a retiring adoption and cuts ahead of the control stream.
  Those early cuts belong to outstanding inputs, not a history: fewer than `MAX_PENDING_TURNS`
  typed turns can await names, and a new hold needs its admission back through that same control
  stream. `VoicePreviewState::Started` names a sample without a chat `RunState`. That name
  retires older cuts but keeps the active request's own stop covered until `Finished`,
  `Unavailable` or pair loss. A new request or pair inherits no coverage.
  `Runs::cancel_through` cancels those turns. A cancelled turn named late owns its stop, so
  its late commits are cancelled too. Later turns keep their words, and new holds, waiting
  sends and covers stay. Esc keeps its own order and stops whatever moves.
- **Held Esc.** While a drawing is shown (the presenter's, or the runs' while the panel is open),
  Kumo speaks, or a question waits, the pump asks the dock's keys to hold plain Esc system-wide.
  A question waits (`Shell::question_waits`) from its keys coming up until its answer
  begins or it ends any other way; while they are down, its own talk Esc ends it. The pump reads
  this from the hold at each settle and stores nothing, so every end gives Esc back, and a press
  gives it back in its own turn without waiting for the brain. A hung brain that keeps its
  connection has no time limit here: the first Esc ends the question. The
  ask follows that one yes or no, even while drawings are refused, so speech holds Esc in a build
  with no drawing owner. A press from another app that is handled once nothing wants Esc any more
  does nothing, so one made as speech ends doesn't stop an answer still being written.
  The keys own one
  registration on the proxy, which the dock's drag shares while it lasts, so neither refuses the
  other, and a held drag takes the press first. Any other press reaches the same order as the
  pop-out's, or the panel's own when the panel is in front, whatever the talk shortcut's route.
  A hold's keys never meet it: with Ctrl and Alt down, Esc is the hold's own chord. A refused hold
  is logged and tried again on the next change. The lease itself (its two holders, a drag that
  arms it on its own target, and the refusal rule) is shell-core's `escape::lease`, with
  conformance tests that run on every system; each system supplies only the registration. A
  drawing holds Esc only while another app is in front (OSC-1486): while a Kumochi window
  that can activate is in front, the lease gives the registration back, so that window's own Esc
  comes first (an IME composition, a shortcut capture, a dialog's Cancel, the tray menu's owned
  popup), and the panel's, pop-out's or Welcome's Esc still reaches the same order. The fullscreen
  watch's foreground event tells the keys which window is in front (`escape::Front`); the dock,
  the peek and a drawing never activate, so they never count as ours. A drag holds Esc whichever
  window is in front. A press that beats the foreground event still takes the panel route above,
  and one queued behind it, or behind a drawing's release, still reaches the pump: plain Esc takes
  the same hotkey id for its keys' life, so each re-register after a foreground change spends no
  new id, and a press Windows queued before a give-back still matches. A press queued behind a
  drag's give-back was the drag's: the lease remembers that a drag gave Esc back last, until
  something holds it again, and the pointer swallows that press instead of stopping a run. Every
  event the watch passes reads the window in front again, so one of ours that hides gives Esc back
  to the drawing. The pump follows plain Esc in its own `EscapeRole` (failed, asked, refused),
  apart from the chord's `KeysRole`, and asks for the hold only while `Role::Escape` is wired and
  plain Esc hasn't been lost with the keys; a failed `Keys` role alone doesn't stop it, so a
  system that gives plain Esc without the hold chord still clears a drawing with it. Each backend
  states once whose registration plain Esc is (`Keys::PLAIN_ESCAPE`, an `EscapeSource`), and `run`
  reads it before `start`. Windows' is `Keys`: its plain Esc is its keys' own registration, so
  its effects ride the keys' stamp, newer keys clear its refusal since they register afresh, and
  `KeysLost` fails both. The Mac's is `Own`: its lease tells `PlainEscape`, which no keys' stamp
  orders, so newer keys leave its refusal shown and a lost chord leaves it working (OSC-1535).
  Unsupported is `Own` too, and wires no plain Esc.
- **Esc on Kumo's speech.** shell-core's `SpeechPress` takes the lease a held press found and
  its owner, and routes it (`SpeechPress::route`) once a pending hold hasn't taken it. A press
  from outside Kumochi only stops the speech: it closes no question and cancels no edit. A press
  on a pair that's no longer open does nothing. The typing panel's own Esc and the peek's Stop
  also ignore stale speech instead of stopping moving work. Validation, the Esc decision and
  speech capture use the same event time; the stop still checks that the pair is open when applied.
  A Kumochi window's press keeps Esc's order: a pending hold, an open question or a playing voice
  sample takes it first, and an unsaved Settings name edit takes precedence over speech alone.
  Another focused panel keeps its own Esc, and with the typing panel or the pop-out in front, or
  none, speech is Stop, as for a run at work. Either way the press decides on its own
  pair: a run still under way stops as Stop does (`stop_moving`, which tells the brain and then
  the speaker), while an ended run's spoken tail stops only the speaker (`Told::SpeakerOnly` in
  the hold's speaker stops), so the brain hears no stop for a run it already finished.
- **Esc that can't be given back.** If Windows doesn't confirm a plain Esc's unregistration, the
  keys stop trusting their Esc: Windows may still hold it, and every later hold is refused. Both
  give-backs check afterwards, the drag's release and each drawing ask from the pump or change of
  the window in front (`dock::escape_given_back`). Keys that kept Esc are noted as one fixed line
  and lose the bound proxy, as a refused drag cleanup does, so the rebuilt dock's fresh keys hold
  Esc again. Every such loss of the proxy, a drag's refused cleanup included, waits while a hold
  is current, since the old keys' disarm resets it: while the chord is down or the hold's input is
  still tracked (`keys::defer_rebuild`). The first key delivery that finds the hold done posts the
  rebuild to the proxy, outside the dispatcher it disarms. shortcut: input that clears with no
  later key delivery, or never clears, keeps the old keys until the next delivery, ask, front
  change or drag end.
- **Esc that isn't held.** When the system refuses the held Esc, the peek offers Stop. The lease tells each change of the
  drawing's refusal, which the keys send as `KeyEffect::EscapeRefused`. While a drawing, speech or
  a waiting question wants Esc and it isn't held, because its last answer was a refusal or it
  can't be held (`Role::Escape` unwired, or `KeysLost` where plain Esc is the keys' own), the
  peek's second line becomes a Stop or Clear button, worded by the same decision a press takes with the panel closed; it takes a
  Retry link's place, since Retry stays in the tray.
  Its press is `Pick::Escape` with the word and connection it showed, which runs `Shell::escape(Panel::Closed)` as
  the key would, only while the control still shows that word; once nothing is left to stop or
  clear, the button goes. It also goes while a hold whose keys are down, an open question or a
  playing voice sample would take the press first. For a waiting question it is Stop, in place of the
  warning that the question stops a working task. The control carries the connection it is for, so
  a Stop marks the holds recognized by its press as the box's Stop does (`Pick::escape`, through
  the link's `InputFence::stop_holds`), and its delivery ends those holds first, then whatever the control still
  offers, unless it ended a waiting question, which is all that Stop was for. A Stop shown
  for another connection, as in a tray menu left open over a reconnect, does
  nothing at all. A Clear ends no hold and still clears, since a drawing outlives its connection.
  The tray menu
  mirrors it for keyboard and screen-reader users, and the peek's hint points there
  ([the tray](shell-dock.md#the-tray)).
- **Projection.** The pump tells the box `Composer { online, working, stops, asking, chip, slot, held }`
  only while a visit shows it, and again on each visit, so a box never shows what was true before
  it was hidden. `slot` is the input custody slot a box mounts on, with its pane, and `held` why that
  slot holds an unsent item ([custody.md](custody.md), "The pump"); no view reads them yet.
- **The model chip** (`ui::picker`, `shell::chat::pick`, `shell::chat::model`). Row two starts
  with the chip: the model and level the next request would use (`picker::chip`), "Provider
  default" when a key omits effort, and no level on a local model. It says "Pick another"
  for an unlisted model, an unsupported required level or a saved choice of `Unavailable`.
  It reads the chat's by-id answer
  (`Runs::model_choice`), or the default it follows. `Shell::chip_target` says what a pick edits:
  - `Global`, in a New chat and in Kumo's while it follows the default: a pick sends
    `SetDefaultModel` through `Settings::send_model_choice`'s pending slot, and the chip shows the
    newest queued or saved default, so a refused save puts the old one back.
  - `Chat(thread)`, in a task, and in Kumo's only while it holds a choice an earlier build left:
    a pick sends `SetModel { thread, Some }`, and the picker's first entry, Use the default, sends
    a real Clear (`SetModel { thread, None }`), never a copy of today's default. The entry's line
    is the default's model and level, it's ticked while the chat follows the default, a search
    never hides it, and Up from the first model reaches it. Nothing here gives Kumo's chat a
    choice of its own.
  - `Unsettled`, while the chat's read or a write is unanswered: the chip is disabled and drawn as
    "Choose a model", with "Checking this chat's model" as its accessible text. After a write it
    shows what the brain answered, never the pick. A refused write, or one unanswered after
    `MODEL_WRITE_TIME`, rereads, and the chip and an open picker go back to the saved choice
    without a line, as a refused default save does.
  - `ReadOnly`, disabled too: a chat the brain answered `Missing` (deleted elsewhere) shows the
    default, and with no default, which may mean the brain couldn't read its settings, a chat's chip
    shows its choice but can't be pressed. Neither can one answered `Kept`, which no brain sends
    now: a task set to a local model may change, whatever turns it holds. A chat's picker never
    lists local models.

  The open picker keeps the target it opened on (`Compose::picker`). `chip_settle` closes it once
  the chip edits something else, such as another chat, a New chat promoted to a task or a chat
  gone, and keeps it while the same chat is Checking, where it drops every input but a close or Esc.
  The pump keeps each `DataToShell::Models` catalog in its `Settings` (credited as any frame).
  Pressing the chip opens an nsh-base popover above it at one fixed height: a search, the models
  under their connections' headings in a list that alone scrolls, and the picked model's levels.
  shell-core's `Picker` decides each press and key; the pump keeps it and projects
  `PickerShown`. While it's open, Up, Down, Left, Right, Tab and Esc are app key bindings
  (`on_key_with`, `When::Always`), since a focused text field never hands those to a view's key
  listener on Windows; so Tab doesn't leave the search, and Esc closes only the picker, never the
  panel. Enter is the search's submit. The highlighted row scrolls into view. Leaving the chat
  closes it, and a pick that couldn't be sent puts it back on the chip's model. The panel and the
  pop-out both mount the box and Settings › Models over one projection, so `model_chip` opens its
  popover only while its host is admitted (Settings' also while it's on Settings). Otherwise a
  hidden host's popover opened too; macOS shows it in a child panel of its hidden window (OSC-1766).
- **The model line.** A committed choice comes back as a stored `ModelChanged` event and is shown
  as a centred caption, "Now on Terra · High", named by shell-core's `picker::changed_line` from
  the catalogs the pump copies into the chat on each `Models`. A model no catalog lists is named
  by its id; a mounted line updates as soon as its catalog arrives.
- **The screenshot line.** `Chat::default_sees` runs wherever the shell takes in a change to the screen
  offer (`screen_sync`) and tells both of the pump's `Threads` whether the default model takes a
  hold's picture. The first answer after start-up says nothing. A changed one leaves a centred, muted
  line after the newest message of the chat on screen, once that chat's first page has landed. The line
  is never stored: a newer one replaces it, and a restart forgets it.
  Only an answer about the default counts: one about a chat's own model, which this shell also asks
  for, would make moving between chats look like a change. A shell whose holds can't carry a
  picture, from the start or since its screen watch or keys were lost for good
  (`screen_hold_lasts`), hears no answer, so a recovery still tells the change. Neither does a
  build without speech input, whose holds send nothing, or one
  whose Screen Recording row read off (`recording_off`; a row not read, or whose read failed,
  doesn't count), so no line says a hold could send a screenshot until that row reads on. The
  hold itself still asks, and its own line names the permission.
  `Threads::screen_default` keeps the newest line true: one that waits for its place, or has nothing
  stored after it, is taken back once the default is another model or, while it waits, has no
  answer. The default's own answer is then said in its place once, even a refusal that is no change
  from the last answer. A line with something stored after it says what was true there and keeps its
  name.
- **The left-out line.** A stored `TurnsLeftOut` event ([store.md](store.md#who-a-run-is-for)) is a
  centred caption before the turn it's about: `chat-turns-left-out`. `OlderLeftOut` is another, after
  the first turn sent without the chat's oldest ones: `chat-older-left-out`.
- **The line of a turn that fell back.** A stored `FellBack` event ([runs.md](runs.md#falling-back))
  is a centred caption between the turn and its answer, live or stored: why the cloud model couldn't
  take it, then "I moved this one to Qwen3 8B on this computer.", which ends "on this computer, without
  your screenshot." when a spoken message lost its picture. shell-core's `fell_back_line` writes it. The words don't claim an answer, since the line stays when the turn is stopped before the model
  got it, or when that model fails.
- **The line of a slow turn.** `LocalSlow` names a run that has waited ten seconds on the model on
  this computer without a word ([engines.md](engines.md)). While that run is the conversation's newest and
  has shown no words, `chat-local-slow` is under the last message; the shell never works out for
  itself which model has a turn. The line goes at the first word and however the turn
  ends. It isn't a row: its text stands empty in the list's footer, in a polite live region, and
  only changes, so it is heard once, keeps a reader at the end there and moves no one above it. The
  text stays, folded away, while older pages push the turn out, so coming back isn't heard again.
  When the line goes, its room stays for a paused reader until they're back at the end. Chat opened
  after the ten seconds shows the line without announcing it.

shortcut: no + menu yet, since + has nothing to offer before "Include my screen"
(N-8.4) and "Screen settings…" (N-6.6).
