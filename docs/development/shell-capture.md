# Screen capture and marks

[NativeShell shell guide](shell-nsh.md#shell-guide)

## Capture exclusion

Core's lease (`presence::exclusion::machine`) runs on the engine thread, in `capture.rs`, and the
UI thread answers its asks one window at a time (`platform/windows/capture.rs`). The asks go down
the same first-in, first-out route as every other request, so one window's asks arrive in the order
the lease took them. The engine holds a receipt only as a serial (`Held`); the window's affinity,
which isn't `Send`, stays on the UI thread under it. Five slots have windows here: the dock (the
main window the binding adopted, which its placements show), its hit proxy, the typing panel,
the pop-out (the normal conversation window, in `Slot::Threads`), and Kumo's own window while he
sits in one.
Each is read at every ask with its destruction witness, so an exclude or restore acts only for the
receipt its slot holds now, and a destroyed window answers `Gone`, which settles only that
receipt. The drawing slot is the pump's (below), and every other slot answers that it has no window.

The Mac answers in `platform/macos/binding.rs`, and its cover changes no window: the worker leaves
the whole shell process out of a capture ([screen.md](screen.md#local-shell-exclusion)). Four slots
have windows there: the dock, the typing panel, the pop-out and Kumo's own window. Each is read at
every ask through its marker. A slot with no marker has no window. A marker that sits in no window
of its own fails the ask rather than freeing its slot, so the lease never goes on without a surface
that is arriving. Nothing is kept between asks: a snapshot's receipt carries nothing, an exclude
answers done only while the marker still finds its window, and a restore has nothing to put back
and answers done. The lease itself drops an answer that comes late. So the Mac leaves no
restoration debt and never answers `Gone`. An ask off the UI thread fails. One limit: a window
that closes between its snapshot and its exclude fails the lease, where Windows answers `Gone`
and goes on, so that one picture doesn't go; the words still do.

- A typing open that is only `Asked`, or a close awaiting its hidden receipt, refuses a capture;
  a shown panel is covered with the rest,
  and a shown panel the UI thread can't find fails the lease. The quit refuses every capture.
- A file window has no exclusion slot. The pump refuses capture from the picture button's
  accepted press until the matching answer. If the native request can't prove retirement,
  the pick fails and capture stays off until restart. Chat keeps working. A fixed warning
  records this without the path or native reply. In the other direction, the button names
  a screenshot, not image preparation, and the pump refuses a pick during acquisition, a
  grant or a still-published capture, even after revocation. Restoration alone doesn't hold
  the button off.
- Kumo's own window is covered while he sits in it. [His puffs' sheet](kumo.md#the-puff-trail)
  has no slot, so a capture and [his pull](kumo.md#the-pull) refuse each other.
- On Windows a window's open menus and tips are windows of their own, and Windows doesn't cover
  them with it. NativeShell opens such a tip by itself for a cut-off text. So each slot's exclude
  and restore take in every window of the UI thread that its window owns, at any depth, and every
  menu of that thread, since Windows doesn't say which window a menu opened over. An exclude
  answers done only once Windows reads every one back as excluded, one that closed meanwhile is no
  failure, and a restore puts each back as it was. From the exclude to the restore a hook on the UI
  thread covers each window that opens over a covered one as it is created, and each menu then and
  again before it shows, and destroys one that Windows won't cover. An owner whose setting can't be
  read counts as covered. A press in Kumochi's own window doesn't end the screen watch, so a menu
  can open under the lease.
- Typing and host handoffs do not open a new surface while a published capture can still take a
  frame. Whatever ends a published lease (its display, watch or link invalidated, or a cover
  that fails inside the lease, such as a drawing host that ended before its own exclude landed)
  ends it without restoring affinity early: `Capture::next` asks no restore, and the drawing host
  still opens covered under that lease, until the matching capture end or the original lease
  deadline. A queued `ExclusionLapsed` or a reconnect is not proof of retirement.
- The pop-out's pinned marker identifies the same HWND even while minimized. The exclusion
  adapter can read back affinity on that HWND; this does not prove uninterrupted exclusion
  through a real minimize and restore. Until that proof, image capture refuses while the pop-out
  is open, including before it can minimize. After hide, the retained HWND's binding and affinity
  are still required; a logical close is not proof that the window is gone.
- A failed snapshot or exclude, one still out at the 250 ms acquire bound, a lost UI route, the
  link's failure or reconnect, the quit and the lease's 3 s deadline each revoke it. Its restores
  are asked; a failed one stays as debt, which refuses the next lease until the deadline, or a
  later revoke, asks it again and it lands. Debt made at or after the deadline, the deadline's own
  failed restores included, waits for a later revoke: a link state, a placement, a typing open or
  the quit. A lost route is final: an ask the UI thread drops unanswered revokes any lease, granted
  or not. An ask the UI thread never gets to isn't lost; the bound fails a snapshot or exclude, and
  a restore waits.
- Every scheduled pump wake arrives as `Woke`, identified only by its instant, and a tick from
  another clock carries none: capture re-arms only the deadline its own wake matches, and asks
  it again only when that delivery came before its instant.
- `CaptureDone` or `CaptureFailed` for the lease's own connection and input releases it.
  `ExclusionLapsed` goes to the brain once, only for a published lease, one a hold's
  `ScreenRelease` or a pictured typed turn named, that stopped protecting capture before its
  capture ended.

The drawing slot is the renderer's host, not a window, so the pump answers it in place: a
snapshot reads the host the painter hasn't proved gone (`Painter::unproved`), and an exclude or
restore goes to the stage as the painter's request. Each receipt answers only the ask its own
request was sent for, so a stale `Excluded` never answers a later lease; a send the painter
refuses, with one of its kind still out, fails the ask at once. The host opens covered under the
lease in force, and that open binds the slot, so the lease isn't granted again until the stage
confirms the host's cover. An open that fails revokes only the lease it was asked under, and a
host proved gone, by its retire or by a stage that destroyed it as it stopped, frees its slot
with nothing to restore. A host the stage left behind holds its slot as debt until it is proved
gone. Each pump turn ends with that exchange (`Shell::exclusion_turn`), after the drawing's
settle.

```mermaid
sequenceDiagram
    participant C as Capture (lease)
    participant S as Shell::exclusion_turn
    participant D as Drawings
    participant R as Stage
    C->>S: Route::Drawing(Snapshot)
    S->>D: unproved()
    D-->>C: Read(host)
    C->>S: Route::Drawing(Exclude)
    S->>D: cover(ask, host, lease)
    D->>R: Exclude { request }
    R-->>D: Excluded { request, ok }
    D-->>S: Bound::Answered(ask, Done)
    S->>C: drawing_answered: Granted
```

A screen hold's release asks for a capture, as does a typed message sent with the screen
(`Admission::Typed`, below). For a hold, `released` gives a `Cover`, and `hold_cover`
stops the line, takes its sampler and requests the capture under the release's `Admission::Screen`;
a refused request, or a watch that left the wait as it was asked, refuses the release at once.
Each ticket lives in one `WatchPhase`: `Covering` holds the cover, `Starting` the watch, and
`Listening` none. `advance_watch` waits while the cover is acquired, then reads the release
counter (`Watch::RELEASE_COUNTER`), after the last exclude, through `covered`, and starts the
screen watch if `holds` passes; `WatchStarted` answers `watched`, which checks the current target
and the hold's still-live offer before sending the one `ScreenRelease` and publishing its lease.
A lost offer returns the lease instead. The watch's one exit, once it isn't current or its
hold's gesture is over, answers the phase's ticket (which refuses the release), stops a started
watch and gives back a granted lease, or a cover still acquiring for a hold that ended. The
hold's words wait for that answer (voice.md), and the lease's own lifetime bounds it. The link's
`ScreenHolds` for the current pair and the model catalog are kept for the offer. Each event is
settled on its own: `screen_moved` observes the target when the Runs epoch or link choice
revision changes, and takes back an offer that no longer holds before exclusion can advance
a release. A choice-only change republishes a still-valid offer under the new revision without
asking the brain again. The settle checks again after chat retargeting, then publishes the offer
with `screen_settled` only after posting the views, including the composer chip. It stops a
hold's line once the notice isn't `On`. `apply` and `native` run that same observation before the
exclusion they advance themselves, so no release advances under an offer the event already
withdrew. A move away and back inside one batch is a loss. The keys mark
an end continuous
only when they read it in the layout still in front with the talk Esc trusted once it went back;
`NshLive` checks that mark with the keys' stamp, and never reads the Esc trust again: trust lost
later isn't seen by a release already in flight, since only rebuilt keys move the stamp.

The UI thread makes core's `ScreenSources` when the app starts, beside its other watches, without
registering for input (`platform/screen_watch.rs`, one owner for every system; on Windows that
spawns the mouse worker). Only after exclusion is granted does the UI thread synchronously start
them. On Windows the mouse Raw Input registration and foreground hook supplement the proxy's
keyboard and lifecycle notifications; on the Mac a global mouse monitor and the workspace's
notices supplement the hold's event tap ([presence.md](presence.md#the-macs-sources)). A start refused for good (`Unstarted::Gone`: the worker
ended, or the platform has no sources) disables screen release for the run, not the dock. One
refused only for now (`Unstarted::NotNow`: the worker's window isn't published yet, another
component holds the mouse, a stop left something behind, or the change came first) ends only that
hold voice only, and the next release starts the sources again. The Mac's only refusal is
`NotNow`: its tap doesn't hear what is typed, or a source couldn't attach.
No mouse move or hover invalidates the watch.

The acknowledgement names the lease it started, and is made by `platform/screen_watch.rs`'s
`answer`, which every system's adapter shares: it starts nothing when the bit is already set or
no sources are ready, and stops them again when the pump is gone. Release readiness also requires an open
matching session and input, unexpired cover, and unchanged watch and display generations.
The display's bit is a marker that each system's dock keeps in `platform/screen_watch.rs`'s
`Display`. The pump is told of one when the dock is first placed, and refuses a capture until
then or once it is set. A Place sets the old marker, and the dock it leaves placed gets the
next; a dock that hides has none. On Windows the proxy also sets and replaces it on a display or
DPI change, and sets it at its destruction, before notifying the pump. On the Mac a display
change replaces a placed dock's marker first too, then places the dock again; inside a bar
preview's move that Place waits for the move's end. Without the drawing owner reading these bits never clears them, so a queued wake or
late acknowledgement can't hide a change, and revocation stops the sources and restores the
covered windows. With the drawing owner the release watch reads the presenter's watch instead, and
revocation restores the windows and leaves the sources to it ([Screen marks](#screen-marks)). A
ready watch alone neither authorizes a hold nor sends a release.

The worker creates its message window asynchronously, and the synchronous start refuses instead
of waiting while the window isn't ready. So it is prepared at start, long before any release: when
the first dock snapshot prepared it, a fresh app's first screen hold started the sources about a
millisecond after the worker was spawned, often before its window existed. That refusal is
`NotNow`, so a window still late would cost only that hold its screen.

### Screen marks

A screen hold's answer can mark the screen ([scene.md](scene.md#screen-scenes-in-the-shell)). The
presenter inside `Drawings` is the screen watch's one owner and its only writer, and who starts the
sources depends on the build:

| | Refused (the shell doesn't draw) | Drawn (the shell draws) |
|---|---|---|
| Who starts the sources | the release watch asks `WatchAsk::Start` on its own bit | `marks_released`: the presenter's `screen_released` starts its `Relay`, which asks the same `Start` |
| What the release watch reads | its own bit | `Presenter::screen_unchanged`, which never takes the bit |
| Capture ends after its release, nothing changed | sets its bit and asks `Stop` | nothing: the presenter keeps listening for the marks |
| The release isn't sent, its capture fails or the answer goes without the picture | sets its bit and asks `Stop` | `marks_dropped`: the presenter's watch ends and stops its sources |
| Any other exit | sets its bit and asks `Stop` | nothing here: a change its sources saw, lost keys (`MarksDropped`) or a quit (the presenter's shutdown) ends the presenter's watch |
| Marks | none: the refuser refuses screen scenes | shown under the presenter's watch |

`ReleaseWatch` picks its arm, `Unchanged::Own` or `Unchanged::Presenter`, once per release; the
`Own` arm is a `shortcut:` that goes when drawings are on in every build (OSC-956). Reading the
presenter's watch rather than its bit matters: the presenter takes the bit on every data frame, so
a click during the capture that a frame read first would otherwise never revoke the lease. The
capture stays invalidated for that release even if the presenter keeps listening to clear
already committed marks on a later event.

`drawing/marks.rs` holds the rest. `Relay` is the presenter's `Sources`: each start and stop is a
`WatchAsk` for the UI thread under the release's lease, which the pump hands on after every drive,
and the UI thread's `ScreenSources` answer it as before. `Watched` is the run origin, a hold's
gesture or a typed send's turn, whose release the watch was told of. The pump tells the presenter:

- `marks_display`, then `marks_released`, as the covered release starts its watch, with the
  primary display as it reads then and the newest run named so far. Where the system has
  `Watch::FRONT_WINDOW` (the Mac), the release also reads the window in front, and it is read
  again as the watched run is named and before each of its steps until its marks show
  (`marks_step`); another window there, or none readable, is `marks_changed`;
- `marks_run` on every applied `RunState`: the watched hold's first state names its run, and one
  that Esc or a delete fenced off drops the watch;
- `marks_changed` on the hold owner's `MarksChanged`, at the next hold's recognition, and first on
  every press of Esc, which was decided with the marks up;
- `marks_dropped` on the hold owner's `MarksDropped` and `ReleaseFailed`, and on the current
  pair's `CaptureFailed` of the hold and `HoldScreen` with anything but `Screen`; `marks_dropped_for`
  on a typed turn's `CaptureFailed` and on a pictured send that ended before it was written;
- `marks_display` on each `Display` placement, with the primary display as it reads then (marks
  show on the primary display only); a placement after the first is a changed screen too, so
  `marks_changed` comes first, whatever the display reads now;
- `marks_ended` after any link event that let `Runs::take_ended` give a run, whose terminal state
  and `RunEnd` are both in: its shown marks go 60 seconds later, and the watchdog is armed for
  that limit. The pump's due timer ticks the presenter at the
  timer's own `now` (`owner::watchdog_fired_at`), so the marks go at the limit and not a tick
  before;
- `marks_off` when the current pair's `ScreenHolds` first says the setting was turned off
  (`Runs::holds_turned_off`), so a typed message's marks outlive later states: marks that
  are up go, and none shows for a hold already released;
- `source_woke` on `ScreenWoke`.

While the answer on screen lost its marks to a changed screen (`Presenter::marks_skipped`), the
peek's second line says "Marks skipped: your screen may have changed" in the glance's place, though never
over a failure's line, Esc's Stop or Clear, or a hold's warning. A live hold whose screen was left out
says why there first (`Runs::hold_screen_text`), over two lines as a drawing notice does, until its
answer starts: from the hold's start for a model that can't be sent images, else once the release is
refused or the brain's `HoldScreen` says so.

A lost session forgets the watched hold. A drop or a run's name redraws nothing, and the pump's
settle only schedules the watchdog already armed. Each step's marks appear as it commits; they
aren't timed to the spoken sentence. Unchecking the screen box doesn't clear marks itself: they go
when the brain's `ScreenHolds` says the setting is off.

### Dismiss one drawing or mark

The docked typing panel's **Dismiss one…** opens a focused picker. The shell publishes availability
only when it changes, from the drawing owner's repaint sample and receipt and the same eligible
targets the picker lists. A failed display read is retried on the next changed sample, not on an
idle pump turn. With no target or no working connection, drawing host or stage, the button is not
mounted. In a tall panel its place between the header and the conversation keeps the same height
without it, so the conversation and composer do not move. When the panel can't fit everything
under it, the empty place closes (`Room::tight`), and the content moves down when the button
comes. The header stays where the overlay
draws Kumo; Settings and the task list keep their whole height.

A panel under 240 points tall times the text size, by its own window's height, has no room for
that row (`HeaderEnd`): **Dismiss one…** becomes a header icon too, before **Open as window**'s.
Each keeps its whole name for a screen reader and in its tooltip. Where only one fits it is
**Dismiss one…** if available, otherwise **Open as window**.
Under about 335 points wide, or 410 at 150% text, neither fits. Point at the drawing or mark without
clicking, then activate **Dismiss at pointer** with Enter, Space or an assistive action.
The picker also lists the choices with their approximate location. A drawing is named by its own
title (`Presenter::dismiss_title`, the model's words, so never logged), or by its number when no
readable title is left without control and direction characters. Titled drawings in the same place
also say their side of each other (left, middle or right; upper or lower when they are further
apart that way), and so do untitled ones. A titled one that still shares its place and side
with any other row, a mark's included, adds its number: two long titles can be cut to the same
words, and a title can read like a numbered name. Names start at the same edge of their rows.
A titled row keeps its location and number at the far end. Only the title is cut to fit, and the
button's accessible name has all of both. A failed cursor read
closes the picker without a selection. The instructions stand beside Kumo, in a row as tall as the
header or taller: the overlay draws him at the side the layout starts at, at one size, whatever
the text size. Esc cancels and returns focus to the opener, or to the
selected tab if the opener went while the picker was open. An availability change does not close
an open picker. If the opener itself had focus when it went, focus returns to its replacement if
one has mounted, or moves to the selected tab. Otherwise focus stays where it is.
Leaving or reopening the panel cancels without pulling focus back.

A visible hold trail blocks the picker while it is sampling or waiting on the capture, but
the picker can list drawings again as soon as the trail starts fading.

The drawing owner lists every card and mark on screen, whatever steps of theirs wait to be shown.
It rechecks the connection, host, stage and display, including the display watch's generation and
sticky change bit. Then the two ways to choose differ:

- **The pointer** is good only for the exact submission it was offered, confirmed whole by the
  painter, and for a card with no step that has arrived and isn't shown. It names the revision on
  screen and is never asked again. A miss or an ambiguous overlap without definite ink does
  nothing. A pointer over the typing panel cannot select ink behind it.
- **A listed choice** is good while the same drawing is still up, so it works while drawings move
  and while they are still being drawn. The offer keeps each target's birth, the frame epoch its
  scene took its slot at (`Presenter::dismiss_birth`): steps and edits keep it, and another drawing
  under the same id has another. A mark must also still be in its scene.

A listed card's dismissal names the newest step the shell has received and the last cut it has
applied. The brain ignores a stale one and answers nothing, but a scene it dismisses gets no more
steps. So a newer revision that arrives after the dismissal says it was ignored, and the presenter
asks once more (`Presenter::dismiss_again`). Stopping the answer or losing focus doesn't take the
choice back. It ends when the drawing goes, the brain reconnects, or the request never got into the
queue, so a much later step can't take a drawing by surprise. A cut still waiting behind a step
isn't in the first request; the second one has it.

A choice that no longer holds dismisses nothing. The pump offers what is up now
(`Next::DismissAgain`), and the picker opens again with a line, also spoken, that says why: the
pointer is sent to the list, or the screen changed. The focus goes to the first choice.

The focused picker owns plain Esc before other owners. Windows stamps it in the existing
keys dispatcher so the shared screen watch does not see it as an invalidation or clear a
pending change from another source. Ordinary Esc and other watch boundaries do not change.

### A typed send's screen

`shell/chat/screen_send.rs` covers a typed send that asks for the screen, as a hold's release is
covered ([screen.md](screen.md#a-typed-sends-cover)). The pump owns the box's check, a `ScreenCheck`,
and the box draws `ScreenShown` from it: what a press of the button would tick or why it is off
(`ScreenWhy`), the check a message now includes, and why the last one was dropped. With the
show-screen switch off the reason is still the model's (`ScreenHolds::TypedOff`); it's the setting's
only while the switch isn't known to be saved off. `ScreenInput::Include`
hands back the offer the button was drawn for, and the pump ticks it only while that is still the
offer. A message carries at most one picture, so no screen is offered beside an image or while one is
being chosen; nor is it while Chat is open as a window, which no capture covers yet. Where the
system gates the screen, the button is off while Screen Recording read off, and then while the
keys are lost for want of Input Monitoring, each with its own line; where Input Monitoring's row
already reads on, that line says to quit and reopen Kumochi instead, since allowing it again
wouldn't help. Either is named only while
the model takes pictures and the setting is saved, so nobody is sent to grant what wouldn't help.
After macOS refused a screenshot while Screen Recording still read on, the button stays on and its
name adds that macOS didn't allow the last one (`ScreenShown::refused`), until one is taken: only a
send finds out whether macOS allows them again ([permissions.md](permissions.md), "Screen Recording").
The pump reads Screen Recording once as the box starts to show the button, with its visit or as
the offer appears in one (`compose_settle`): a reused panel can take focus before its visit
exists, so the view can't be the one to say so. The button adds only its window taking focus
(`Input::Looked`), never the box being typed in, and no read asks
([permissions.md](permissions.md)).

A settle drops the check once the offer it was ticked under is no longer the offer, a new revision for the
same model included. One line says so, whatever the cause; its text stays mounted, so a screen reader
hears it change, once a conversation (`said_once`). Windows says nothing for a box that mounts with the
line already up. It stays with its conversation's draft until that
box ticks or unticks, or the draft's frame goes (`Model::sent`), so a check dropped while Settings shows is
still told on return, and a press that asks about a working task, or is refused, leaves it. A committed clear of Kumo's chat drops it the same way while
that chat is selected, and takes back a send being covered (`Shell::screen_cleared`). The check counts
its chat's clears (`Runs::chat_clears`), so a button drawn before the clear and pressed after it ticks
nothing. A press carries the check its box showed (`Seen`), so one
made as the check came or went is refused (`TypedScreenOther`), and the next one sends what the box
then shows. A send that would go now or later, decided in a moved context, is refused rather than
sent plain; so is one whose context moved while it was covered. `ScreenInput::Remove` takes back the
send its check was for as well, whether it waits or is being covered. A ticked send that waits for its
pair, while it registers or Kumo's speech drains, comes back refused if a settle drops the check
meanwhile. A covered send keeps its custody permit, so its slot takes no other press until it
goes; then custody clears the field it was pressed at, and a refusal brings its words back with
one notice. Esc takes it back with nothing written, gives the lease and the permit back and leaves
the words and the check in the box. Esc after the write, which the brain answers by refusing the turn,
ends the same way: nothing is said, and the check comes back with the words once the field answers for
them untouched (`Model::stopped_settle`). A refusal that carries a reason, such as a display the
worker refused, and crossed that stop ends so too: the stop is the person's, so its reason isn't
said. Words that wait behind Restore, in a conversation the box
has left, or beside an image attached or being chosen since (`Compose::imaged`) come back without it,
and its line says so there. A ticked press that would stop a working task is refused before any cover,
so its check stays too. The lease is
requested as `Admission::Typed`, whose watch starts with no held talk keys. That is safe: the
Windows watch counts only key-downs in a foreign foreground, and `held` only suppresses repeats of
talk keys, so an empty `held` can only end the watch sooner, and typing into the box never counts.
