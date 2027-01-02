# Dock, tray and hold controls

[NativeShell shell guide](shell-nsh.md#shell-guide)

## The dock

The dock keeps its overlay attributes: no frame, never focusable or activated, `AboveDock`
(topmost), click-through, transparent, without a shadow or a taskbar entry, and neither resizable,
movable, minimizable nor maximizable. `closable` keeps its default: the quit's close route doesn't
read it. The settled 64 × 6 pill and the card, 480 × 92 at Medium and the default text size, share one overlay. Both are drawn from the same physical
`Position::peek_shapes` that classifies input. The dock envelope
contains the corridor and card, with 32 logical pixels of room, and 78 above the card for Kumo
and its light, clipped to the work area. Only the window grows for Kumo: the card, the band and
every hit row stay where they were.
The proxy uses this smaller bitmap. The click-through overlay covers the union with the panel
from the first placement. Hovering, opening Chat and withdrawing never move or resize either
window; a previously presented peek stays at the same screen coordinates while the next frame
is drawn. The view converts rectangles and radii to points relative to the overlay, not the proxy.

The UI thread keeps what the dock is sized for beside the desktop's area (`shell::peek::SIZES`): the text
size, the lines a wrapped hint adds and the two widths at default text (`Widths`, 340 and 520).
`dock::place_for` changes one of them, which is all a caller with another width has to do, and
`peek_shapes` is the one place that turns them into sizes: the width, times the text size, inside the
work area's limits ([presence.md](presence.md)). So the peek and the panel follow the text size while
Kumochi runs. A change goes to the placed dock through `Dock::place_again`. It tells no display change,
so a screen capture in flight and the marks on screen stay. The dock keeps its size while the bar or
Kumo is held, a drop waits for its replay, or the open peek is pressed or under the pointer
(`PeekPointer::area`), and takes the newest one as that ends.

The resting pill takes the theme's background immediately, including its first visible
frame. Only its separate state light and ring ease with a mood change. Ready has no light.
Needs you adds a ring in Day. A standing task notice changes the light
and the tray's status word without opening the peek. A new failure opens it briefly.

At rest, only the 96 × 24 band against the edge takes input. Hover opens the peek; its
corridor and rounded card then take input too. An ordinary click on the band does nothing.
A touch or pen tap there holds the peek for six seconds. A click in the rest of the corridor
or the card requests the Chat field, except on its button: a Retry link, or Esc's Stop or
Clear. Rounded-corner gaps pass through even during the 260 ms leave grace: crossing the gap
needn't close the card. A recognized hold
keeps it open independently. The shared `Surfaces` reducer keeps one deadline: a later,
shorter grace cannot cut a failure's six seconds short. A stale timer only asks the reducer
to check the current time. Only the explicit typing route can take the foreground.
Both docks feed these rules through one `shell/pointer.rs` (`PeekPointer`): hover told once,
with a held peek's leave hidden, a press owned by its shape until a matching release, and a tap
that stays on the band or corridor within six logical pixels. Each system's input surface finds
the target and feeds it. `PeekPointer` also owns the bar's `BarDrag`:

- `dragged` turns each step into what the dock does. `Previewed` and `Lost` draw it again.
  `Clicked` tells a click. `Dropped` tells `BarReleased` with the saved place it left, and that
  drop holds its preview until its stamp is replayed.
- A Place, a hidden dock, a presentation whose `Presentation::ends_drag` says it wants no peek,
  and a display change each cancel the drag. Each dock makes those calls itself.
  The Mac's dock tests pin the first three.
- `DockGeometry::shown` builds the dock at the preview while keeping its saved place.

The input surface, a capture lease on Windows and the pressing panel on the Mac, stays with each
system.

On the band or corridor, a press can also move the dock. The proxy takes mouse capture
without activating; the shared drag owner latches after six logical pixels. During a drag the
peek closes and the pill follows the closest edge. These placements are previews, not settings.
Only the initiating release saves: clamp to the usable edge span, snap to a named place within
24 logical pixels, or keep the fraction in `Along`. Cancellation restores the saved placement;
loss of capture is never a release. A press on the card cannot move the dock.

On Windows a nonactivating proxy can miss an up outside its window. Before taking capture,
it checks whether the physical primary button is down, respecting swapped buttons. If it reads
up or cannot be read, the press stays an ordinary click: it cannot start a drag or save.
Once a drag is admitted, a timer on the proxy (16 ms) and the Mac's watch (a tenth of a second)
check the button independently of drawing. Both feed one rule in `shell/pointer.rs`: the check
after the button first reads up gives a late release time to arrive, and the next one in a row
with nothing queued ends the press. A release still queued is real and only waits to be
dispatched, which the Mac's default-mode watch can run ahead of, so it is given ten checks (about
a second on the Mac, 160 ms on Windows) before it counts as lost. These are two consecutive
observations, not a wall-clock deadline: a run loop that doesn't run the check holds the drag
until it does. So a release still queued after ten checks counts as lost: a stalled run loop
cancels the drag instead of dropping it. A check that finds the button down starts the count
again. An unreadable state on
Windows cancels at once; it cannot save, since Windows also returns zero when the foreground
thread is inaccessible. Only the proxy's matching button-up is evidence for a drop. The watch
ends with the press.
If the watchdog cannot disarm, the proxy still owns capture after a refused release, or Escape
unregistration is uncertain, the bound proxy retires without saving. Capture transferred to
another window is an ordinary cancellation. A confirmed preview clears the proxy's hover latch
even if its bounds did not move, so the next move after settlement can reopen the peek.
The hit region never widens
to cover another app, and the gesture neither installs a global hook nor uses the screen watch.

The connection's settings carry the saved `DockPosition`. The pump keeps the core's `Settings`:
a settings event goes through `receive_and_replay_dock`, which also sends a
position picked while offline, and an error on the current connection through `link_error`, which
puts back a refused save. Either way the pump wants `dock_position_choice`, so a snapshot older
than a save still out doesn't move the dock back. The pump hands it to
`presence::dock::Dock` ([presence.md](presence.md#roles-and-surface-bindings)), which asks
`Place` once the bind is confirmed. Nothing shows before both. One request is out at a time, a
placement due by `ANSWER`; a newer position waits for its answer. On the UI thread, `Place` checks that the
surface is still bound (else `Gone`), makes the core's hit proxy at the first placement, reads the
primary monitor's work area and the window's DPI fresh, and tries up to three times in that
turn: upload the settled mask, place the nonactivating overlay if its rectangle or visibility
changed, then show the proxy above it. A placement counts only once Windows reads both
windows back as shown and topmost at the requested rectangles; otherwise the line is closed and the answer is `Os`. A proxy
that could be neither hidden nor emptied answers `Refused`, which stops the dock for good. The
proxy's window destroyed from outside is told to the pump as the surface's `Destroyed`, and the next
placement answers `Gone`.

On Windows, NativeShell's `WindowPointerEvents::BoxNone` samples the cursor and switches
transparency for the entire window. This was measured on 0.8.0; 0.12.0's code for it is unchanged.
In a native point-ownership check, the clipped corner and clear margin belonged to the overlay
while the cursor was over its child; with the cursor over the corner, even that child belonged
to the window underneath. This is why the visual window
remains click-through. The proxy's per-pixel mask instead uses the disjoint spans of each row
from the same shapes that are drawn. Each bitmap upload includes its size, even when the
window stays put, so Windows refreshes the hit area as the dock opens or closes.
Once the panel confirms its show the mask is empty; the overlay still paints the panel card
but owns no input.

The bound window handles DPI, display and work-area changes. It re-places a visible dock at its
current position, growing the proxy bitmap before moving the overlay; the proxy HWND, tray and
key registrations stay live. NativeShell receives the resulting rectangle instead of first
showing Windows' suggested DPI rectangle. A display change nested inside a move is reconciled
before that turn returns. A hidden or retired dock isn't reopened.
If Windows refuses the refresh, the line closes but keeps its tray, keys and wanted position
for the next placement or display change, and the pump, told `DockPlaced(None)`, asks the place
again once unless a quit is under way. Only a proxy that cannot be hidden or emptied is retired.

The window is shown by core's `SetWindowPos`, not by the framework's own first show, so the
framework draws after it receives the confirmed geometry. The proxy can own the settled shapes
before the engine paints them; window bounds do not confirm a rendered frame.

On Windows the link and the first Direct3D device start independently. A `Place` that finds the
device pending still makes the hidden proxy, tray and keys. It sets no position, so even a
display change cannot show the dock. Once the UI thread adopts the device, `PlaceReady` lets
the pump ask for the newest wanted position. Neither readiness nor a settings change by itself
shows a window. The only default position is still the cold link failure's Retry route.

A placement that misses its deadline has failed, and a `Hide` goes out behind it unless a newer
position is wanted. The one second includes waiting for graphics. If the device arrives after
the deadline, or arrives in time but the resumed move then expires, readiness allows one fresh
placement behind that undo. It never answers the expired request. A failed
graphics start answers `Os` and leaves the tray available. A `Hide` is an undo, so it has
no deadline: it stays out until it is answered
or the surface is gone, its answer counts whenever it comes, and a newer position waits behind it.
A `Hide` that Windows reads back as still shown answers `Os`, and the dock stays `Uncertain`.
The quit stops the placing, so a placement out ends and nothing more is asked, and retires the
binding at once, posted on the UI thread behind anything already posted; it asks no `Hide`.
`Retire` drops the proxy, whose window goes with it, so it takes no more clicks, hides the dock if
Windows lets it, and answers `Done`.

A placement's `SetWindowPos` resizes the window, and the pin's `WM_SIZE` can then run a later
closure inside it, a `Retire` or a newer `Place` or `Hide` among them. So each `Place` and `Hide`
takes the dock out of its thread-local cell for its turn and holds no borrow across a Windows call.
A `Place` or `Hide` that finds a turn open touches nothing and is handed back unanswered, and
the root asks it again behind the turn, still by its own deadline. A `Retire` or the
marker's end inside the turn marks it, and the dock is dropped as the turn ends, never put back:
its proxy's window goes, and the dock hides unless its marker went. A turn that answers `Refused`
drops the dock the same way, so a proxy that could be neither hidden nor emptied doesn't keep its
band. The proxy ignores a `WM_CLOSE` from anywhere, as the marker does.

### Kumo on the peek

While the peek is open, Kumo sits on the card's top edge with its state's word in the card under
it, drawn by a shader in the same overlay ([kumo.md](kumo.md#the-shader-kumo)). Neither takes
input: the proxy's rows are the card's and the corridor's, as before. The pump tells the root
Kumo's facts as `Next::Kumo`, once per change: the link's state, a task at work, a completion's
hop with what follows it, the standing notice, and the main chat reply's
[expression](reply-mood.md) from `Runs`, with its Done window's end as what follows it. A
completion's hop hides the expression, so at most one of those ends is ahead; the presenter wakes
at it ([kumo.md](kumo.md#expressions)). Beside them, `Next::Heard` hands the root the gate
owner's `VoiceLevel`, the pending hold's or else Welcome's microphone check's, once as it begins,
and a fresh silent one once neither holds the gate, so an ended hold or check leaves Listening's
light at 0 even before its own level clears.
Kumo is Speaking while the output presents a reply on the
open pair: each turn reads the output's speech lease (`Shell::read_speech`) by one
rule. A busy output keeps only a lease still live for this pair, and the pump's own wake tries
again after 10 ms, doubling to 80 ms; it never sleeps. The playing run's
[expression](reply-mood.md) comes from `kumo_reply_expression`. The lease's end isn't told as
what follows, since the speaker moves it on as audio plays: the pump wakes at the end it read,
reads the lease again, and tells Kumo quiet, and gives plain Esc back ([Held Esc](shell-composer.md#the-message-box)), once it
is gone. Only the earliest wake is owed at a time. A stop leaves the lease to the output, which
ends it once the audio has stopped; the Tick of that output change is the turn that tells Ready.
While Kumo speaks and plain Esc is wanted, neither refused nor failed (`escape_held`), the peek's
state line reads "Speaking · Esc to stop" (`peek-speaking-escape`); a refused or failed plain Esc
leaves "Speaking" and the peek's own Stop control.
Before the first `Connected` the root holds
`Told::UNLINKED`, which shows Offline. The view mounts in the turn that asks for the peek, on the
bar and before the card moves, and goes with the peek, so a
closed peek keeps no pose animator or shader view, and the window's shader device opens at the
shortcut's key-down or the first peek and closes once nothing has used it for one to two minutes
([kumo.md](kumo.md)). A Gate preset starts its clock once on the first confirmed placement of its
requested form: the resting pill or the open peek, not the panel. The bar, tray, and peek
read that same epoch after reflow or reopening. The root tracks the mood independently:
a completion schedules one wake to restore the standing notice in the light, tooltip and card.
The second row reports voice configuration
and the saved default model only when known. A failed shortcut or connection has its own
wording; only an offered link Retry is actionable. Task titles and model names aren't logged.

`ui::attention` gives the five turning shader styles the latest native pointer point inside their
own window. Welcome, the panel's About and the pop-out (Chat header and About) observe their
existing content root. The click-through dock uses only moves the confirmed native peek proxy
already owns. Transparent or unowned areas and the Mac's hover-only approach strip supply no point.
Current and reduced motion publish no pointer position. Exit, blur of a focusable window,
hide or disposal drops the point; a later native move is required to set another one.

The sealed Connections input reports only focus. Any mounted turning shader can avert while it
holds focus, including in a different Kumochi window. Pointer samples are discarded during aversion
and are never logged, sent over the link or saved. The dock wakes on native moves with a one-slot
notification, not a cursor poll. No new input target, focus stop, or accessibility element is added.

One 150 ms path moves the card between the pill and its settled bounds. Growth uses
NativeShell's `EaseOut`; shrinking uses `EaseIn`. Kumo follows the card, and his light touches
the edge on the way out and back. For the docked panel, `Reveal` gives Kumo about 100 ms to
travel. The tabs fade in at full size once he is seated and clear before he returns to the pill.
Reduced motion keeps the geometry still and fades the card linearly over 120 ms. Neither mode
uploads a new hit mask on an animation frame.

An opening mounts and first lays out what it shows in the turn that asks for it, before the card
moves: Kumo's view (`kumo::place` stands him on the bar's centre at no travel), the card's first
line, and the surface itself (`Reveal::bounds` gives an asked peek or panel its starting bounds
before its picture moves: the bar's, or the whole card's under reduced motion). On a peek,
plain Kumo travels with the card and [takes on shading at rest](kumo.md). The path's frames
then move and fade a card whose words stay as they are; a row or a line that changes while it
opens still mounts then. Mounted inside the motion, Kumo on its first frame and the words about
60 ms in, they cost it frames: on a 120 Hz MacBook Pro display an opening's largest frame gap was
16 ms with 1.7 late frames, and is 8.4 ms with 0.2 to 0.4. The mount, about 15 ms, now comes
before the first frame. That frame is drawn about 30 ms after the pointer instead of 11 and shows
the card where the second frame used to, and the opening settles when it did.

Words that change as the peek is asked to close reach the card before it moves, so they say so
(`PeekCopy::closing`). The card keeps the ones it had until it is asked to open again.

Mounting isn't showing. The first line mounts only for a peek, never for a panel asked for from
the bar, and an ask withdrawn before its first frame takes the mount back. The line is drawn, and
exposed to a screen reader, only once the words show and the card's clip has passed its centre,
so a card growing up from a bottom bar never shows the line's lower half alone. The words' group
is exposed to a screen reader only while the words show.

### What a screen reader hears

The peek never takes focus, so a screen reader hears it only through an announcement. The
shared contract is `shell::Announcement` and its rule, `PeekVoice`: each time the confirmed
geometry opens the peek (no Chat panel or drag preview), the pump owes one `Next::Announce`.
While it stays open, a newly displayed completion or failure speaks. Completions and run
failures use the connection and run identity, so two runs can both say “Done” or the same
failure. A refresh, a change to the task title, model or Retry offer, or the return to an
existing Needs you notice after a completion doesn't speak. That alert carries only the
localized status, never the task title.

Why a live hold's screen was left out is announced once for that hold, while the peek shows it and
only once the keys are up, since the hold's open microphone could take the words down as the
person's own. It follows the status when the peek opens with it. A repeated event, a changed reason or another opening
doesn't say it again. An answer that starts before the peek has said it doesn't take it away: the
reason is still said once, while the peek shows it under that answer.

A hold's reply that nothing speaks is announced too, whole and once, when it's complete
(`shell/reply.rs`): the peek's card shows only its newest lines. A reply that was stopped, came
back empty, failed in a task or broke off is announced as that line. It names no opening, so it's
said even after the peek closed, but not once Chat, a task or the window shows, a newer hold
began or the shell is quitting. `Debug` prints an announcement's length, never its text.

The adapter delivers in pump order and defers an alert during a nested native placement.
On Windows, before raising it, the UI thread checks the opening read back as shown, the pump's live
witness, and whether the link is quitting or restarting after an erase. Closing, replacing the
peek with Chat or a drag preview, losing the dock, or ending the shell invalidates a queued status.
This does not cancel speech Windows already accepted, but an alert UI Automation still holds names
nothing from then on.
An announcement is polite where the platform has a polite level for a window without focus.
There is no live region on the status sentence, where it would speak the title unasked. Chat
takes focus as it opens, so Narrator reads its composer, whose accessible name is its placeholder.

```mermaid
sequenceDiagram
    participant UI as UI thread
    participant Pump as Shell (pump)
    participant Win as platform::windows::announce
    UI->>Pump: DockPlaced(open peek)
    Pump->>UI: DockPlaced, then Announce(status)
    UI->>Win: say(status)
    Win->>Win: UIA system alert from the dock's window
```

On Windows the adapter raises a UI Automation system alert from a text element named by the
status and hosted by the dock's own window, on the UI thread, only while the dock is bound and a
client listens; Narrator says "Alert, Ready". What was measured on Windows 11 with Narrator, from
a shown window without focus: a UIA notification (three processing modes), a polite live region
change and a tooltip opening all reached a UI Automation client and none was spoken; the system
alert was spoken on each of three peek openings; a notification was spoken once its window was
made foreground. NativeShell's `announce_for_accessibility` raises its notification from the
app's hidden host window, which was silent too when measured on 0.8 (0.12.0 still raises it
there), so it isn't used. An event raised on a window's
host provider reached no UI Automation client, so the alert has its own provider, written by hand
because windows-rs's `#[implement]` can't answer an unsupported pattern with a null pointer. It
isn't agile, so COM calls it on the UI thread, and once the dock's binding retires it answers
`UIA_E_ELEMENTNOTAVAILABLE`. NVDA, JAWS and other Narrator settings are unverified.

On the Mac (`platform/macos/aids.rs`) NativeShell's `announce_for_accessibility` is the
adapter: its Mac backend posts `NSAccessibilityAnnouncementRequestedNotification` on the
application at medium priority, which needs no window of its own. The UI thread only reads the
confirmed dock's peek opening, after any Place; the witness, quit and erase checks and the call run on the
engine thread, where NativeShell takes it. `VoiceOver` hearing it is unverified.

### The tray

The dock's first placement adds the core's tray icon to its proxy: Kumo's outline in white on a
dark taskbar and in dark on a light one, as `SystemUsesLightTheme` sets it, at the system's
small-icon size. Each `WM_SETTINGCHANGE` re-reads that setting and swaps the icon, through
`TrayIcon::set_icon`, only when the taskbar needs the other one; Explorer's re-add shows the
current icon. If the executable lacks its icons the tray falls back to `IDI_APPLICATION`. Primary
activation toggles the panel. The surface reducer joins a tray click and the panel's departure
within 250 ms in either order so one click cannot close and reopen the panel. Secondary activation
opens the system menu. **Open Kumochi** opens Chat on the dock or returns to the existing pop-out;
**Open as window** opens Chat in the pop-out; **Settings** opens the pop-out on Settings, at
Privacy's screen switch. Its tooltip joins the display name to the localized state word, never a
task title or error detail.
The secondary menu anchors to the registered icon rectangle, including on keyboard activation.
If Explorer cannot report that rectangle, the menu does not open at an unrelated screen point.
Explorer re-adds the latest wording on restart. A refused icon leaves the dock without a tray and is
told to the pump. Its position check follows the last placement Windows read back. Retry is absent
unless the pump offered it for a permanent link failure. An available Retry is the
first item and has the same offer ID as the link on the card; an old press or menu can never
retry a newer failure. While the peek shows its Esc control, the menu leads with the same Stop or
Clear: the pump words it as it admits the menu, and the pick comes back as `Pick::Escape` with that
word and its connection. Once the peek no longer shows it, it only ends the holds a Stop marked, and
a Stop from before a reconnect does nothing. A pick goes to the pump: a
position is saved through `Settings` and wanted, so it moves the dock and the brain keeps it; Quit
goes through the [working-task question](shell-lifecycle.md#quit). The proxy's callback reads only the tray's own state,
never the dock, since the
pin's `WM_SIZE` wait runs posted closures that can let a message sent from another thread through,
so a tray message inside a turn still reaches the pump. The pump fences capture before asking for
the menu. The framework's UI task only arms one proxy timer; its procedure runs the modal loop
outside the framework's batch drain and outside a dock turn. Retiring the icon cancels its active
menu and returns any ticket that was still queued.
The dock's drop removes the icon before the
proxy's window goes, and `WM_NCDESTROY` removes it if the window goes first. After Explorer
restarts, the icon is added again; a refused re-add marks the tray lost. An icon refused at its
first add isn't recovered by `TaskbarCreated`, so that session has no tray menu, and the link's
`Failed` still quits.

When the link fails for good, can retry and the dock was placed, the pump asks the tray to offer Retry and
waits up to `ANSWER` for its answer. Only a tray that answers it shows Retry, with its proxy alive
and its icon not lost, makes the shell wait: the backstop's attempt limit is suspended until the
user picks. Anything else quits as before: an unplaced dock, no answer in time, a stale answer, a
lost tray, the dock's end or a refused placement, while asked or waiting. A Retry pick counts once:
the link tries again on the blocking pool, the attempt limit is armed again and Retry is removed;
the next failure asks a new offer. A refused re-add while waiting quits, so a duplicate
`TaskbarCreated` can quit a shell whose icon is still there.

### Fullscreen on the primary display

The Windows adapter takes one sample at startup, then resamples on foreground, candidate-window
and display changes, and when the shell says a window was activated that no event announced. Its
WinEvent callbacks run on the existing UI message loop and are removed
at quit; there is no fullscreen poll. The foreground application's client area must match
the full primary monitor rectangle in device pixels, not the work area. If the window retains
its maximized style, its outer rectangle must also match the monitor. Chromium sets those bounds
in fullscreen, while a normally maximized resize frame overhangs the display even when its
client area reaches every edge with taskbar auto-hide. A custom maximizer whose client and outer
bounds both exactly match the monitor is indistinguishable from fullscreen by geometry alone.
The adapter excludes the desktop and tool surfaces, and rechecks the previous app while the
shell's tray or typing panel temporarily has the foreground. Fullscreen on other displays,
background fullscreen, and exclusive modes without a matching window are not detected.

Only the process whose window is being checked supplies location-change events. A foreground
switch updates that subscription and reads the new window's current bounds. While the tray
menu or typing panel holds focus, the subscription stays with the previous app because its
window can still affect the dock. Foreground, desktop, minimize, visibility, destroy and cloak
events remain global. The same sample tells plain Esc whether a Kumochi window is in front, and the
pump the process in front when another app takes it (`NativeEvent::Front`), which takes down the
drawings shown over the last one
([Clearing drawings on an app switch](presence.md#clearing-drawings-on-an-app-switch)).

On the Mac, a full-screen app has a Space of its own. Shell-core's `platform::macos::full_screen`
keeps an invisible one-point window at the primary display's corner that joins every ordinary Space
and no full-screen one, and reads its `isOnActiveSpace` at the start, at each
`NSWorkspaceActiveSpaceDidChangeNotification` and when another display becomes the primary one. The
displays' other notices are passed over: one comes in the middle of a switch of Space. `CanJoinAllSpaces` alone
would put it on full-screen Spaces too; `FullScreenNone` keeps it off them. That is measured on
macOS 26.5, not documented. It reads once more half a second after the start, since a window made
under a full-screen app first reads as on its Space; the bar may show until then. A changed primary
display is read once, as it changes. AppKit posts the notice as a switch ends, so the bar goes once
the app's Space has slid in. It asks for no permission and polls nothing. A zoomed window stays on
its ordinary Space, so it hides nothing, and a full-screen app counts while its Space is shown, even
with another app in front. Kumochi's own full-screen window counts as clear, as on Windows, so
**Back to the dock** and double tap work from it. An app that covers the display and hides the menu
bar without a Space of its own reads as clear. A full-screen app on a second display hasn't been
tried.

`cargo test -p kumochi-shell-core --test mac_full_screen -- --appkit` checks it against a second
process's window, zoomed and full screen, and then against its own, so it needs the screen. Run it
on a change to `full_screen.rs` and on each new major macOS.

The pump passes the fullscreen observation to `Surfaces`, which treats an unavailable reading as clear.
Fullscreen hides the bar and peek, dismisses docked typing without restoring focus, and ignores
double tap. The tray remains usable, but cannot open a docked panel over the fullscreen app.
The dock starts each placement lifetime with an empty hit mask and draws nothing
until the pump asks it to show; keys and tray stay installed while the dock is covered. The
existing display-change turn places the dock again when the primary display, resolution or DPI
changes, without changing the saved dock position. Gate builds log aggregate sample and
unavailable-state counts at exit without reporting any window identifiers.

## The dock's keys

The dock's proxy also carries the hold keys (`Role::Keys`) through core's dispatcher
(`platform::keys::dispatch`). `platform/windows/keys.rs` owns them on the UI
thread:

- `KeysUi`, one per dock, is made before the dock's proxy and reads its messages before the tray
  does. The placement that makes the proxy arms Raw Input on it (`dispatch::arm`), after the dock
  it replaced has dropped. The dock's `Drop` stops the keys, then the tray icon, then the proxy:
  the keys deliver a `Reset`, which ends the hold and gives its Esc back, then `dispatch::disarm`
  runs while the proxy's window lives. Raw Input, the session watch and the desktop hook are the
  process's, so one armed dispatcher per process is this shell's own invariant: one dock per UI
  thread, armed only after the last one dropped. An arm that still fails tells the pump
  `KeysLost` and loses the hold (below), so no later dock arms either.
- The hold the keys feed (core's `Fence`, `NativeKeys` with its `Live`, `HoldPresses` and
  `TalkEscape`) lives on the UI thread for the process's life, so a rebuilt dock's gestures stay
  newer than any the link's collection gate has seen. It is shared code, `Hold<K: ChordKeys>` in
  `src/keys.rs`: a system's keys lend it the talk Esc, whether the last Esc give-back is trusted,
  the talk shortcut's state (`Legacy`), the pointer and the input stamp. The hold runs the hook
  its keys gave it once, at the first loss: Windows' gives plain Esc back, the Mac's drops its tap.
  The talk shortcut's state comes from the shared shortcut router, `Router<L: Listen>` in
  `src/listener.rs`, which also routes an editor's presses and focuses the armed keys on it;
  `platform/windows/shortcut.rs` lends it the editor's window, the Raw Input focused scope and the
  saved custom chord's ([input.md](input.md#a-saved-custom-chord)), whose events come to
  `Hold::hear`; its holds take no talk Esc.
  Plain Esc, its press, and the deferred rebuild stay in `platform/windows/keys.rs`;
  `deliver` returns a double tap's open so the keys tell the pump the hold's effects, then a plain
  Esc, then the open. A hold is admitted on the link's generation, when
  `can_start_voice_gesture` allows it, and with both presses queued after the link's voice was
  ready.
- A recognized hold tries once for Ctrl+Alt+Esc (`EscapeHotkey::register_with_talk_keys`). On a
  release, a reset, an Esc or another key, core's dispatcher retires that lease before it delivers
  the event and unregisters it right after. A refused hold's collection generation is retired at
  once and nothing is told. A taken hold's generation goes to the pump's hold owner (below),
  with its key-down and its end, and the keys' role is told `Recognized`. A generation its hold
  never claimed retires as its keys go up or cancel, so the next hold arms before the pump's turn.
  A hold recognized while the last one's microphone still joins arms none and takes no Esc: the
  owner hears it unarmed and shows the unarmed notice.
  `Ended` also comes for a refused hold, and again on every later reset, since the fence ends
  its last hold on each one; the pump ignores an end that isn't its current hold's. After an Esc
  release that may have failed, that dispatcher trusts no later Esc lease and decodes every later
  key as a reset, so it refuses later holds and double taps until a rebuilt dock brings new keys.
- Plain Esc is one registration shared by a shown drawing and the dock's drag (Held Esc, above).
  `owns_escape` answers only whether the typing panel is in front.
- Each effect goes to the pump as `NativeEvent::Keys { stamp, effect }` (`KeyEffect::OpenInput`,
  `Recognized(gesture)` or `Ended(gesture)`, with nothing of the keys or the layout), and each
  hold step as `NativeEvent::Hold { stamp, key }` (`HoldKey::Warm`, `Recognized` with its
  generation, `End` or `Disengaged`, stamped with the link and choice the keys saw), over a send
  of its own that sees failure. A failed send loses the hold: it gives the talk Esc back, delivers
  nothing more, and no later dock gets keys. `stamp` counts the `KeysUi` made on the UI thread,
  armed or not: the pump's `KeysRole` drops an older one's effects, and an end for any hold but
  its current one. The pump's `KeysRole` holds a `KeysState`: `Armed`, `Unwired` (the `Report`
  has no `Keys`) or `Lost` (`KeysLost`, with its `KeysLoss`). Either of the other two ends the role for good, as the
  keys' effects, the screen watch and a release's offer read it (`heard`); a newer `KeysUi` starts
  its stamp over but never revives it. `Lost` shows the peek's "can't hear your shortcut" line,
or, for `KeysLoss::NotGranted`, that Kumochi needs Input Monitoring.
  The shared Settings and Welcome editor projects the same role even when a saved custom
  shortcut is already Off. It keeps the saved name, says the listener is unavailable, and
  disables capture, practice, Save and Restore default. A failed focused check alone remains
  retryable. Losing the listener does not cancel an already queued Save: the editor keeps its
  saving status and settles the answer without restoring input. An `Unwired` role instead
  says this build doesn't listen for a shortcut yet and shows no failure or hint. Windows
  and the Mac wire `Keys`, so they only ever reach `Armed` or `Lost`.
  Where plain Esc is the keys' own (`EscapeSource::Keys`), `KeysLost` fails it too; a `Report`
  without `Escape` fails plain Esc alone.
- A double tap (`Effect::OpenInput`) opens the typing panel, as the Gate opener does.

```mermaid
sequenceDiagram
    participant W as Windows
    participant U as UI thread (KeysUi)
    participant P as pump (Shell)
    W->>U: WM_INPUT: left Ctrl, left Alt held
    U->>U: Fence recognizes the hold, the gate arms
    U->>W: RegisterHotKey Ctrl+Alt+Esc
    U->>P: Hold(Recognized(g, generation)), Keys(stamp, Recognized(g))
    P->>P: the hold owner admits the hold, or refuses it
    P-->>U: TalkEscape(g), on a refusal
    W->>U: WM_INPUT: a key up
    U->>P: Hold(End(g)), Keys(stamp, Ended(g))
    U->>W: UnregisterHotKey (core, right after delivery)
```

## The hold owner

The pump owns the hold (`shell/hold.rs`): shell-core's `voice::owner::Owner`,
over the pump's link and connection and the chat's runs. It hears the keys' `Hold` steps, the
brain's `VoiceHold` status, run states, a lost link, Esc and quit in the pump's order, and
applies each call's steps at once.

- **Talk Esc.** The keys took it at recognition, before the pump heard of the hold. Once the
  owner holds no hold for that gesture (a refusal, a failure or an end), the pump gives it back
  once: `Next::TalkEscape(g)`, then `Keys::release_talk` on the UI thread, which lets it go only
  while that gesture's keys still hold it, so a newer hold keeps its own.
- **A selection's hold.** A Tasks intent or a lend that changes input's target retires the hold
  in `Runs` and owes one gesture cancel. `Shell::retarget` finishes it once the chat borrow drops:
  `Shell::retire_selected_hold` revokes only that gesture, ends it through the owner, and drains
  exactly its cancel; a cancel that can't queue ends the pair. A refused selection leaves the
  hold alone.
- **A host that can't hear.** `Settings::hold_to_talk_notice` takes the host's `VoiceModels`
  (`Host::VOICE_MODELS`) and asks it before the setting or the brain's model state, since neither
  can change it. A host with no speech input, which on the Mac is every build
  `ProductIdentity::mac_speech` turns down and every first-light build (so all but an arm64 debug
  Dev one outside first light and Release's arm64 bundle, a bundle only with the speech
  libraries), refuses
  every hold with the sentence Settings → Voice shows for it, "Speech input isn't available in
  this build." That notice ends `Failed`, so the peek shows it for the failure's linger.
- **Gates.** Key-down warms a gate. The dispatcher runs after the event that poked it, or at the
  gates' deadline through the pump's `Wake`; every `Tick` pokes it.
- **The screen.** At `Effect::Listening` the keys freeze the chord's published screen offer
  for their pair and choice, including no offer. An ordinary chord carries it in `Warm`; a cut
  keeps it through recognition and the speech drain. Neither delivery can adopt a newer offer.
  Only an offer still identical at `Begin` and release can send a picture. Withdrawing and
  restoring the offer changes its epoch; renaming the model does not. The panels stay through a hold.
- **Hold over speech.** A key-down over queued speech cuts it, as shell-core's `voice::barge`
  rules (voice.md, "Input that cuts speech"); `shell/barge.rs` hosts it, for a typed send too
  (the box's "Over speech"). The keys run on the UI
  thread and the pump, which owns the gates, on the engine thread, so the keys can't read `Gates`
  (`Rc`, `!Send`). They hold a `CutView` instead, passed to `Hold::new`: the accepted pair's
  presentation, drained run and screen offer, one `ArcSwap` snapshot that only the pump writes, and
  that a key-down reads with one load and no allocation. The pump publishes the presentation
  once it has applied `Connected`, clears it on a lost link, and publishes the drain as `cut`
  and `resume` change it. A view a connection ahead of or behind the keys reads nothing, since
  every read names the keys' own pair (the link's generation) and each field is filtered by its
  pair; the pump's `go_on` checks the stamp's pair again. A cut chord sends `OverSpeech` at its
  key-down in place of `Warm`: the root hears `ChordDown` from either,
  but only `Warm` warms the gate and the brain. Its
  `Recognized` carries the run and offer its key-down saw. The pump takes the input's freshness there,
  ends it silently if it went stale meanwhile (quitting, or its stamp or generation no longer
  current), and gives the drain one `PairRead`, gathered in one pass, at once and at every wake
  while `wake` names one; the first refuses it as an ordinary hold would be before anything
  stops. The stop is that run's alone (`stop_speech_as`); a stale or refused one ends the drain.
  The hold goes on through the owner's ordinary recognition, after the drain sent its `KeyDown`
  and took its inhibit. Keys up or Esc end the waiting hold alone with `HoldCancelled`; a cancel,
  a lost link or quit end it too. The owner never hears of a hold that doesn't go on, so it holds
  no screen lease or marks, and `hold_takes_escape` asks for a waiting hold beside the owner's.
- **Speaker stops.** A run's stop the brain took, from Esc or Stop, queues that run's
  speaker `Stop` (`SpeakerStops`), offered on the pump's next turn and again after
  `STOP_RETRY` while the output owner is busy; one never taken ends its pair. A run's stop the
  brain's queue refused on an open pair stops that run's queued playback at once, then seals and
  ends the pair, with or without a drawing owner. `SpeakerStops` belongs beside the link rather
  than in the hold owner; moving it is a follow-up.
- **Microphone.** An admitted hold's reserved start opens `MicOwner` on the pump. The root
  (`hold_source.rs`, whose tasks the engine polls) watches it: the running receipt, the warning 5 s
  before the limit, and a 20 ms mode poll whose end, after the drain, ends the hold unavailable.
  Each comes back as `NativeEvent::Mic`. The pump checks the running receipt against the hold's
  claim, Listening first, then copies open under the same claim, again after `RECHECK` while
  the claim is busy, and stops the microphone when the claim is refused. Then the root forwards
  the packets (shell-core's `forward`) on nsh's background runtime and awaits the receipt: the
  gate hears it first, the brain hears `VoiceHoldStopped` from a blocking task, and the owner
  gets the receipt. A pump or root dropped first still retires the generation through
  `MicOwner`'s drop. A failed receipt revokes the hold's input and waits out the forwarder
  first. A refused `VoiceHoldStopped` closes its session there, and the pump ends the pair off
  the engine (`Act::End`).
- **Edge fence.** The keys revoke a hold's input before the pump hears its end, so the link's
  writer drops its queued PCM: a cancelled end its own hold's, and a reset or a lost route
  whichever input is tracked, while the reducer (on reset) or `lose()` (on loss) cancels the
  current generation's capture. That can be a released hold's tail while a newer hold isn't
  tracked yet; the pump then hears that hold ended cancelled too. A release keeps its tail. The
  pump tracks a hold's input only once it passes the owner's refusals (`Step::Dismiss`), or a cut
  hold's at its recognition, so a newer hold refused at recognition leaves an older hold's tail to
  cross.
- **Held words after a lost brain.** `HoldWords` and `HoldStored` go to custody (`Shell::hold_data`), which
  keeps a hold's words until its turn is stored, also once the hold was stopped or left
  (custody.md, "The spoken path"). A lost link runs `hold_lost` after `forget_unconfirmed` and before
  `Runs::disconnected`, so the peek says what becomes of them without what a clear or erase may cover; a pair
  the shell ends itself (`end_session`, the drawing owner's seal) does the same through `Shell::pair_lost`. The closed pair alone ends nothing: the wake that comes before the
  link's loss leaves the hold as it is (custody.md, "The pump"). The words go into their box's empty field, its idle draft, or otherwise its
  unsent item with Restore, never over a draft. The peek shows `lost` before the status, so a
  loss with no pending hold and no words for the shown box shows no `HoldLost`. Each is said once, so a failed
  reconnect attempt or a new pair's connect doesn't show it again. "Your words are in the box" also stands when the box held words and
  they wait behind Restore instead. A scene control refused because the link had already closed the
  pair makes the drawing owner drop the session; `Shell::drive` sees it gone and runs `pair_lost`
  there too.
- **Peek.** The turn begins at Listening (`PeekEvent::TurnBegan`) and ends with the hold
  (`TurnEnded`, its ending from the last notice). A run that takes the hold over (`Answering`
  or `Done`) still releases its input there, but the turn stays with that run
  (`shell/reply.rs`). A reply announced as spoken (`Shown::speaks`) ends it as
  `owner::answered_ending` says: `Spoken`, the 1.5 s linger, once the run is `Done` with its
  frontier `heard`; `Dropped` once the run fails or stops, its speech stops or can't sound, another
  run takes the pair's output, or the pair goes. A reply nothing speaks shows on the card in the
  state's place, below. A newer hold takes the turn over without ending it. While Listening, Kumo
  listens and line one says so over the glance row. A notice whose turn ends `Failed` (`owner::ending`) opens the peek for
  the failure's linger (`PeekEvent::Failed`); until it passes, or a newer hold begins, Kumo's run
  is failed and line one is the notice's sentence in the destructive colour. A lost release
  on either shortcut carries `HoldEnd::LostRelease` to the pump. It cancels like any other
  lost input, but the peek shows `HoldCancelled` for the same linger, even if the microphone's
  cancellation receipt arrived before the key event. Other cancellations
  and holds refused because hold-to-talk is off show nothing more.
- **A spoken reply to a hold.** The card writes the sentence Kumo is saying, including a drawing's
  line, in the state's place, on the timing Chat uses. A typed reply doesn't take the hold's place.
  `Pacing::sentence` places the segment the speaker last started in the reply, also once a
  late voice has opened the run, so Chat shows everything and the card still waits for the voice.
  The card only reads the speaker's level. Chat's settle alone feeds it to `Pacing`.
  `Writing::say` writes the sentence from its start at 15 letters a second, an estimate of the
  voices' pace. Its sound's end, or the next sentence's start, writes what is left of it, so the
  words are never more than a sentence from the voice. It asks for a wake every 50 ms while
  letters wait, and for none between sentences or with the peek hidden. The state, "Speaking · Esc
  to stop", stands under the words, and a screen reader finds it there and isn't told the reply.
  Where the card has no room for both, as with large text on a small desktop, the state has it
  alone until the voice has finished, also in a pause, when it says what Kumo is doing then.
  The words go with the sound, and also once the brain withdraws the reply's speech
  (`ReplySpeech { spoken: false }`), since what still plays may be cut short. Once all of the reply
  was `heard`, the last words stay through the
  linger, over "Click for the rest in Chat" where that applies.
- **An unspoken reply.** The card writes out the words after the run's last tool work, without
  their Markdown, and shows the newest two lines, or one where large text leaves room for no
  more. Once lines have rolled off, "Click for the rest in Chat" shows under them where it fits.
  `voice::reply::Writing` keeps the pace and only a place in the reply's text: 35 letters a
  second, eased faster when the reply is ahead, so the last word comes within about 10 seconds of
  the reply's end. Words show whole; a run of more than 16 letters without a space shows as it's
  written. It asks for a wake every 50 ms while letters wait and for none after. A run of blank
  lines is read as one, there and in the announcement, since the Markdown reader takes far longer
  over a run than its length. It lets go of old text at a paragraph's end. A paragraph too long to read at once (2,048 bytes) is cut at a line
  break or a space, where the lines can wrap anew once and the marks around the cut can show.
  `ui/written.rs` is one wrapped text that eases up a line as each fills; with reduced motion
  nothing eases and a line shows once it's whole. What the reply came to is its `Outcome`, which
  names the line that takes the words' place and the time the card stays:

  | Outcome | The card shows | It closes after |
  | --- | --- | --- |
  | `Said` in words | the newest words | 6 to 12 s from the last word written, by the reply's length |
  | `Said` in drawings only | the state | at once |
  | `Empty` | "No answer came back." | 6 s |
  | `Stopped` | "Stopped" | 6 s |
  | `Failed` | the failure's line, or "The reply failed." in a task | 6 s |
  | `BrokeOff`: the pair went before the end | the connection's status over "The answer broke off." | 6 s |

  The pointer keeps the card open past its time. Chat, Tasks, Settings or the window showing at any
  time from the hold's start (`HoldOwner::covered`) keeps the reply off the card and unannounced
  for good, and so does a newer hold. A reply that stops, fails or breaks off says so at once,
  without waiting for the writing. The card takes no Esc: plain Esc stays with the app in front
  unless a drawing or speech wants it. The text is never logged.
- **Lost keys.** `KeysLost` cancels a pending hold, so its Esc goes back and its gate retires.
