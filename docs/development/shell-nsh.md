# The NativeShell shell

`crates/shell-nsh` (package `kumochi-shell-nsh`) is Kumochi's shell, built on NativeShell. It holds
the lock and log, links to its brain and draws the dock, the panel, the window, Welcome and drawings.

It is the app that ships on Windows: `cargo xtask package-windows` builds it and installs it as
`kumochi.exe` ([release builds](release.md#windows-installer)), and the third-party notices start from
it and the brain. This crate's own binary is `kumochi-nsh`.
It is the workspace's only shell, and a plain `cargo build` or `cargo test` at the root includes it.

CI checks this crate in its own steps and leaves it out of the shared gates with
`--exclude kumochi-shell-nsh`. Cargo unifies features across every package one command
selects, so the other crates are also checked without NativeShell's feature requests.

On Windows it runs with any identity. On the Mac a Dev or Release build starts ([The Mac](#the-mac));
everywhere else, and for a Mac Gate build, it exits with code 69 (unsupported) before it does
anything.

## Staging it beside a brain

The brain admits only the shell named `SHELL_EXE` (`kumochi.exe`) beside its own executable, and
the shell checks the brain's full path too, so `kumochi-nsh` can't pair with a brain from its
build folder. `stage-nsh`, on Windows only, prepares a folder with those names, where the shell's
link (below) can reach its brain.

As the gate identity only, it builds `kumochi-shell-nsh` and `kumochi-brain` as one debug Gate
build, creates the new folder, copies the shell in as `kumochi.exe` and the brain as
`kumochid.exe`, and checks each copy as the gate tools check their images
([gate identity](gate-identity.md#starting-a-gate-tool)). Before building, it refuses a folder
that already exists or whose parent doesn't. It checks both built images before it makes the
folder, so a pair that doesn't fit leaves nothing behind. It launches neither image. It never
writes over a file, and it holds the new folder open while it copies, so the folder can't be
renamed or removed until they are done. It expects a parent folder that nothing else is changing
while it runs. It removes nothing either: if a copy fails, the folder stays and the error says it
is incomplete. On success it prints the folder. One build selects both packages, so the brain's
dependencies resolve with NativeShell's feature requests.

```bash
cargo run --release --package xtask --features kumochi-protocol/gate-identity -- stage-nsh <new-folder>
```

## Start-up

On Windows, `main` goes in this order:

1. It reads the flags and keeps the result.
2. `Os::start` calls `kumochi_shell_core::startup::start`. It admits the lock's folder and name, which can create the product folders; a
   refusal exits 1 without opening the daily log or taking the session lock. When the refused
   folder is the data folder itself, a link or one others may change, Windows' own box says the
   peek's line for it first ("Check the permissions of" or "can't use a linked folder:" and the
   folder), with OK alone; the brain never starts, so there's no card to say it. A Gate run or
   a start with a deadline has no one to answer a box and shows none. Then it starts the
   log (a failure exits 1), logs bad flags once as `invalid launch flags` with the parser's fixed
   text (exit 1), and takes the lock. A lock another shell holds logs `another shell is running
   in this session` and exits 0.
3. It arms the backstop (below), before anything else can block.
4. It logs `shell started` with the build, the identity and the edition.
5. `app::run` builds the shared root and `Os::run` runs it; the root starts the link.

When the placed pill first has visible geometry and positive opacity, the Windows Gate build
queues a clock reading on the UI thread, after it applies that style. On quit, off the UI
thread, the shell writes `pill-style <pid> <qpc>` to stdout. The
[cold-start gate](input.md#cold-start) excludes presents before the marker. The marker is
not a paint callback or proof that the pill reached the display.

`Os` is the system's backend, picked by the one OS `cfg` in `platform/mod.rs`; `main` reaches
it only through `Host::start`, and the root through the traits [below](#platform-contract). On
the Mac, `Os` is `Mac` ([The Mac](#the-mac)). On any other system it's
`Unsupported`, whose `start` exits 69 (unsupported) at step 2, before anything is admitted,
opened or logged: there's no NativeShell backend here for other systems yet.

### The Mac

The Mac's shell is its brain's parent, and the brain is a helper inside the shell's bundle, so
nothing is taken before the brain is ready. `Mac::start` checks the edition, then acts on the
parsed flags: Dev and Release go on, and Gate exits 69. With no log yet, a bad flag exits 1 unlogged. The backstop arms right after,
at process start, since there's no lock to arm behind.

`Mac::link` is shell-core's `prepare_owned` with the ordinary queued speaker, on the
drawing replay when `--draw-timing` was given ([the flag](#the-draw-timing-flag)). Its first
touch runs on the link's worker at the brain's READY: it takes the lock in the product folder the
brain holds (`InstanceLock::try_acquire_existing`, which never creates it), starts the shell's log
in the lock's storage, keeps both (`Admitted`) in the backend's slot and logs `shell started`
(`main`'s line came before there was a log). A refused first touch leaves the slot empty and
releases the lock at once, and the link ends `Failed`. The one exception is a checked plain file
at `logs`: the slot keeps the lock and allows only authenticated maintenance, not ordinary
settings. Its next READY checks the same lock and can start the deferred logger after maintenance
removed the file. An existing logger checks its named log on the writer and reopens it if the old
file has been unlinked or moved (see [logging](logging.md)).
A moved or replaced root refuses while the slot keeps the original lock and retires the log.
After quit nothing fills it. An uncapped Normal
start relaunches a lost brain once and then offers Retry, as on Windows. A drawing replay or capped
start doesn't relaunch or offer Retry: its `Failed` quits, unless it names a recovery of its own.
When an uncapped Normal erase is recorded, the shell asks NativeShell to restart only after
the parent has reaped its brain; if it cannot confirm the reap, the user reopens the app.
When the link reports `Failed`, the shell reads
`LinkHandle::reason` once and the peek names a refusal that has its own recovery (78, 79, 80) with
a short line from `locales/en/`; anything else keeps the plain failure line, and Busy and a full
store keep their own states. On Windows a 78 comes with the folder its chain stops at
(`LinkHandle::failure`), and the line names it: "Check the permissions of" and the folder, or
"can't use a linked folder:" and the junction or link. Above Retry it's one line cut at its end;
a screen reader hears it whole. The path goes to the card only, never to a log. A link without Retry that fails with such a recovery doesn't quit:
the dock shows it where it is, or places itself where a cold dock goes by default, and its peek
shows and says the line with nothing offered, until the owner quits. The link's channel ends right
after its Failed. The shell holds the recovery (`Recovery::Held`) from the moment it shows the
recovery or places the dock for it, so a terminal seen before the link's end still counts. Once
the link's channel ends, the pump stops reading it but keeps serving the native route. Once the dock is placed, the shell tells the backstop
it waits for the user, as a shown Retry does, so the 30-second start limit doesn't end it. The
recovery ends, and the pump with it, at the quit's retire, when the native route ends, or when the
dock is destroyed. A destroyed dock also quits, because nothing would show the recovery and no
deadline would be left. A dock that can't be placed quits too.

That is the stopped link's rule only. On an ordinary connected start, a dock whose first place
fails (on the Mac, a primary display that doesn't map: [presence.md](presence.md)) ends nothing.
The shell stays up behind its tray, whose Settings still opens the window and whose Quit still
quits, and the next display change places the dock where the settings asked.

A dock the system hides is still bound, so the recovery waits for it: a display change can leave
no desktop to place it on for a moment (a primary that doesn't map, or the primary screen read two ways), and
the next change places it again. The pump owns the bound. `DockPlaced(None)` during a held
recovery records the instant the dock must show again by (`Recovery::Held(Some(until))`,
`PLACED_BACK_BY` = 10 s later, a budget and not measured), asks one `Next::Wake` for it, and
asks the place back once as for any dropped dock
([presence.md](presence.md#roles-and-surface-bindings)). `DockPlaced(Some(_))`, from that place
or from the platform's next display change, keeps the recovery held only if the pump processes
it before the deadline. Nothing is offered and no attempt starts. While waiting, the first tick
or placement notice processed at or after the deadline quits, even if re-placement arrives
before the timer wake. An early matching wake is asked for again, and a second hide doesn't move
the deadline. The backstop stays waiting for the user and arms its grace when the quit is asked.

`Mac::run` starts `run_app` on the main thread as an accessory app (no Dock icon or app menu),
with NativeShell's image cache off and the dock's, the typing panel's and the pop-out's markers as its native components.
The shared root supplies the app window (including Welcome) and the Chat/Settings pop-out to the
Mac switcher. NativeShell's `taskbar` attribute alone doesn't put the app in the macOS Dock:
the switcher asks AppKit for regular activation policy while either window is open, and accessory
again when the last one closes or returns to the dock. Dropping to accessory deactivates the app,
which takes the keyboard from the non-activating typing panel. So while the panel holds a claim
(Back to the dock keys it before the pop-out hides) the accessory request waits, and the app stays
in the Dock until the panel's hide wakes it to ask again, with the same retry; a newer request
retires it. A close with no claim applies it at once, and the
app the user was in before Kumochi comes back to the front.
A refused policy gets one more main-thread
turn, only while still current; a second refusal logs a warning without blocking the windows.
NativeShell can report a hidden app window
before its first frame. Only its first shown or minimized state admits that opening to the switcher;
switching away or hiding the entire app later doesn't retire it. A Dock reopen targets an existing
normal window, preferring a non-minimized one, never the ambient dock, panel or quit dialog.
NativeShell's Mac-only `Reopen` request rechecks that the app is active and unhidden with no key
window before raising or restoring its target. It runs outside the mount batch so a resize on
restore can apply its layout. A minimized window deminiaturizes first; the adapter checks the
window and keyboard again before making it key. Both checks require a live window watch and
reject a hide still waiting for full screen to end. Unlike explicit `Focus`, this never activates
the app, so a delayed request can't take back the keyboard after a switch away.

The Mac runner's `on_user_quit` hook sends Quit from the Dock, app menu or Command-Q to the
same pump decision as tray Quit, including the working-task warning and Cancel. NativeShell checks the
`aevt`/`quit` Apple event's `why?` parameter (falling back to the attribute). Only actual
logout (`rlgo`), restart (`rest`) and shutdown (`shut`) reach the root's system quit listener,
with the system reply pending. Quit All, missing and unknown reasons remain user quits.
The app menu's Quit and Command-Q come with no Apple event, so AppKit's termination is
cancelled while the shell decides. Any other quit Apple event, such as the Dock's Quit or
System Settings' Quit & Reopen after a privacy grant, has a sender waiting for the outcome.
So the runner answers it `TerminateLater` while the same pump decision runs, and owes AppKit
a [reply](https://developer.apple.com/documentation/appkit/nsapplication/reply(toapplicationshouldterminate:)).
The shell's quit approves it. The pump's decline refuses it at once and makes a later Quit the
app's own. That decline is `Ask::Declined`, sent through `Host::quit_declined`, and the pump
sends it when it accepts a Cancel (the question's or General's), when a question closes before
anyone answers it, and when a quit is asked for while a cancelled question closes. A Cancel the
pump ignores, because Quit already won, declines nothing. Answering Cancel and then quitting
anyway closed Kumochi without Settings reopening it (OSC-1741). A user decision has no
deadline: it lasts as long as the question, so the question never outlives the request. A
repeat request gets Cancel and adds no second promise. A logout, restart or shutdown during
the decision still reaches the system listener, and the decision's Cancel no longer refuses
it. Only a session end can add a second wait, since refusing it would stop the logout. Its
110-second expiry refuses each wait, and an approval's one reply ends the process.
The quit's last
step, `Host::release`, empties the slot on the blocking pool: the log closes, then the lock is
released. The quit writes nothing after it; a later line from NativeShell's teardown or the link's
worker is dropped. Closing joins the log's writer, which only the backstop's quit grace bounds. An ordinary quit then returns from `run_app`, which always
answers `SUCCESS` on the Mac, and the process exits 0 when first touch admitted the lock and log
or 1 when it never did, the one sign of a run that left no log. That run writes one stderr line
first, from the link's `Refusal`: a brain whose custody refused the data folder names its 78, the
folder and the way out, a busy brain its 75, anything else its kind in words. Two profile refusals
after READY also get a line, without changing the shell's exit code: preserve and move the folder
aside if the store is missing or empty and an old copy may remain (79), or finish a possible pending erase
with a build that can complete it (80). After a quit Apple event's quit, logout's included,
`AppKit` ends the process itself, with status 0 and no stderr line. `main` holds the slot (`Hold`) for the process's life, as Windows'
`main` holds its lock, and empties it if the quit didn't.

**The dock's window.** The Mac's `REPORT` wires `Surfaces`, `Escape`, `Drawing` and `Keys`,
which only an edition `start` admits reaches, and leaves the screen watch unwired. Keys whose event
tap is refused tell the pump `KeysLost` with whether a grant would help (`KeysLoss`). Without
Input Monitoring, the peek says Kumochi needs it, and Welcome and Settings' shared editor is
disabled. The editor says to turn Kumochi on there, and offers **Allow Input Monitoring…**, which
asks through `Keys::ask` (input.md). Any other refusal reads as on Windows: Kumochi can't hear
the shortcut, and the editor has the Unavailable line. With the grant the editor is armed, and
the shared shortcut router focuses the event tap on its window for Press to set, Try it here and
Restore default's check (`macos/shortcut.rs`; input.md, "The Mac's focused listener").
`run_app`'s window is
an invisible host, and the root's dock window is its own `NSWindow`, which NativeShell moves the
root's views into before the bind's task runs. So `macos/binding.rs`'s marker is an empty `NSView`
with no adoption step: the bind takes the window that view sits in, and refuses the host's. Only
the first bind counts, and a refusal counts too. The window stays the surface's until the surface retires or the marker
ends, and only while the marker still sits in it (`Witness`). `macos/dock.rs` places the bound
window:
- **Place** reads the primary work area, display top and scale through shell-core's `platform::macos::desktop`,
  builds the shared `DockGeometry`, and flips its envelope to a bottom-left frame in points. The
  scale is the primary's own; a display beside it at another scale, mirrored or not mappable
  changes nothing here ([presence.md](presence.md)). It
  sets that frame, orders the window front without activating it, and applies the wanted picture.
  The top bar spans the full display for centring, preview and snapping, flush with the top
  even over the menu. A camera cutout moves an intersecting bar down, never sideways.
  Other edges, the typing panel and the drawing stage keep the work area's limits.
  The pump is told `DockPlaced` when the geometry changes.
- **Asks during a resize.** Setting the frame lays the root out at once, and that runs other
  UI-thread asks inside it. So the window is shown only if the surface still holds it afterwards
  (otherwise Place answers `Gone`) and no Hide or newer Place ran inside it (otherwise `Os`). The
  pump sends one only after this Place's deadline, so the newer ask wins.
- **Read back.** Like Windows' readback, Place answers `Done` only once the window reads back at
  its frame and visible; otherwise it hides the window and answers `Os`. A bar preview's move
  reads back the same way. AppKit holds a window only on whole points and floors a half point
  (read on macOS 26.5 at 2x; frames over the menu, past the display's edges and larger than it
  were kept), so shell core starts every shape on a whole logical pixel
  ([presence.md](presence.md#dock-shapes)). If the preview fails, the dock cancels the drag and releases its Esc
  hold, then frames the window once at the saved position. A hidden dock is shown again only
  if its frame matches first. The dock checks frame and visibility after showing it before
  restoring input. If the saved frame also fails, the dock hides and tells `DockPlaced(None)`;
  nobody asked that hide, so the pump asks the place again once
  ([presence.md](presence.md#roles-and-surface-bindings)), unless a quit or restart is under
  way: then it stops the placing, and the retire settles the dock. Hide answers `Os`
  if the window still reads back visible. Unlike Windows, the Mac doesn't retry a refused
  frame or read the window level. A pointer panel moved off its requested frame orders out
  instead of taking clicks elsewhere.
- **Hide** orders the window out, forgets what was presented, and tells `DockPlaced(None)` if the
  dock was placed.
- **Retire** forgets the binding, then hides.
- **Present** keeps the pump's wanted picture (the shared `DockPicture`) and tells the placed dock's
  new `visibility` and `peek_opening` in `DockPlaced` when they change. The typing panel is
  admitted only through `dock::admit_panel`.
  The envelope already holds the peek and the panel, so the window doesn't move. A Present during a
  Place's resize waits for it: that Place draws it as it ends, or, superseded, draws it on the dock
  a nested Place showed. A Present to a dock not placed is dropped. The peek's opening number is shared
  (`DockGeometry::confirmed_after`), so the announcer reads it the same way on both systems.

**The dock's pointer.** The visual window passes every click through. `macos/pointer.rs` keeps
one non-activating input panel (`NSPanel`) at the dock's level on every workspace. It never sets
`ignoresMouseEvents` on that panel: WindowServer tests the backing pixels for a first click.
The view clears to zero alpha, then paints shell-core's physical `Shapes::row_spans` at 1/255
without antialiasing. That's the band at rest, the corridor and rounded card when the peek is
open, and the band alone once a panel grew from the peek. Only the pill's rectangle reaches
beyond the work area. The wider band or corridor stops at the menu bar and any side Dock.
Kumo's illustration adds no hit pixels while he can't be pulled ([the pull](kumo.md#the-pull)). A short press released in the gap
below the mark reports the leave skipped during the press, starting the usual hover grace.
The input panel keeps the full open extent even at rest: on a resize, AppKit can report a new
frame before the next click uses it. Only the window rounds out to whole points, not the hit
rows or camera approach. A presentation displays the changed pixels and requests a Core Animation
flush before reporting the geometry; this isn't a WindowServer acknowledgement. If the requested
panel isn't visible at its exact frame and scale, the dock withdraws instead of confirming input.
Hide and Retire clear and order out input before removing the visual window, then report the change.
The input view takes the first click without activating the app and tracks the
pointer while another app is active. Each move, press, drag and release goes through the shared
`PeekPointer` over shell-core's `hit_with_action`, as on Windows: entering and leaving the owned
shapes tell `HoverEntered` and `HoverLeft`, a click on the card or corridor `PeekClicked`, and one
on the peek's live button `Pick::Retry` or `Pick::Escape`. A mouse is never a touch, so the bar
is never tapped. A new placement reads where the pointer is and tells it after `DockPlaced`, since
the pump hears hover only over a dock it knows; a Hide tells the leave first. AppKit's tracking
notifications are rectangular, not evidence of ownership: the pointer checks the coordinates
against the same shapes, including when a region changes under a stationary pointer.

Per-pixel mouse routing is undocumented. If a macOS update breaks it, set `ALPHA_PANEL` to
`false` in the Mac pointer adapter and rebuild. The rectangular fallback also takes clicks in
the card's four clear corners. If any requested rectangle is refused, including the hover-only
camera approach, the entire dock withdraws rather than confirming a partial mask. There is no
runtime probe.

When a camera cutout pushes the centred bar down, a click-through area tracks only
entry and exit from the display top to the bottom of the mark. The centred bar is the one the
shared layout gives the top centre, half a point off the middle of a display an odd number of
points wide. It extends the band's usual
16-point margin beyond each side of the cutout, so either approach can reveal the peek.
Its `ActiveAlways` tracking area feeds the same hover decision, never a press or drag.
The area needs the same frame and visibility confirmation, and goes away on Hide, during a
preview or when the typing panel grows. No pointer polling or global event monitor is needed.

**The bar's drag on the Mac.** A press on the band or corridor also presses shell-core's
`BarDrag`, as on Windows. `AppKit` sends the pressing panel the drag and its release wherever the
pointer goes, so the Mac needs no capture. Moving or leaving between panels during
the drag moves nothing. Past six logical pixels the drag drops the tap and previews: `dock::moved`
moves the dock's own window to the preview's envelope and confirms it with the saved `position`
and the `preview`, so the peek rests and the panels follow, with no pump Place. That move lays the
root out as a Place does, so a Hide or newer Place inside it supersedes it, and a preview changed
inside it moves again. The pointer forgets its hover while a preview shows, and the next move
enters again. A release within the tap clicks. A release past it tells `BarReleased` and holds
the preview, ignoring the pointer, until the pump's replay ends it: its Place, as every Place
does, or `Dock::settle` for its own stamp when no Place was needed. A release the pump can't hear
settles at once. Another button pressed over the panels, a press whose release went unseen, a
presentation with no peek, or a Hide cancels the drag, as on Windows. `admit_panel` refuses a
panel while a preview shows. While the bar is held or the pump asks for Esc (a drawing is
shown, or a drawing run goes on while the typing panel is open, Kumo speaks or a question waits),
the pointer holds plain Esc system-wide through the one shared lease, as a Carbon hot key (`MacEscape` in shell-core's
`platform::macos::escape`), which needs no permission. Each hold registers under a fresh serial,
so a press queued before Esc went back, or for an earlier hold, is dropped. A press
ends the drag and its preview; with no drag holding Esc it is the pump's, told to the pump as
`NativeEvent::PlainEscape` (the typing panel's own while that panel is the key window), and so is
each change in the drawing's refusal. The Mac's dock keys never hold plain Esc, so `Keys::escape`
is the pointer's `draw`. The hot key is exclusive and takes Esc before the key window sees it, so, as on
Windows (OSC-1486), a drawing holds it only while no window of ours that takes the keyboard is
key: shell-core's `KeyWatch` hears this app's `NSWindowDidBecomeKey` and `NSWindowDidResignKey`
notifications, and `dock::front` keeps the key window's number: a window that becomes key is
kept, and a resign clears only the window still kept, so the order `AppKit` tells them in doesn't
matter. The kept window is `Front::Ours` unless it is the dock's own (its window number, kept as
it is anchored), or no dock is placed yet; none is `Front::Other`. The pointer's and the
drawings' panels are borderless and never become key. While ours is
key, the typing panel and its IME composition see Esc; a drag holds it whichever window is key.
A press that beats the notice still takes the panel's route. A placed dock tells the
pump `Anchored` with its window number, which the drawing host sits behind. An unregister that
answers `eventHotKeyInvalidErr` (-9879) counts as given back; any other failure is logged. Every end of the
drag gives Esc back, including a release the panels never hear (the screen locked mid-drag, for
one): while the bar is held, the panel checks `AppKit`'s pressed mouse buttons every 0.1 s, and the
shared rule in `shell/pointer.rs` ends the drag on the second check in a row that finds the left
one up with no release waiting, or on the tenth that finds one still waiting in the event queue
(peeked, not taken), so a real release has about a second to be dispatched. A check is not a
deadline: the watch is a default-mode timer, so a modal or tracking loop that doesn't run it holds
the drag until it returns. Once lost, the press is dropped rather than replayed. When the system
refuses Esc (another app holds it), the drag goes on without
it, unlike on Windows, whose drag is a capture that needs the hot key. Registering, the refusal
while another process holds Esc, and registering again after a release are measured in a
command-line process on macOS 26.5; the same in the app, and a press reaching it, wait for first
light.

NativeShell sets a window's frame only when it opens the window and on an explicit window request,
so this placement holds. The dock's window shows on every workspace (`workspaces: All`), so it
follows a Space switch and stays over a full-screen app, where it draws nothing on the primary
display ([Fullscreen](#fullscreen-on-the-primary-display)). A display change (plugged in, unplugged,
arranged again, a new resolution or primary display) places the dock again where the pump last
asked, as Windows does: `DisplayWatch` in shell-core's `platform::macos::desktop` observes
`NSApplicationDidChangeScreenParametersNotification` on the main queue, and `dock::displays_changed`
cancels any bar drag and runs that Place again, reading the new work area and scale. A Hide forgets
the position, so a hidden dock stays hidden, and a Place that failed is retried on the new desktop.
The pump hears the result as `DockPlaced`.
The dock and the typing panel share the status level, so their order is the dock's to keep: a
Place orders the dock directly behind the panel while the panel shows, and in front otherwise.
A Reduce Transparency toggle posts the screen-parameters notification too (measured on macOS
26.5), and a Place that ordered the dock in front would cover the panel's content with its ground.

**The typing panel.** `macos/typing.rs` serves the shared panel (`panel.rs`) on the Mac. The
panel's marker names the window it sits in, never the host's or the dock's. Its window never
activates the app: `Panels::panel_input` makes it a non-activating panel (`activate: false`) that
stays focusable while it takes no pointer, above the dock and on every workspace. So it takes the
keyboard while another app stays in front, the way a menu bar app's panel does; only a launch
shows that it does.
- **Frame** serves the opening once no earlier one holds or is taking the keyboard, and the dock
  admits it at the placed position (`dock::admit_panel`), which draws the panel's glass.
- **Shape** has no region step: once the panel shows, takes no pointer and has its placement's
  frame, the placement is installed. The panel takes the pointer over its whole rectangle.
- **Show** makes the passive panel key once per opening. `Activated` reports the key window, not
  a focused composer. For a Chat landing, if the mounted multiline field writes or still shows
  the same Chat draft, AppKit can also give it first responder in that turn. The engine confirms
  that responder without blurring it, so a marked-text composition keeps its candidates.
  A new, read-only or differently addressed editor can fall back to focus after admission; an
  eligible focus attempt AppKit refuses uses the regular handshake. Other landings do not take
  the composer early. A refusal to make the panel key stays for that opening. Run the real
  responder check on an available Mac desktop with
  `cargo test -p kumochi-shell-nsh --test mac_dock_focus -- --appkit`.
- **Departure** is `Panel` while the panel is key, `Transient` while another of this app's windows
  is key or this app is in front, and otherwise `Elsewhere`, the app in front, which never lost
  activation.
- **Hide** stops serving the opening. The keyboard goes back to the app in front as the panel orders
  out after its fade; until then keys reach the blurred panel.

The pop-out's shortcut restore and the quit question's front still answer dormant. Its hide is
proved: the question's marker names the window it sits in under the question's ticket
(`binding::quit_hidden`), and only that window, gone or not visible, says the question is hidden.
A question whose window was never found stays unproved, which keeps
[capture fenced](screen.md#local-shell-exclusion) until Kumochi restarts.

**The menu bar item.** `macos/tray.rs` shows the tray through NativeShell's `set_tray`. It's set by
`Dock::tooltip`, which the root's status effect calls on the engine thread, so the item exists
from the root's mount, while the link is still starting.
- **Icon.** The Mac adapter embeds the shipped `assets/icon/tray-dark-32.png` and opts in to
  NativeShell's tray template. AppKit tints it for the menu bar at 18 points without the SVG
  decoder. Ordinary color icons and the application icon are unchanged.
- **Clicks.** The item has no permanent menu. A click sends `TrayMenu` with the clicked item's
  binding and center in screen points. The pump admits the menu, holding capture, as it does on Windows.
  `Dock::tray_menu` then opens `popup_tray_menu` for that item, even if the pointer has moved.
  AppKit fits the menu below the menu bar, including on a notched display. A missing target
  dismisses the menu instead of opening it elsewhere. `MenuClosed` carries the pick or dismissal.
  `on_select` resolves the pick when the engine hears the selection, not at close, so Stop spares holds recognized after that.
  The Mac never sends `TrayClicked`, so a click only ever asks for the menu. A secondary click
  (or a Control-click) asks too: the vendored backend reports one like a primary click when the item
  has no menu of its own, where upstream sends it to that menu and so drops it (OSC-1433).
- **Rows.** The rows match Windows' tray menu: the peek's Stop or Clear and an enabled Retry
  first, Open, Open as window, Settings, the dock positions with the placed one checked, then a
  disabled Retry, Restart to update while a newer version can be installed
  ([updates.md](updates.md#the-install)), and Quit.
- **Shared model.** The labels and the pick mapping live in the shared `tray_menu.rs`. The menu
  model (`TrayMenu`, `TrayPick`) lives in shell-core's shared `presence/tray.rs`, and Windows
  re-exports it.
- **The dock's keys.** `REPORT` wires `Keys`, so `macos/keys.rs` makes the event tap once, and
  shell-core's `MacKeys` feeds the shared `Hold` (see [the dock's keys](#the-docks-keys)), whose talk Esc is a Carbon hot key on
  Control+Command+Esc (`MacEscape::register_talk`); its press ends the gesture with a `Reset`. A
  refused or lost tap tells the pump `KeysLost` and loses the hold, and a lost hold drops the tap.
  Plain Esc stays the pointer's own lease (`EscapeSource::Own`). The tap is also the shortcut
  router's listener (`macos/shortcut.rs`), so a chord counts only on the router's
  lease, taken at a proven neutral, as on Windows.
- **Every other role** answers dormant (below).

**One lock and one log.** It uses `SHELL_LOCK` and `SHELL_LOG`. For the same edition, data folder and
session, once start-up succeeds, only one shell runs: a second one exits 0.

**Open again.** On Windows a plain launch finding the lock held signals one auto-reset event
(`Local\` plus this edition's lock name and `-open`). The lock holder creates it for this
logon SID only and never adopts an existing event. No arguments or paths cross. The caller
asks Windows to allow foreground activation and exits without waiting, even if the first shell
is stuck or hasn't created the event yet. No input is synthesized for this open. Flagged launches
never signal; a plain launch from sign-in, Setup or crash recovery racing another start can.

The event waits for the listener; the shell combines requests while waiting for settings and
dock placement. On Mac, `on_reopen` restores a normal window as above or sends the same request
when there isn't one. Keep an open Welcome on its page, resume unfinished setup at the saved
step after Finish later, otherwise follow **Open Kumochi**. A new surface action or a lost
connection cancels a waiting request. Ignore requests during Quit or its question, including
Restart to update. As with tray Open, changing a Windows Settings pop-out to Chat dismisses
an unconfirmed **Delete everything**; it can't confirm it. Restoring a Mac window keeps its page.

**The flag.** `--quit-after-ms=<n>`, from 1 to 120000 milliseconds (shell-core's
`quit_after_ms`), at most once, is optional: the brain relaunches a lost shell with no flags, and
the link is now a way to quit. A repeated or out-of-range value, or an unrecognized argument, is refused
with fixed text and exit 1; no argument value reaches the log or an error.

**The live request cap.** An owned Dev debug launch can take one `--live-budget=<count>` (an
positive unsigned 32-bit count). NativeShell passes only that count to the parent-bound
brain as an argument, never as environment. The brain logs it at startup. A capped link never
relaunches or offers Retry; an uncapped start keeps the ordinary link policy. See
[Engines](engines.md) for the approved launch form.

**The typing opener.** A Gate build (`GATE_IDENTITY`, the `kumochi-protocol/gate-identity`
feature) also takes `--open-typing-after-ms=<n>`, the same range, at most once: that long after the
root mounts, it sends the pump the one explicit request to type, the one a later shortcut will
send. Any other build refuses it as an unknown flag.

### The draw-timing flag

`--draw-timing`, at most once, asks the brain's offline drawing replay once the pair admits turns.
Protocol's `draw_admission` decides who takes it: one plain function of the side, the system,
the identity and the build's switches, whose table states the brain's rows and the shell's
(`launch::draw_admission` passes the shell's). The shell asks it only for the flag: without one,
`app::start_mode` answers `Normal` and nothing replays. On Windows the shell's answer is the Gate
identity alone, in every profile, so a release Gate shell (`xtask draw-timing --prebuilt`)
takes the flag. On the Mac only a `first-light` Dev debug build takes it,
and `Mac::link` then starts its brain with `--parent-bound --draw-replay`. The brain requires
a new product folder for the replay so it cannot replace a saved model. With no settings yet
and an empty catalog while signed out, that shell also sends
`SetDefaultModel` for `draw-replay` at low effort on ChatGPT on each open connection
(`Host::replay_model`). It asks its question only once the brain has answered that op, since a
turn doesn't wait for a model change still in flight. Windows' gate writes the same choice into
its settings file instead. Any other build refuses it as an unknown flag.

The admission owns the replay only. Whether a build draws is its stage's: `drawing::draws` asks
that `Host::REPORT` wires the Drawing role and that render's stage hosts (`kumochi_render::HOSTS`),
or else that the launch asks the replay, whose fresh profile holds no stored drawing. So a Windows
build of any identity, flag or not, starts the live presenter, and a release build's normal app
draws what its model sends without ever replaying. The Mac's stage hosts since render's `HOSTING`
is on, so the Mac starts the presenter with the replay or without; were it off, a normal Mac
start would keep the refuser, which credits a retained drawing and leaves it alone, and only its
replay would start the presenter
(`app_tests::the_launch_s_mode_follows_each_system_s_shell_rows`).

```mermaid
flowchart LR
  F["--draw-timing"] --> A{draw_admission}
  A -- Draw --> R[offline replay]
  A -- refused --> U[unknown flag]
  P{"Drawing wired, and the stage hosts or the replay asked?"} -- no --> X["Refuser, then link"]
  P -- yes --> S{"renderer open and preparation threads started?"}
  S -- yes --> D["presenter, then link"]
  S -- no --> Q["no link: the pump asks the quit"]
```

## The app

**Icons.** `build.rs` packs `assets/icon`'s PNGs into the Windows executable's icon resources,
with nothing but the standard library: resource 1 is the app icon (16 to 256 px), which
NativeShell's window class loads, so every window, the taskbar and Alt+Tab show it; 2 and 3 are
the tray's white and dark outlines (16 to 32 px, see [the tray](#the-tray)). New art is new PNGs
under the same names. The Mac's app icon comes from its bundle (`CFBundleIconFile`,
[mac-dev-bundle.md](mac-dev-bundle.md)), and its menu bar image is the tray's
([the tray](#the-tray)).

**Optional taskbar button.** `platform/windows/taskbar.rs` owns a separate, unowned
zero-area popup with the app title and shared icon 1. NativeShell gives a zero-size declaration
a normal window size. The adapter instead uses Win32 directly, without changing the dock, its
proxy, the hidden host or the normal setup and pop-out windows.

Only the UI thread handles the popup. A show, Explorer restart or removal can deliver window
messages before it returns. `WM_NCDESTROY` clears the matching handle without releasing the turn;
failed removal retains a handle for cleanup, not for input. Activation and Close use the tray's
Open and Quit requests, so the pump decides whether to restore Chat or ask before quitting.
The app queues a final removal on quit or restart, outside the optional retire barrier.
A surviving popup handles Explorer's restart notice. The adapter reports the actual refresh
failure or recovery under the show that owns that popup; General accepts it only for the matching
attempt and confirmed choice on the current connection. An unconfirmed apply retries on the
next accepted Settings snapshot, not immediately. A native refusal without a popup retries on
the next confirmed change or new settings connection. Window visibility alone doesn't prove
that Explorer shows a button.

**Version resource.** `build.rs` also writes the executable's version resource: its
`FileDescription` and `ProductName` are the edition's display name from the protocol's
`ProductIdentity` (Kumochi, Kumochi Dev or Kumochi Gate), and its versions are the crate's.
Explorer names the taskbar button and Task Manager the process by `FileDescription`; without it
they show the file name. A test reads the resource back from its own executable.

The Rust app root owns the link and quit tasks. NativeShell's host stays hidden; the root declares
a separate `window()` with id `main` for the dock's invisible marker and line (both below).
The root grants NativeShell app lifecycle and five windows, including the overlay capability
required for the dock's click-through. The other windows are the typing panel,
the [pop-out](#open-as-window), the setup and maintenance host
([Delete everything](#delete-everything)), and the working-task quit question, a dialog.
The dock starts hidden, with no taskbar entry,
under the app id `SHELL_APP_ID` (`ai.kumochi.dev.shell`, `ai.kumochi.gate.shell`) and the title
`DISPLAY_NAME`. The Release edition's is `ai.kumochi.shell`. NativeShell
keeps its own storage (window placement and web storage) in `WINDOW_STATE_DIR` inside the product
folder in the local application data root, so a throwaway profile isolates it and
[Delete everything](#delete-everything) removes it. NativeShell's image cache is off. The root
runs on NativeShell's engine thread and does everything below in its own tasks there, and hands
anything that waits to the blocking pool. If the dock fails to open,
its bind refuses rather than treating the hidden host as the dock. Mounting alone doesn't disarm
the backstop: only an open connection does.

The root is shared code in `app.rs`, with the helpers that name no system: the dock's and app
window's attributes, the capability grant, `ask` (the root's, panel's and pop-out's way to the UI
thread) and the shortcut section's host. `clipboard.rs`, `surface_view.rs`, the `dock.rs` and
`typing.rs` views and the quit question (`quit_question.rs`) are shared modules too. All of them
run on Windows and macOS, and their headless tests use `platform::TextEngine`. The root reads what
a Gate launch asked for (the typing opener, a Kumo preset) from the `Launch` that `main` hands `app::run`.

**App text.** English and Spanish ship: one neutral `es` for every Spanish tag. At the first root mount, `words` takes
NativeShell's ordered system UI language subtags. Shell-core picks the first shipped match,
or English. The choice lasts until the next full start, independent of Voice and chat.
`words::catalog` builds one immutable `Rc<Strings>` per thread, not per view. The two calendar
labels (chat days and About's last update check) share `words::date_label`, and `date-label` and
`decimal-mark` give each language its own form.

`strings/catalog.rs` rejects an invalid Fluent resource as a whole. A missing or broken message
is formatted again from English with the original arguments and English tray and store names.
Only the ID is logged. `strings/comparison.rs` tests translations without fallback: match IDs,
terms, placeables and select branches, allowing reordered words and explicitly unchanged names.
Spanish that reads the same as English fails unless its ID is in `UNCHANGED`. Synthetic catalogs
exercise the fallback. `words::in_spanish` runs a layout test again in Spanish, whose words are
longer. A label that doesn't fit wraps, or its Spanish gets shorter.

Off Windows the compiler finds dead only what Windows' backend alone reports or reads: key and
shortcut events, tray picks, the panel's foreground and shape, the screen watch's lease,
announcements' openings, the dock's picture and placement, the microphone list and privacy
launch, a destroyed window's capture receipt, and the chat fixtures of Windows-only tests.
`platform/mod.rs` expects that for the four modules that hold them (`capture`, `panel`, `shell`,
`shortcut`), each naming the Mac step that ends it; a Mac backend that reports them turns the
expectation into an error, so it goes then.

### Platform contract

The root reaches the system through `Os` and the traits in `platform/mod.rs`, each a set of
static functions with no state of its own: each backend keeps its state in its own thread-locals.
"UI" is the UI thread, reached with `run_on_main_thread` or `ask`; "engine" is the engine thread,
where the root runs. Shared code calls a UI function only through `ask` or `run_on_main_thread`,
never from an effect or a task: a backend keeps its state in UI-thread locals, which the engine
thread doesn't see. Each Windows `impl` sits beside the module it delegates to. The marker names
(`DOCK_MARKER`, `PANEL_MARKER`, `WINDOW_MARKER`, `QUIT_MARKER`) are shared; each backend
registers its own components under them in `Host::run`.

| Trait | Functions | Thread |
|---|---|---|
| `Host` | `REPORT`, `Held`, `start`, `run(root)` | `main` |
| | `link(events)`, `quit_requests()`, `on_session_end(owner)` | engine |
| | `release()`, the one quit's last step | blocking pool |
| `Surfaces` | `watch(route)`, `answer(request, node) -> Option<Receipt>`, `exclude(slot, op, held) -> Reply` | UI |
| `Dock` | `present(want)`, `settle(id)`, `offer(id) -> Option<bool>`, `watch_cleanup(reports)`, `finish_cleanup()`, `peek_action(offer)`, `place_again()` | UI |
| | `tooltip(text, natives)` (the root's effect, from its mount), `tray_menu(ticket, at, root, natives)` | engine |
| `Keys` | `watch(link, route)`, `wire(route)`, `press(..)` | UI |
| | `route(to)` | engine |
| `Watch` | `screen_prepare`, `screen_run`, `screen_shutdown`, `fullscreen_start(route)`, `fullscreen_stop() -> Option<Summary>`, `backdrop_start(route) -> Result<(), Unwatched>`, `backdrop_stop` | UI |
| | `MONITORS() -> Option<Vec<Monitor>>`, where the system's displays take too long to name as the keys come up | blocking pool |
| `Panels` | the pop-out's, the typing panel's and the quit question's asks ([Open as window](#open-as-window), [The typing panel](#the-typing-panel)) | UI |
| | `popout_reopens() -> bool`, whether the system brings a quit app's windows back | any; the root asks it on the blocking pool |
| | `POPOUT_CAN_REOPEN`, whether it ever can; where it can't, the window-open record is neither kept nor read | const |
| `Scheme` | `system_dark() -> bool`, the system's own scheme, whatever look the app shows | any; the pump reads it on the engine thread |
| `Aids` | `DOCUMENTS`: whether the package includes Kumochi's own documents (in `Contents/Resources` on the Mac, beside the executable on Windows) | any |
| | `announce_start(link, root) -> Sender<(Announcement, Instant)>` | engine |
| | `microphones(natives, work)` | engine, working on a thread of its own |

What a backend reports from the UI thread, which writes no log, is a `Log`: the dock's cleanup
failures, the fullscreen summary and why the backdrop isn't followed. Each is the backend's own
type, named by an associated type, and the root writes it on the blocking pool, as fixed text with no content.

Each backend answers `Scheme` itself: Windows reads the registry value its windows follow for
Match system (`AppsUseLightTheme`), the Mac reads `AppleInterfaceStyle`, which the app's own
appearance leaves alone, and `Unsupported` says dark, the palette's default.

`dormant.rs` answers `Watch`, `Login` and `Aids` for a backend marked `DormantWatch`, `DormantLogin` and
`DormantAids`, which only `Unsupported` carries now, though its `start` refuses before the root runs.
The Mac answers each in its own file under `platform/macos/`; its screen watch starts shell-core's
Mac sources through the shared `platform/screen_watch.rs`, its `fullscreen_start` reports the app in front and full screen on the primary display
([Fullscreen](#fullscreen-on-the-primary-display)), and its microphone list has its own read (`macos/aids.rs`). `Surfaces`, `Dock` and `Panels` have their own markers, `DormantSurfaces`, `DormantDock` and
`DormantPanels`, which only `Unsupported` carries, since the Mac binds the dock's window, shows the
menu bar item and serves the typing panel. `Keys` answers for a backend marked `DormantKeys`:
`Unsupported`, whose `escape` would be its own plain Esc lease if it had one. A dormant `REPORT` wires none of those roles, so the pump fails the
keys, plain Esc and the screen watch, and `Unsupported` asks no bind. Every other
answer refuses: a bind is `Refused`, an exclusion `Failed` (never `Read(None)`, which would let a
lease go on with nothing excluded), the tray's Retry isn't shown and its menu closes unpicked, the
screen watch doesn't start, the backdrop isn't followed, announcements are dropped, microphones
are `Unavailable`, `DOCUMENTS` is false (so About looks for no document) and the panels and the quit
question are never confirmed.

This crate writes no log on the engine thread, since a log write can block and the engine thread
still has work that frees the lock. Its logs there are written on the blocking pool: a link that
couldn't start, a refused scene refusal, a drawing build whose system names no UI font family,
`the hidden window's bind answered` and `the hidden window's marker or proxy was destroyed before
its binding retired` (both below).
The dock's proxy and hit mask return typed cleanup failures. The root records them on the
blocking pool (operation and Win32 code, where available), through a route that outlives the
link pump. The retire barrier drops the root's sender, but a dock held by a nested placement
keeps its sender through teardown. Ordered quit waits for the single consumer to finish its
last write within the same deadline. Incomplete construction releases whatever it acquired
and reports secondary cleanup failures to the same owner.
The core tray logs fixed diagnostics, with Win32 codes for native cleanup errors. None takes
the tooltip, a label or any other text. The tray's own notes in this crate (`the tray refused the icon`, `the
tray icon couldn't be added back` and `the tray menu failed`) go to the pump as fixed text and are
written on the blocking pool, as is `a retry is already pending`, since the Retry runs there.

## Theme and tokens

The theme is `crates/shell-nsh/theme.json`, compiled in, in the shadcn `cssVars` form NativeShell
reads: `theme` holds what both looks share, `dark` is Dusk and `light` is Day. On the main
thread, before `Os::run`, `app::run` reads it with `nsh-base`'s `Theme::from_json_lenient`
(`ui::theme::tokens`) and gives the root its tokens and the appearance of `Look::default()`,
Match system. If the file isn't JSON, the root keeps NativeShell's default tokens and the shell
logs `can't read the theme; drawing with NativeShell's default`.

Code names a token and never writes a raw colour, length or timing:

- NativeShell's own tokens (`background`, `foreground`, `card`, `primary`, `border`, `radius`
  and the rest of shadcn's names) are fields of `nsh_base::theme()`, with no wrapper.
- The colours the theme adds are named by `ui::theme::Tone` and its lengths, in points, by
  `ui::theme::Size`; each has its name in the file as `token()`. The first surface adds their
  readers, and decides what a token the theme lacks reads as.
- The look a person picks is `ui::theme::Look`: Match system, Dusk or Day.
- Every text field comes from `ui::theme::text_input`, which paints selected text in `foreground`
  on the opaque `selection`: at least 4.5:1 in both looks. Unset, RichEdit tints the system
  highlight for a light window, and Dusk's light ink fades on it. While a Windows contrast theme
  is on, the `nsh-platform-windows` patch answers RichEdit with the system's own highlight pair
  instead, and every field draws again when that setting changes. The Mac keeps AppKit's selection
  (`Scheme::THEMED_SELECTION`), which AppKit resolves in the look's appearance.
- The window's spring is `ui::motion::window`, a response (how long one swing would take
  undamped) and a damping ratio, made by NativeShell's `Spring::new(response).damping_ratio(ratio)`.

Views build their controls from the same layer: `ui::button` (`Kind`, `action`, `action_button`,
`action_with_focus`, `compact`; see [buttons.md](buttons.md)),
`ui::text` (`body`, `muted`, `caption`, `heading`), `ui::keycap` (a key drawn inline in body text) and
`ui::theme::length`, which reads a size token.
Settings is drawn as Paper lays it out, from five more:
- `ui::setting::row`: the label and its notes (description, status, errors) on the left, the
  control on the right, 10 points above and below, and a `border` divider below. Notes are
  `caption`, Paper's muted 12/16 (`text-caption`). The row makes the control with the notes'
  ref. A switch or dropdown the notes are about points `accessibility_described_by` at it, so
  screen readers read the notes after the control's name. `ui::setting::wrapping_row` is the
  same row for a wide control in a narrow host: when the label column would fall below 160
  points, the control takes its own line under the label instead of fragmenting its title and
  notes. General's help box is `Placement::Filling`: it wraps the same way from 280 points, and is
  as wide as the room left for it on either line. The Voice preview and idle
  rows use that same rule only above 100% text. The microphone keeps a more compact label
  column at 100% so the system default still fits beside it at the narrowest width.
  A row that saves makes its notes with `ui::setting::saving_notes`, so no row moves whatever a
  save does. Saving… or "Not saved. Try again." shows in place of the help, in room the row always
  keeps for that one line. The reason is in the tooltip, and is what screen readers hear: the help
  is hidden from them too while a status stands in for it. The reason is that setting's own, kept
  whatever another setting's save does until one of its own succeeds. A row
  names the texts it keeps more room for, and those show whole: a name's length limit, say, whose
  answer isn't to try again. What the system itself says of a setting (Startup apps holding Kumochi
  off, a taskbar that wouldn't change) isn't a save's answer, so it takes the help's line. Saving…
  waits 200 ms, so a quick save changes nothing on screen: what the line said, an earlier refusal
  too, stays until then or the answer. A refusal shows at once. The help comes back
  when the setting's own state drops the refusal: once a save of it succeeds, or once a name or
  the help box is edited or put back with Esc.
  `ui::setting::title` is a section's heading, at Paper's 20/26 (`text-heading`).
- `ui::switch::switch` for a setting that is on or off: a 36 × 20 track that fills with `primary`
  while the thumb slides to its end, without the slide under reduced motion.
- `ui::dropdown::dropdown` for one of a list: NativeShell's `select` behind an outlined trigger,
  always as big as its biggest title, so a pick never moves what is beside or under it.
  It lays out every title to know that, so it is for the app's own short, fixed lists. A list that
  can grow or carries names from outside uses `fitting_dropdown`.
  The microphone and the GitHub repository use `fitting_dropdown`: its closed trigger is as big as
  its first title or as its row makes it, whatever is picked, and ellipsizes a longer choice; the list and the accessible value keep the full choice. With none chosen,
  the trigger shows the caller's placeholder, muted, and screen readers hear it as the value:
  the microphone's "Choose one" when the saved one isn't connected.
- `ui::radio::card` for one of a few side by side (Theme, Backdrop): a card picturing the choice
  over a ring that fills with a `primary` dot. The card's edge turns `primary` while chosen, and
  the pointer's tint lies over the picture only, not behind the ring and label. The picture is
  hidden from screen readers, so the radio keeps its name, role, checked state and arrow keys.
  `settings_view::preview` draws the pictures: Dusk's and Day's skies stay the same in either
  look, and the backdrops show this look's `glass-thin`, `glass` and `background`. The skies, the blur behind
  and Solid's stripes are `preview-*` tokens. The picture dims while the choice can't be made.
  `ui::radio::row` is a choice on a line of its own, with notes that can change under it. The system
  takes the focus from a disabled control, so one that is disabled while it has the focus only dims,
  takes no press and adds "unavailable" to its name until the focus leaves. It is scrolled to when it
  changes place in its list while it has the focus. The model list leaves the reach of that
  row's focus ring below each heading and below the sentence that replaces the first heading
  when the computer's memory is unknown.
  `ui::tab::section_tab` is the section list's row.

The sections are listed in Paper's order: General, Appearance, Connections, Models, Voice,
Shortcut, Privacy, About. Opening Models shows [On this computer](settings.md#the-model-server-on-this-computer).
An Ollama download keeps the same button through progress, cancellation and retry. While it waits
the button ignores presses, but stays focusable until the keyboard leaves it. Only phase
changes are announced, not each percent. While Ollama checks the file, the bar stays full
without a percentage caption. When the fresh list shows the download, the row says
**Downloaded**. If another model is already set up, the radio takes focus only from its own
button. Otherwise **Use for Chat** waits for the same connection's saved model, Ready and default
catalog before opening Chat. The host owns the next frame's composer focus so clearing the
pending request doesn't cancel it. A failed check offers **Retry** on the
saved server. Leaving Models cancels navigation, not the download.

Models (`settings_view::models`) has one row per job, each a button
that opens the message box's picker ([the model chip](#the-message-box)) below it. Chat is the
global default, so a pick there, in a New chat and in Kumo's chat while it follows the default
write the same value. The settings picker is its own `Picker`, kept beside the admission that
opened it (`Shell::settings_picker`), and is dropped once that settings host is no longer
admitted. One picker is open at a time: opening
either closes the other, so neither ticks a model the other replaced. Drawing uses the chat model.
About (`settings_view::about`) shows a large Kumo who smiles, blinks and
hops ([About's Kumo](kumo.md#abouts-kumo)), the name, the version from Cargo, the build id (`BUILD_ID`) with the chat's
Copy button, and links: Help and Source
code open their web addresses from the constants file. Under them, Licenses and notices
(`ui::disclosure`, the activity row's line too) opens a list of the packaged files in
`constants::DOCUMENTS`: Kumochi's license, the generated `third-party.txt`, and the license of each
speech model people can install. It mounts again on each Settings visit, so it is always closed
first. A model that becomes installable gets an entry here. Each link opens its file in the
system's viewer. A press names a `Document`, never a path. The package puts those files
beside the executable on Windows and under `Contents/Resources` in the Mac shell bundle.
When the backend's `DOCUMENTS` says the package carries them, the root looks for them once at
start on the blocking pool. A press opens the named file with NativeShell's `open_path`, off the
UI thread. Missing documents aren't offered, so a loose build with no packaged documents has no
such list; a failed open says so until the next press or visit. What's new and the update
row wait for updates.

`constants::REPORTS_ENABLED` turns Report a problem and its fallback on, in every build.
About gives `open_url` a `mailto:` link to `constants::SUPPORT_ADDRESS` only on a press.
The subject and body are percent-encoded separately. Copy details uses the same plain
text: two questions, `BUILD_ID`, OS name and version, and architecture.
Both copy actions stay available even after a successful open: the mail app might have no
account. Open folder uses Privacy's existing press and failure state. The draft reads no
record, names no file and has no attachment. The mail app may sync the draft before Send.

The same switch gates a single quiet row in Chat's scrolling heading, shared by the
panel and pop-out. The first admitted Chat visit with an ordinary connected profile,
loaded history and no recovery notice starts the [local check](logging.md) off the
UI thread. The result belongs to that visit and connection. The row takes no focus
when it appears. Dismiss returns focus to the message box. Leaving Chat, moving
hosts or disconnecting also ends the offer. Report a problem uses
the existing Settings row navigation to reveal and focus About's button. It takes a
separate press there to open a draft.

General (`settings_view::general`) draws Paper's rows from a `GeneralDisplay` the shell
reads from the shared settings: both names as fields, which edit, save and cancel through
shell-core's `Field` drafts as Welcome's do. NativeShell gives a focused field's keys to that field
alone, so each reports its own Esc (`SettingsPress::Escape`): one that would dismiss cancels that
field's unsaved text, and the next follows the order (stop, clear, then dismiss). No other Esc
cancels a draft, so one that never saved waits there. The engine would also take the focus at Esc,
and the blur would save the text, so General binds the key while a field is in use (`editing`): the
binding comes first and leaves the focus, and an input method's composition keeps its Esc. The
window learns of the binding about one turn of the UI after a field takes the focus or a composition
ends, so an Esc within that turn still saves the text. The help box, which
saves on leaving it, holds its own draft in shell-core's `Settings` (not a `Field`) with the same
Esc cancel, refuses text over `MAX_HELP_CHARS` at the field, and shows a live count and the save's
status. The rest are Language, a
line that says which one is in use and how to change it; Bar position, which takes the tray's position path and so moves the dock, and says so when
the dock didn't get there (`presence::dock::Dock::failed`: the person's newest pick failed or went
unanswered); Kumo's
frame rate and, apart from it, Max frame rate, which paces only the drawings and shows the rate
that comes to on the window's display; and Quit, the
tray's quit with its working-task question.
Ctrl+Tab and Ctrl+Shift+Tab step through the sections from either Settings host, a text field
included: General's field in use (`editing`) is asked to save first, as switching takes it away before
its blur could. A draft in any other field isn't sent again. Each of Settings' own questions binds them too
(`ui::question::hold_section_keys`), and the handler waits while the quit question, a window of
its own, is pending, so the page behind a question stays. The shared Settings picker projection separates exact named positions from custom
points. A custom point shows **Custom position** and describes its nearest preset without
selecting it; only an explicit pick requests a save. The projection follows pending and refused
saves through the existing Settings state. A `GeneralPress` carries a name's or the help box's
text, so Settings presses aren't `Copy`, and its Debug prints only lengths.

**Show in the taskbar** appears only on Windows, after Bar position.
The switch displays the newest selection while saving, but the pump takes its native intent
only from the current connection's confirmed setting. A UI-thread receipt settles only a still
current attempt; a superseded receipt frees the slot for reconciliation, including a hide if the
old show may have created a button. An Explorer refresh matching the waiting or settled show
uses the same ownership check. A superseded show can't count as settled if the choice returns
while erase blocks new work. On erase refusal the pump reconciles the confirmed choice; it
doesn't retry an unchanged current refusal. A brain refusal belongs to that connection
and confirmed choice. A change that could not be sent leaves the switch where it was and its
warning stays with that displayed choice, even when an older save confirms it. An applicable save
error and native failure can both show without rewriting preferences. General localizes these
typed notices in the mounted row, not in the pump's screen projection. As for the quit warning,
the switch's description keeps a polite caption mounted even when empty, so the first failure
changes text the Windows backend already knows. The tray is independent.

**Open when Windows starts**, **Open at login** on a Mac, is a switch over the system's own
sign-in entry, its only record: nothing is saved beside it, so a choice the user made in Task
Manager or System Settings is what the row reads. The row's label and its three lines are the
backend's (`Login::WORDS`), since each system has its own name for the setting and for the place
its own switch lives.

- The platform's `Login` trait owns the entry. On Windows (`platform/windows/login.rs`) it is the
  per-user Run value, named for the edition (`ProductIdentity::display_name`, so a Dev build
  never touches an installed Kumochi) and holding this executable's quoted path, read in any
  letter case with Task Manager's Startup apps record of it (`login_state`). Setup writes the same
  value for a new install ([release builds](release.md#windows-installer)). On the Mac (`platform/macos/login.rs`) it
  is NativeShell's `LoginItem`, `SMAppService.mainApp`, whose approval wait in System Settings'
  Login Items reads as `OffInStartupApps`. A signed Dev bundle on macOS 26.5 showed registering
  and removing: registering needs no approval and makes macOS post its own "Login Item Added"
  notification, and removing leaves the item's record there, switched off. The approval line
  wasn't seen, since a Dev-signed bundle is never made to wait, so `LOGIN` stays false there
  until that line is read at a desk: the row isn't drawn and nothing asks the system. macOS keeps
  one item per bundle id and points it at whichever copy last asked, a read included, so every
  copy of an edition shares one item: showing General in a second Dev bundle moves the item to it.
- General showing asks `GeneralPress::ReadLogin` where the system keeps an entry (as Voice asks
  for its microphones), since Startup apps can change it meanwhile; a switch press asks
  `OpenAtLogin` under the settings view it was pressed on. The pump keeps one read or change out
  at a time (`LoginDisplay::busy`) and owes `Next::Login`, which the root runs on the blocking
  pool: change, then read back. `NativeEvent::Login` brings the entry read back, which is the
  row's state, whether the change was refused ("Windows said no to that one.", or macOS) and
  whether the read failed ("Couldn't read this from Windows.", or macOS).
- A user's Startup apps choice is theirs. The entry reads `OffInStartupApps`, the switch is
  inert and says to turn it back on there, the adapter refuses to write over it, and nothing ever
  touches that record. A disabled record left without a Run value reads Off, since Task Manager
  lists no entry to turn back on; turning on writes the value, the read-back shows the Startup
  apps line, and Task Manager now lists it. A Run value opening another path reads Off, and
  turning on takes it over for this executable.
- Uninstalling removes the Run value once this copy's files are gone, and only when it names this
  copy's executable, letter for letter. If Windows refuses, the value stays and Windows skips it.

Kumo's frame rate is
a dropdown row under General; it saves with the appearance and shows Saving… and a refusal in its
notes. The name and help fields say Unsaved or Saved under their label at rest. Once an edit made
there is saved, a check and the text's own color mark that Saved, in the same line, until the next
edit or until General is left (`general::saved_line`). It follows the brain's yes to that edit
(`FieldState::saves`), so a refused save never gets it, whatever text comes back. Shortcut says
what it's waiting for or found under its buttons, so none of them moves when pressed. A voice model's row is one line, what it does, its
status and its size (`Strings::voice_model_line`, from the catalog's `installed_bytes`); the
model's name is that line's accessible description and its buttons' hint, so screen readers
still hear which model a button acts on. A ready model says Installed, and Install and Remove
say only the verb (`button_label`), so the line fits beside them. With both models installed
or neither, the Voice page fits the panel without scrolling, checked where the native text
engine measures it (DirectWrite on Windows, CoreText on the Mac); elsewhere the test checks
only that every setting mounts inside the page's one scroll view, since the approximation
overstates text. A setup in progress may still scroll.

General also shows **Ask before quitting during a task** just above Quit. It is shared by
the panel and pop-out and reads the confirmed [working quit warning](settings.md#working-quit-warning).
Changing it never quits the app or cancels a question already waiting for capture retirement.
A fresh Quit uses the latest confirmed setting.

The working-task quit question holds what `ui::question` does (`question::content`) in a window of
its own. It opens at 380 by 272 points times the text size. On Windows, NativeShell keeps an opening
window inside its display's work area; it doesn't on macOS, where the text size is always 100%.
Where there is too little room, or the text grows while it is open, its body scrolls and its title
and buttons stay in view.

The question opens `AboveDock`, as the dock and its panel do, so an open dock stays open behind it.
On Windows a topmost window goes over the others as it comes forward, so `binding::quit_on_top` puts
Kumochi's back behind a shown question, without activating any: the panel and the dock that owns it
after the panel moves or is clicked, the dock and its proxy after a confirmed dock pass, Kumo's own
window as it is raised, and the puffs' sheet as it is placed. A hidden question is left alone. On macOS nothing puts them back: a
click on the panel can still cover the question.

While a working-task quit question can still be canceled, General replaces Quit with
**Cancel Quit**. The question initially takes the keyboard on Cancel. Once it has received
focus, it doesn't take it back when the user moves to another window. General's action may
start below the fold in the Settings scroll view; keyboard traversal should reveal it.
The button belongs to the displayed question ticket and settings generation.
The button's root reports Focus and Blur in event order: a press can follow either before
the next commit. With keyboard as the last input, pressing the focused action queues focus
for General's selected sidebar tab only in the still-active Settings host whose window reports
focus. Screen updates never request that handoff. Native execution doesn't recheck the source.
The pump checks the active panel opening or live pop-out generation, the settings generation
and that same ticket before taking the dialog's Cancel path. Quit is disabled while waiting for
capture retirement or dismissal. This neither raises the question nor opens a menu. It needs
a reachable Settings host; a status-item click alone cannot cancel.

The pump formats both name fields' notes through the shared catalog (`words::catalog`).
Each screen still owns its projected names and notes, and unchanged screens are not posted.

Buttons draw Buttons v2 ([buttons.md](buttons.md)). Every other pressable control takes its
states from `ui::control::Pressable`, set once there:
- `pressable(fill, ink)` rests the control on `fill`, or on nothing (`clear`). `ink` is its label's
  colour. A view that takes presses itself, as the dropdown's trigger does, gets the same states
  from `pressable_view`. The switch's track takes `hovered` and `pressed` as group styles from the
  switch, inked in `foreground` while off and in the thumb's `primary_foreground` while on.
- Under the pointer the ink is laid over that fill at 6%, and while pressed at 12%. Only buttons
  sink on a press. A clear ink leaves the control at rest, as the selected header tab does over
  its pill.
- Keyboard focus draws `focus_ring`: Buttons v2's ring, two points wide and two points out, at
  once. A window keeps its focus hidden until the keyboard is used in it, as Windows does with
  focus rectangles by default: focus a window places as it opens (Cancel in a confirm, Continue in
  Welcome, a Settings section) is there for Enter and Esc but shows no ring until a key is typed,
  even when a hotkey opened the window. Welcome's Esc doesn't need that focus: it listens on the
  app window's content root, where a key starts when nothing is focused, so it still works after
  the focused button disables. A text field still shows its focus, since it takes typing.
  A question focuses Cancel as it mounts (`after_render`): any later and the dialog's first
  control has the focus until then, and one in the question's text scrolls it down to itself.
  With Windows' Underline access keys on (`SPI_GETKEYBOARDCUES`, Settings > Accessibility >
  Keyboard), focus shows at all times, as Win32 then draws focus rectangles: at open, in a window
  a click opened, and after a press. Tooltips still wait for the keyboard. The Windows backend
  reads the setting with the system's other settings on each change, and it applies from the next
  focus. On macOS the nearest setting is Full Keyboard Access, with which AppKit rings the focus
  at all times; the macOS backend comes from the git source unpatched, so `focus_cues` stays off
  there (OSC-1512 and the upstream ask). That's the vendored core's one change to
  `focus-visible:` (`keyboard_moves_focus`).
- Each change animates natively on Buttons v2's timing: in over 120 ms and out over 200 ms on its
  ease-out, a press in 100 ms (at once with Reduce motion), and enabled ↔ disabled in 160 ms.
  Styles resolve when a state changes, never per frame. A disabled control keeps its resting fill.

Text views can't take that trait, so their classes carry the same states. A link and its underline
read in `info`, apart from the controls' `primary`. It tints under the pointer, deepens while pressed
and fills with `info` when Tab reaches it. A code block's
Copy code always shows, as two sheets and the word Copy while its button keeps the name Copy code:
both use `foreground` at 75% opacity at rest and in full under the pointer or with the focus.
A press says Copied or Couldn't copy in the answer's note. On the pinned text view the button
itself can't say it, and it has no focus ring of its own.

On both desktops, a secondary click on an inline link goes to the innermost span that listens
for a context menu (`nsh_core::input::context_link`), not to its paragraph. Clicking outside an
open menu still just dismisses it. On Windows, the Menu key or Shift+F10 opens the
focused link's own menu at the bottom-start of its text range. Ordinary prose and links
without a menu keep the text view's menu.

In a settled Chat message, a link's menu also offers Load preview: only that click starts a request,
and nothing is fetched before it. The brain loads it and the answer's preview area, a dynamic
child of the row, shows the host the page was finally read from (after redirects) with its title
and description under the text, or Loading preview… while it waits and Preview unavailable when
it couldn't load. The request is
numbered on the open pair; an answer from another pair is dropped with its generation. Leaving
the view cancels that visit's pending fetches but keeps loaded cards if the same conversation
and history are still being read. Clearing, deleting or replacing that history drops its cards
and cancels its fetches. A disconnect forgets requests still out (the brain aborts them with the
connection). Cancelled requests discard late answers; `CancelLinkPreview` cancels a fetch the
brain is still running, and fetches are bounded at 10 seconds. The text view's menu action
only loads a preview when the event supplies a previewable URL.

A token is named for its role, never its look or the component that first used it
(`attention`, not `peach`). Dusk and Day define the same names. A new need adds its token to the
file and to `Tone` or `Size` first, then uses it. Tests fail when NativeShell's reader reports
leaving something out, when a value in the file isn't text, when the file and the code don't
list the same names, or when Dusk and Day don't define the same names. They check a sample of
values against the design, not every one.

The dock's pill takes the opaque `background` and Kumo's five tones draw the cloud on the peek.
Tray **Settings… → Appearance** saves Look in the brain. The initial ordinary settings
snapshot, accepted answers and reconnect snapshots use the same generation-checked path.
The application root passes the saved Look to NativeShell's live color-scheme action, which
updates the window surface, including any open Settings window and typing panel. Returning to
Match system restores live system theme tracking, and the first commit after it is already in the
system's scheme: NativeShell's core resolves the look over the system's scheme it last heard, which
both backends keep reporting while a look is forced (below, OSC-924 and OSC-1758). Gate
capture presets can override display, but never write the choices to disk.
Drawings follow the look: `Theme::light()` for Day and the dark default for Dusk. The pump hands
a saved Day or Dusk to the drawing owner as soon as settings arrive, before the window has
applied it, so a drawing recovered at connect never takes the system's palette by mistake. For
Match system the owner reads the system's scheme through `Scheme` at start, when settings bring
it and whenever the root reports a change of the look as shown, so a drawing begun before the
window catches up still takes the system's palette. For a Gate preset's look the owner takes the
palette of the look as shown, which the root sends at start and on each change. A drawing already
shown keeps its palette, and the next one takes the new palette.
Drawings follow the system's reduced motion too. The root sends `reduce_motion()` to the pump at
start and on each change (`app::shown_motion`), and `Driver::motion` passes it to the shared
presenter, which holds [the rule](scene.md#motion-and-the-host-clock), and draws what changed.
The same confirmed snapshot controls Kumo's frame rate. The mounted stage updates its pacing
without remounting, restarting the animation, or waking a settled pose.

### The backdrop

The peek and the Chat panel are one view, `ui::card::ground`, which grows along the reveal. What
it asks for is `ui::theme::Backdrop`: Glass, the default, Blurred, or Solid. They are ordered by
what they need from the system (Solid nothing, Blurred a blur, Glass the system's glass), and
`ui::theme::effective` lowers the choice to the richest the system draws, so the Glass default
is Blurred on Windows.

- **Glass** (macOS 26 and later): the `glass-thin` tint over NativeShell's `glass_effect`
  (Regular), an `NSGlassEffectView` under the view's box and corners. It asks for no
  `macos_backdrop`, which NativeShell would draw instead. The glass picks a light or a dark base
  whatever the look, so the tint is as thick as muted text needs over either: both looks are
  80%, a little lighter than Day's `glass`.
- **Blurred:** the `glass` tint over NativeShell's per-view Windows backdrop
  (`windows_backdrop`), a host backdrop brush placed under the view's box and corners, or on
  the Mac its behind-window, always active `NSVisualEffectView` (`macos_backdrop`).
- **Solid:** the opaque `background`.

Each gets a one-point `border` hairline. The pill stays `background`. Every text field's
placeholder (`ui::theme::text_input`, which the composer and the Tasks and model searches share)
is three quarters of `foreground`; left unset, Windows paints half, which is under 4.5:1 on the
Tasks search's `secondary` fill on glass. On the composer's `card` over Dusk glass over a white
desktop, the tokens give about 5.2:1 for the placeholder and 4.1:1 for `muted-foreground`.
The main tab track (`muted`) and the narrow Tasks list's cards have that same tint. Their
secondary text (`ui::text::muted_on_card`) uses `foreground` at 75% in Day and 85% in Dusk
so it stays readable as the hover and press fills deepen. A list card's unsent-reply notice
keeps its red cue by mixing 30% `foreground` into `destructive`. The wide board is on an
opaque window and keeps its usual text colours.

At rest (Ready or Quiet) the peek's first line is the shortcut hint, its words and keycaps laid
out as one wrapping row so a line never breaks inside a word: "Hold Ctrl + Alt to speak, double
tap to write" while voice is on, "Double tap Ctrl + Alt to write" otherwise, in the platform's key
names (Control + Command on a Mac; see the composer below). It shows the live
chord, a saved custom one or the default (`Binding::named`), and only while the keys are `Armed`: a build whose
`Report` wires no `Keys` shows no hint, and a lost one shows the shortcut failure. The second line
is the glance row: the voice word, with a `primary` dot while voice is on, then the default model by
the name Chat's button gives it (`Settings::default_model_name`), each its own reader stop; a long model
name truncates. A hint too wide for the card wraps, as "Hold Control + Command to speak, double tap to
write" does on a Mac, and the card is taller by the lines it adds, so the glance row under it is whole.
`ui::card::measured_hint` lays the hint out unseen before the peek opens and tells the dock the extra
height ([the dock](#the-dock)). The card keeps that height while other words show, so it doesn't jump
from one state to the next. Until a catalog lists the model the row leaves it out, since a local
model's slug is a tag of ours and not a name. While the talk keys are down and a task runs, whether it shows Thinking or
Working, it reads "Task still running" instead. `Attention::working` says a task runs, not the
mood, since Kumo's own chat thinks with the same face. While a run that moved to the model on this
computer goes on ([runs.md](runs.md#falling-back)), it reads "Qwen3 8B on this computer is answering."

Closing the Settings panel or window saves edits to either name or the help instructions even
if the field never reports losing focus. A disconnect also ends the edit. If the text is invalid
or can't be sent, the peek says “Settings not saved”. Editing or cancelling clears it. On the
next accepted settings update, the shell retries unsent text if it still differs. A failed send
keeps the warning.

The warning replaces the ordinary glance, not a failure, control, hold warning, screen or drawing
notice, or answer. A screen reader hears it once per opening, after both hold and keys release.

A notice on the second line (unsaved settings, why a live hold's screen was left out, or what became of a drawing)
shares the card's 61 points, times the text size, with the state over it. It has two lines. On a work
area too narrow for the grown card the two shrink when they don't both fit, neither below its default
size, and neither is cut.
Known limit: the state leaves room for two lines even when the notice shrinks onto one, so it can be
smaller than it had to be. One reason stays off the peek, though Chat says it: "something is drawn
over the window…" (`ScreenNotIncludedUnreadable`) doesn't fit even at the default size, and nothing
sends it now.

Why a hold's screen was left out outlives the hold. A hold ends as its answer starts, which can
be at once, so `Runs` keeps the line for the run that answers it (`answer_screen_reason`) and the
peek goes on showing it for as long as it shows that answer (`Shell::answer_reason`): under the
reply as it is written, on the same two lines, with one line of the reply over them. A newer hold
takes it with the card. Only a line that came at the hold's release or later, or that says the
setting was turned off under the hold, is kept. One that stood from the hold's start, as "the model
can't take screenshots" does on a voice hold, could be read while the keys were down, so it goes
with the hold and every answer on such a model keeps both of its lines. Once the hold is over the
kept line has the last claim on the card: a drawing's notice takes the two lines, "The answer broke
off" or "Marks skipped" takes the second, and an answer that was stopped, failed or came back empty
says that with nothing under it. The line is there only while the card has that answer, coming or
said, on its open pair, and doesn't come back after it. At the default text size every such line is whole there at the Small,
Medium and Large widths. At larger text the card grows and it still fits; on a work area too
narrow for the grown card, where one line of the reply and the two lines no longer both fit, the
reply keeps the card and the reason isn't under it. Chat has it under the message either way.

A failure with nothing under it, as every refused hold has, wraps over the same room, three lines. On a
work area too narrow for the grown card it shrinks until the whole sentence fits, down to 12 points at
the least. Known limit: over a button, **Retry** or Esc's **Stop** or **Clear**, the sentence keeps one
line and is cut at its end. On a work area too small for the full card at the default text size, it
can still be cut. A screen reader gets the whole of it either way.

The root owns three values:

- `requested`: the last confirmed choice from the brain, shared with the Settings window.
- `drawable`: the richest backdrop the system can draw now. It starts at Solid.
- `backdrop`: the requested material limited to what is drawable, which the ground reads.
  Settings lists only the backdrops the system draws, richest first, and marks the effective
  one, so a saved Glass reads as Blurred on Windows. With only Solid drawable it hides its
  Backdrop row and the card is Solid without changing the saved choice. The pill and the
  Settings page remain opaque.

The ground's colour and its backdrop are reactive props, so a change repaints an open peek or
panel in place.

`platform::windows::backdrop` feeds `drawable`:

- It does nothing before Windows 11 (build 22000), the floor NativeShell keeps for the brush.
- Otherwise it subscribes to `UISettings.AdvancedEffectsEnabledChanged` (Settings → Personalization
  → Colors → Transparency effects) on the UI thread, then reads that setting and the contrast theme
  (`SPI_GETHIGHCONTRAST`) once. The dock is Solid while a contrast theme is on, or when either
  setting can't be read.
- Only the UI thread reads the settings and tells the shell. The transparency event comes on a
  thread of Windows' own, which only posts a message to the dock's window. `WM_SYSCOLORCHANGE`,
  and `WM_SETTINGCHANGE` for `SPI_SETHIGHCONTRAST`, make the window post itself the same one. Each
  re-reads both settings in a turn of its own. The bind re-reads them too, for a change before it.
- It sends `NativeEvent::Drawable` down the shell's native channel. `Shell::native` hands
  `Next::Drawable` to the root only on a change, and never once a quit is accepted (the tray's
  Quit, or the link marked quitting by a close press).
- A watch that can't start (no `UISettings`, or the subscription refused) leaves the dock Solid
  and hands the UI thread's failure back for the engine to log as one fixed line. A read that
  fails later sends Solid.
- An accepted quit queues the unsubscribe on the UI thread at once, before the binding's retire,
  whose barrier a timeout skips.

On the Mac, `platform::macos::watch` feeds it through shell-core's `TransparencyWatch`: Solid
while Reduce Transparency is on, otherwise Glass where AppKit has `NSGlassEffectView` (looked up
once at start; macOS 26 and later) and Blurred before it. Reduce Transparency (System Settings →
Accessibility → Display) is read on the main thread right after subscribing to
`NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification` and again at each, which asks for no
permission, so Glass falls back to Solid live. Its `cursor` and `primary_display` are read on
shell-core's `desktop`, and its input counter is shell-core's
`keys::input_stamp` (`CLOCK_MONOTONIC_RAW`, the brain's Mac clock), which is also its release
counter, so a release asks for the screen watch as on Windows. The diagram below is the Windows path.

```mermaid
flowchart LR
    W[UISettings change] -->|WinRT callback, under the lock| N[NativeEvent::Drawable]
    N --> S[Shell::native]
    S -->|on a change, not after a quit| E[Next::Drawable]
    E --> R[root: drawable.set]
    Q[requested] --> X[backdrop]
    R --> X
    X --> G[card::ground: tint and backdrop]
```

Blurred is a request, not a result. If NativeShell can't make or place the blur, it logs once,
stops trying for that window and tells the app nothing. The ground then shows the tint over
unblurred content.

At rest the reveal has no bounds, so the ground is hidden and no view asks for the blur.
NativeShell then drops the brush, and nothing in the panel-sized overlay is blurred.

While the ground shows Blurred, NativeShell redraws the whole overlay each frame instead of only
what changed, since it finds the backdrop's place by drawing the views. It places the blur after
the swap chain presents. The vendored Windows backend carries upstream's reuse of the placement
list (longbridge/nsh#5540, merged after 0.9.0): the surface keeps one list for all its windows,
and each see-through frame takes it, fills it and gives it back emptied, so a see-through frame
with no backdrop views keeps its capacity. A present that never took the list, such as an opaque
sibling window's, replaces it with an empty one, and a draw or present that fails after taking
it loses it; the next see-through frame then grows the list again. The full redraw costs
something while the peek or panel is open, not at rest.

Keep the ground a plain sibling with uniform corners. A filter, a blend mode, an offscreen
transition or a rounded clip around it would lose the blur or let it show past the corners.
There's no `BoxShadow` on it: a shadow would be re-baked for every size the reveal passes
through.

Measured on the reference machine (Gate release builds of main before the ground and of this change,
2,560 by 1,440 at 144 Hz and 100%, transparency effects on, on a quiet machine, 2026-12-05; base,
Solid and Blurred interleaved, two 38-second launches a case, the last 30 seconds counted;
other processes used 2.3 to 5.5% of the machine, a pair at most 2.8 points apart):

| Case | Shell CPU, base / Solid / Blurred | GPU 3D, this process | GPU 3D, DWM |
| --- | --- | --- | --- |
| Rest (the pill) | 0.27 / 0.27 (Blurred build) | 0.00 | 0.00 |
| Working peek, open | 10.7 / 10.6 / 10.8% | 0.45 / 0.46 / 0.48% | 0.15 / 0.15 / 0.29 to 0.33% |
| Chat, just opened | 0.83 / 0.83 / 0.88% | 0.02 / 0.02 / 0.02% | 0.02 / 0.02 / 0.40 to 0.41% |

Shell CPU is the process's cycle count over the 30 seconds, as a share of one core at its
3.7 GHz base clock; Windows' process times can't be used here, since their 15.6 ms ticks beat
against the 48 fps frames. So Blurred costs DWM up to 0.4 points of its 3D engine while the
peek or Chat is open, and this process under 0.2% of a core and 0.03 points of its 3D engine;
Solid costs nothing measurable. Not measured: presents and missed refreshes (PresentMon needs
rights the measuring session lacked), DWM's CPU, and the allocations above.

## Voice settings

Only the Windows graphics card voice can report `VoiceRuntimeMissing`. Its error line links
the package name to Microsoft's x64 Visual C++ Redistributable guide. A press opens the guide
in the browser; the app doesn't download or run the installer. **Retry setup** checks again.
The link shares Chat's keyboard focus and **Open link** and **Copy link** actions. If the
browser can't open the guide, the failure appears in a polite live region as in About.

The typing panel, pop-out and Welcome share Voice rows. The host declares support for speech
input and spoken replies separately; `Aids` declares microphone support. Windows supplies all
three. The Mac supplies microphone support only: the speech rows say so instead of
showing download sizes. Saved choices remain visible but read-only. The pump checks
support again before acting, including automatic microphone refresh. Only Welcome can start
a microphone check, and only with an available device observation and, on Mac, a grant.
Preview needs spoken replies, not speech input or a microphone. The first Spoken Replies
install's default waits for any other voice setup to finish before the shell offers Talk-back
once through `Settings::send_deferred_talk_back`. An idle pair saves On; a refusal gets no
error or retry. Links that cannot reconnect keep the saved preference without making the offer.

With both models supported, each switch
and the idle dropdown carry Paper's one-line description, and Settings ends the page with the note
that voice runs on this computer and only the words reach the model, as text.
`Settings::voice_section` projects the current model status, progress and available operations.
The shared buttons keep their short captions, but name the model or selected preview voice
for screen readers. Stop names Kumo's preview, not a selection that can change during playback.
Cancel voice setup names its broader scope: it applies to all pending setups.
The pump checks the opening
and connection again before sending a save. The microphone inventory and the audition are shared
across both hosts. Entering Voice refreshes endpoint metadata off the UI thread. On Mac a
change to the microphone grant or a return to Voice from System Settings refreshes it too.
Choosing a device rechecks it before sending the profile save. A pending or refused save does not change the
confirmed selection.
An endpoint recheck belongs to the Settings opening that requested it as well as the connection;
a worker reply after that opening closes cannot save a choice or launch Windows Settings.
If a previous check is still running, only the latest current opening's refresh waits for it.

The output owner only accepts Play when it can start an audio-only run without replacing any
other work. Stop or Escape revokes that sample through the same quiet path as ordinary speech.
Play and Stop submit to the link on the blocking pool. A Stop pressed during Play submission is
retained by the pump and sent only after Play is admitted.
The UI receives a terminal sample event only after the shared output owner has terminal control,
the exact data end and queued local quiet. It does not poll the speaker to re-enable Play.
Play reflects the queue's nonblocking availability check, including a pending spoken-reply mode
switch. The output sends a wake if an ordinary reply goes quiet after its other terminal events;
a contended snapshot does not pin the control disabled. The queue rechecks admission at dispatch.
The Settings section never opens a capture stream. A hold and Welcome's check open the
[saved microphone](microphone.md#which-microphone-a-start-opens).

## The link and the pump

When it mounts, the root starts the scene dropper (`kumochi_scene::deferred`), then shell-core's
link with `link::prepare` and `LinkStart::spawn`, on its own
threads. It uses `AudioSession::QueuedRequired`, and `shell::narration` picks what each pair asks:
`Conducted` where the host speaks replies (`Host::VOICE_MODELS`) and the shell draws,
otherwise `Plain`. On a `Conducted` pair a speech-start drawing step waits for its
sentence ([narration](#the-drawing-owners-port), [languages](voice.md#a-spoken-run)). A shell that doesn't draw has no presenter to answer for a
step, so narrated speech would end its pair. Output registration, speech packets,
retirement and cancellation are shell-core's. The drawing owner's
profile (below) replaces the empty sample (`TextSample::default()`) when the shell draws. The event channel is unbounded and always drained. The link
holds the only event sender, so the channel ends when the link does. If the dropper, `prepare` or
`spawn` fails, the shell asks the quit and logs `can't start the link` from the blocking pool.
The link starts only after the drawing owner (`shell::linked`). Where the shell draws, an owner
whose renderer is already closed (its platform refused the stage's wake) or whose preparation
threads didn't start ends the start at once, before any other root work: `app::refuse` exits
with `SHELL_EXIT_REFUSED` (71) on the spot. Nothing may hold that exit back: no log write, which
can stall, no release (Windows' is a no-op and the Mac's first touch hasn't run) and no thread or
blocking pool, so the backstop's 124, which the brain counts as a crash, can't come first. The
brain logs the 71 it receives. The shell never takes scene traffic it would have to refuse, since the refuser's
`SceneFailed` ends the scene in the brain, a retained scene's stored copy included, and the brain
that relaunched it counts no crash and clears no drawing for 71
([runs](runs.md#shell-crash-containment)). A link that can't start logs on a thread of its own
too (`note_failure`), dropping the line if the OS refuses one.

The pump (`shell/pump.rs`) is one task that takes the link's events in order, in batches
(`link::batch`), and hands each to a plain reducer, `Shell` (`shell.rs`), which holds the open
`Session` and a `presenter::Refuser` ([scene.md](scene.md)). It knows no NativeShell type, so it's
tested without the framework. What it does with each event:

- **`Connected`** keeps the session and tells the refuser. An open one disarms the start limit.
- **Any other state** drops the session and tells the refuser, and nothing is credited until the
  next `Connected`. `Reconnecting` waits for the link, which reconnects on its own after a first
  loss, and with no flag re-arms the backstop's attempt limit. `OutputUnavailable` means it won't
  come back: the shell quits, and that's final; nothing after it is taken. `Failed` quits the same
  way, unless the link can retry (`LinkHandle::retries`; the Mac's drawing replay link can't) and
  the dock is placed with a live tray that confirms it shows Retry: then the shell waits for a
  Retry or Quit pick ([the tray](#the-tray)). A link that can't retry and names a recovery (78, 79
  or 80) doesn't quit either: its dock shows the recovery until the user quits, as described above.
- **`Data` and `SceneData`**: every delivered frame goes to `Refuser::data` once, with
  `link::scene_naming`'s naming, or `Naming::Other` when it names none. Its credit is granted on
  that frame's own connection, so the brain's writer refills its 512 KiB window, and a scene a call
  draws on is refused once with `SceneFailed` through `send_control`. A stale generation earns
  nothing. If the mailbox refuses a refusal, the shell seals the session at once, forgets it and
  ends it with `LinkHandle::end` on NativeShell's blocking pool; the link
  then reconnects.
- **`ModelChoice`** goes to `Runs`' by-id tracker ([ipc](ipc.md)) first thing in `chat_heard`,
  before any of its early returns, and only from the open pair's generation, because request
  numbers start again on each connection. `chat_settle` ends with `model_settle` on every
  settle, whether or not a panel or Tasks shows. The composer first closes any expired question;
  task intent returns a loan before the composer and Tasks are projected. A loan never shows or
  edits its borrowed model in the chip. Once the selection is settled, `model_settle` sends the
  read `Runs::model_read` owes and
  the pair's next screen request (`Runs::screen_ask`, for `Runs::screen_request_target`, through
  `LinkHandle::try_send_read`; a refused queue leaves it retrying), hands a read the link didn't
  take (a closed pair or a full control queue) back to `Runs::model_unsent` to retry at
  `MODEL_READ_RETRY`, and
  posts a `Wake` at the nearer of `Runs::model_due` (a failed read's retry, or a read's or
  write's deadline) and `Runs::screen_ask_due` (a refused or unanswered screen request) only
  when that instant moved.
- **`ScreenOfferAnswered`** is the ordered answer to this pair's request, applied only from the
  open pair's generation: `Runs::screen_answered` takes it for the current
  `Runs::screen_request_target` before its deadline, and only a `TurnedOff` it accepted clears
  the marks. A stale, expired or unsolicited reply drains without that effect, and a
  `ScreenHolds` is a broadcast that never answers a request; a reply from another pair is
  dropped whole.
- **Everything else** is dropped: control lists (`ScenesV1`, legacy `Scenes`) owe no credit,
  settings and account state arrive unasked on connect and owe no reply, and the rest answer flows
  this shell never starts.

The last match names every link event, with no wildcard, so a new event doesn't compile until
its disposition is chosen there. The capture pass before it keeps its wildcard, so a new event is
checked against that pass by hand.

When the event channel ends, the pump retires the binding (below) and asks for quit. Neither the
pump nor the reducer logs, and no log carries a frame's content.

**Two routes.** Beside the link's events the pump takes the native route's `NativeEvent`s: the
UI thread's receipts, `Due` when a request's deadline comes, `Destroyed` when the bound marker's
window is destroyed, and `Quitting`. When both routes
have events, they take turns: one native event, then the link's next batch, so a flood on either
can't hold back the other, a link state or a quit included. After `TURNS` (2) turns in one poll,
one for each route, the pump returns once, already woken, so the engine polls its other tasks (an
answer's waiter, a close press, the quit) before the rest of a backlog; then it goes on in the same
order. A poll that finds nothing waiting starts the count again. Only the link's end ends the pump;
the native senders the root keeps never hold a dead link open, and the native route's end only
stops its reads. There is no timer or tick in the pump: a deadline arrives as `Due`.

**The drawing's route.** `serve` is `run` with no stage route when the shell doesn't draw, so
the two routes and `TURNS` above are unchanged. Given the drawing owner and its `Stage` (a build
whose platform draws, below, and the drawing owner's tests), `run` takes a third route, the stage thread's events, in the same rotation (link, native, stage),
with a third turn per poll. After every event of any route, including each event within a link
batch, the pump settles the drawing (`Driver::settle`, below) and keeps one timer, made by
the stage's `timer` for the next deadline. A new deadline replaces it and the old one drops,
which cancels it (NativeShell's
`timer_until` cancels on drop). No deadline means no timer, so a drawing at rest never wakes the
pump. The pump takes a queued event without registering a waiter, so a backlog on one route costs
the idle ones nothing. When the link ends, the pump closes the stage route, so a later post comes
back to the stage, and gives the events still queued to the painter so their leases come home,
without applying them. A deadline already owed when the pump starts is armed before it first waits.
Native events print only their kind in `Debug`: even a prepared drawing's worker result and
metadata stay out of the output.

A reconnect repeats the credential read and the brain launch that the start limit exists for, and
the link's own attempt deadline can't interrupt them, so with no flag `Reconnecting` arms the
attempt limit again until the next open `Connected`.

### The drawing owner's port

`drawing.rs` manages the drawing and host lifecycle for this shell. `Shell` holds
`Scenes::Refused` (the `Refuser`) or `Scenes::Drawn`, the owner. The root asks
`Drawings::started` for the owner and its stage route, which it gives whenever `drawing::draws`
does ([the flag](#the-draw-timing-flag)), and `serve` puts it in place of the refuser. A build
that doesn't draw keeps the refuser, and one whose owner didn't start doesn't link
([the link](#the-link-and-the-pump)). `Drawings` holds the
presenter, its frame loop, the scene watchdog's deadline with the session it was armed in, the
renderer's `Painter`, the `Spawn` that runs each preparation (`Work`) off the engine thread with a
text measure (its `Completion` comes back as `NativeEvent::Prepared`), the last synced sample,
whether that sample changed since the painter last painted, the painter due already asked about,
the drawing host's machine (`DrawingHost`, [presence.md](presence.md#the-drawing-host)), the
dock's anchor and the restack out for it, a refusal a receipt owes, the quit's wait for the host's
proof, whether a cut is owed, the dock's last settled geometry, the stage the drawings were last
given, and the scale the open host shows at. The painter posts to a
`Sink`: a lock-free queue (`concurrent-queue`) as deep as `SINK_EVENTS`, render's limit on what the
stage may owe at once, and the pump's `AtomicWaker`. The queue never waits, locks or allocates,
which async-channel's wake can't promise, and an event it can't take comes back to the stage.
Waking a waiting pump still runs NativeShell's task waker, which takes its own locks. Either
end's drop closes the route. `Driver` (`drawing/driver.rs`) borrows the reducer's link, session
and settings and the `Drawings`, adapting them to shell-core's `presenter::owner::Port`. `Shell`
queues the driver's watch asks and acts (including a sealed session's `Act::End`) for the root,
then drains the driver's stop outcomes from `Drawings` in order for the pump's speaker. A seal
forgets attention as the refuser's seal does:

```mermaid
flowchart LR
  link[link events] --> pump
  natives["native events (Prepared)"] --> pump
  stage[stage thread events] --> pump
  timer[one drawing timer] --> pump
  pump -->|each event| driver[Driver]
  driver -->|settle: cut, paint, deadline| painter[Painter]
  painter -->|requests| stagethread[stage thread]
  stagethread -->|Sink| stage
  driver -->|deadline| timer
  driver -->|Work| prep[preparation threads, one Measure each]
  prep -->|Completion| natives
  dock[dock placement pass] -->|DockPlaced| natives
```

- **Intake.** `connected` starts the presenter on the session's generation. `described` passes the
  connection's `ScenesV1`, or an empty list for a legacy `Scenes`. `scene` passes every scene
  frame with the runs' classification, stale ones included so the presenter drops them.
  A commit can await its run's first state in the [scene queue](scene.md). A cancelled input's
  first state cuts only its own scenes, not a queued successor. After the stop and
  watch updates, `registered` resumes it only on the same open session. The session earns
  only what the presenter credits. `ended` forgets the session and its drawings without
  ending it (`owner::forget_scene_connection`). `connected` and `ended` then
  redraw, so the host follows a presenter the change emptied.
- **Controls.** `send_control` sends on the open session. `send_stop` sends through `Sent::send`:
  a control the mailbox refuses on an open session seals it (`Session::close`) and asks the root
  for one `Act::End`, and the owner then forgets the session. `tell`, a stop whose local effect
  already happened, goes through `send_stop` too. What each stop came
  to goes to the pump's speaker stops (The hold owner, below). Credit is granted only when it's more than zero.
- **Cuts.** The owner cuts once for a batch that cleared or stopped a scene or failed a scene or a
  step, and again when it forgets a connection. A `ConsumptionReady` re-enters the batch, so one
  dispatch can cut twice. `cut` sets a flag and `take_cut` takes it, so any number of cuts before
  the painter takes one owe one.
- **Stage events.** `stage` gives each event to the painter (`Painter::take`). A paint that failed or
  counted is acknowledged to the owner (`owner::ack_paint`); a tick draws a frame (`owner::frame_at`)
  and asks for another only while the drawing moves and the painter is open; a barrier's report asks
  after an overdue host (`owner::overdue`). `prepared` hands a worker's `Completion` to the owner.
  Any other data frame credits its bytes only on its own connection.
- **Host receipts.** `stage` hands `Opened`, `Retired`, `Ended`, `Stopped`, `Excluded` and the
  current anchor's `Restacked` to the host's machine, and a counted paint to `painted`. A receipt the
  machine answers with an error owes a refusal to the next settle; `Stopped` always does, so a
  drawing still preparing is refused too. The stage route's end calls `stopped(None, false)` and
  owes the same refusal, so a renderer that closed with no `Stopped` opens nothing again. The
  host opens under the capture lease in force, which covers it and binds it to the drawing slot
  ([capture exclusion](#capture-exclusion)): the lease puts that cover back when it ends, even
  one revoked while its first snapshots are still out. A lease already over when the pump's turn
  takes the bind holds nothing, so the pump asks the renderer to put that host back itself.
- **The anchor.** The dock sends `Anchored` with the dock's window after each confirmed pass that
  placed it (a first placement, a move or a display refresh), since another topmost window may
  have come between them, and `DockPlaced(None)` clears it. An open carries the last anchor, and a new one
  restacks the tracked host. Every anchor, a cleared one included, voids the restack before it,
  so only the current anchor's `Restacked` answers, and its `Wrong` stack ends the host as an
  `Ended` does. The anchor's Debug prints no window.
- **Settle.** After every event, `settle` first gives the host its turn. Once the link's quit is
  admitted (`LinkHandle::is_quitting`), the host is retired for the last time before anything
  else, so a proof that lands before `QuitBegun` opens nothing. Then the refusal a receipt
  owes, in place of the first sync, or a sync of the last sample that refuses at once when it
  errs; after either refusal, one more sync of what it left. One refusal per settle: a sample
  still refused is owed to the next. Then it takes the owed cut, so it fences every later
  submission, then paints the committed sample once if it changed (`sync` latches that, never
  painting inside an owner sequence) or the painter owes a paint. A picture that fails to record is
  refused through `ack_paint`, which can cut, so the cut is retaken and the paint tried again, at
  most once per picture. It returns the earliest deadline: the watchdog's, the painter's next
  due or the scale wait's. A due already asked about is left out, so a stuck one never wakes the pump again but can't
  hide the watchdog, and a closed painter has none while the watchdog still stands. `due` fires
  the watchdog if its deadline is past and asks after an overdue host if a painter due is.
  When the pump's next timer ends an authored rest on the shown drawing host, that wait holds
  the platform's fine-timer guard (1 ms on Windows; macOS assumes ordinary waits are on time,
  which hasn't been measured). Waiting for the frozen key-up frame also holds that guard,
  for at most the two-refresh admission window, even when an earlier deadline fires or rearms.
  The guard is released when settling the wake or another event leaves no fine wait, and on pump
  shutdown. Before yielding, the pump rechecks an armed fine wait that the final shell settlement
  may have invalidated, for example when a refused capture lapse ends the session. Ordinary
  deadlines, including a secondary release waiting on primary admission without frozen ink,
  don't acquire a guard by themselves.
- **Placement.** Each `DockPlaced` with a geometry gives the drawings their stage through
  shell-core's shared policy (`presence::stage::machine::settle`), then
  `Presenter::set_stage`, and a changed stage redraws. The dock's footprint is the pill's corridor
  with the peek's card, Kumo's square above the card, and the docked panel's rectangle while the
  overlay draws an open panel's glass. A shown drawing keeps its stage while it still fits, so a
  panel closing doesn't move it. It takes the best stage again when the dock's place or the
  overlay's own rectangle changes, though drawings may lie under the overlay. A drag preview moves nothing, and `DockPlaced(None)` keeps the
  last stage. A frame of the current session places first, so a new drawing
  takes the best stage, and `connected` forgets the last stage, so recovered drawings take it too.
- **Scale.** The stage is in logical pixels of the primary work area at the dock's scale; the host
  covers the primary monitor and maps logical to physical at its own `Opened.scale`. A display or
  DPI change reaches both apart: the dock's next pass settles at the new scale, which drops a kept
  stage, and the stage thread ends the host (`HostEnd::Display`), which reopens after its proof.
  While the host the machine tracks shows at a scale other than the dock's, `settle` paints
  nothing and the changed sample stays owed. Losing agreement also cuts the painter, so a frame
  submitted before in the old units can't count when its receipt comes back. It paints again
  once either side catches up, in either order. If they still disagree `SCALE_WAIT` (2 s, not
  yet measured) after agreement was lost, the drawings are refused, and again each wait while
  they disagree, so a dock that never settles again can't leave a drawing pending.
- **Held device.** The painter's stage holds no device at rest. A hold's start (the hold
  owner's `TurnBegan`) and a run's start or first stream (`RunState` `Thinking` or
  `Answering`) call `Drawings::wake`, which warms the stage (render's `Renderer::warm`): its
  thread makes the device and label raster while the person speaks or the model answers, so a
  first ink doesn't wait the 260 to 300 ms a device takes. Opening Chat or the typing panel
  wakes nothing: a typed send's first signal is its run's `Thinking`, so its first ink waits for
  what is left of those 260 to 300 ms only when the model's first step comes sooner than that.
  Until 27 December 2026 the panel field's focus and the Chat window's show woke the stage too,
  and the device then stayed for as long as Chat was open: about 76 MiB of the shell's private
  bytes (about 231 MiB with it, 154 without, the release Gate shell with Chat open for 118
  seconds on the reference machine). The stage holds them for render's
  `WARM_IDLE`, 120 seconds past the last wake or the last host, whichever is later, then lets
  them go as a stage with no warm does; a wake in that time moves the end and makes a device the stage lost. 120 seconds is
  the brain's default run wall clock, so a run that woke the stage seldom draws its first step
  after the warm has gone. One can: a typed Claude Code turn that waits for Claude Code to be
  found (`finding_wait_s`, 30 s by default) gets a fresh wall clock when that wait ends, so it
  may draw up to about 150 s after `Thinking`, and `wall_clock_s` may be tuned up to 240 s. Such a
  run, silent until it draws, waits for the device at its first ink. Until 9 December 2026 `Drawings::new` held the device for the
  session. That cost the shell about 80 MiB of private bytes at rest (138 to 217 MiB) and 0.02
  points of one core (0.09% to 0.11%), from `bench idle` on the reference machine with the
  release shell before and after, four interleaved 60-second samples on 7 December 2026, and one
  NVIDIA user-mode driver thread at about 85 Mc a minute: the release Gate shell at rest went from
  about 270 to 305 to about 238 Mc a minute without it (`QueryThreadCycleTime` per thread, 60
  seconds at rest after 40, 9 December 2026). A lost device is still dropped, and the next open
  makes a new one.
- **Preparation and text.** `Drawings::start` builds a presenter on the
  overlay surface staged by render's `Stager`, a `Painter` that shapes labels in `FAMILY`
  (render's `system_family`: Segoe UI on Windows under an English UI, `.AppleSystemUIFont` on
  the Mac) and posts to the route it returns, and the preparation threads
  (`drawing/prepare.rs`). There is one thread per visible picture on one async-channel queue, so
  four jobs run at once; the presenter's eight job slots, cancelled jobs included, bound what
  waits. Each thread
  makes its own render `Measure` in `FAMILY`, since a shaper measures on the thread that made it,
  and hands each `Completion` to the pump as `NativeEvent::Prepared`. Without the family (no
  shaper) every label fails at once with the measure's failure. A job is enqueued without waiting;
  the threads end once the spawn drops. `text_profiles` is the link's per-attempt snapshot when the
  shell draws: the shared corpus sampled with `Measure` in `FAMILY` on its own thread, never joined,
  one probe out at a time and one started per attempt, kept once it has one, and always the family.
  The link asks once at the start of the attempt, so the probe can run while the brain starts.
  The sampler returns a snapshot and, if still measuring, an answer channel. The link thread
  waits for the answer, the channel closing, Quit or the UI dropping the link, until the earlier
  of the attempt's deadline and 250 ms from the probe's start. Quit keeps the current snapshot
  under Quit's own connect rule; a UI drop cancels the connection. The [handshake](ipc.md)
  takes the settled snapshot as a value. So the profile, the preparation and the label raster
  use one text engine and one family.
- **The hold's line.** A screen hold's `StartLine` gives `Drawings` a `Sampler` over the primary
  display (`Watch::primary_display`: the monitor the host covers, not its work area). It also
  requests mask preparation at that display's size; the stage does this without opening a host.
  Each stage tick samples `Watch::cursor` into it on the refresh clock (`Tick::at`), and records separately
  when the cursor read actually completed. It hands the painter the timed line
  (`Painter::set_hold`) at the brain's edge width for that display (`2 · EDGE · shrink`). The host
  is wanted while the line has points, past the 24-logical-pixel dead zone, and ticks go on while
  it runs. The frozen clock records when the key handler
  heard key-up. The two-refresh-interval receipt budget starts then, even if the pump handles a
  queued tick before the End event. Recognition shares a fresh release cell with the stage's sampler.
  Before queuing End, the keys publish that instant, not the event time used to recognize the
  gesture. After each cursor read the sampler checks that gesture's cell without waiting.
  A read completed at or after a published key-up changes neither the trail nor the last read
  time. If a late read got through before publication, a trail with points still makes the hold
  voice-only. An empty trail needs no paint receipt
  but still waits for any pending monitor list before cover. On the primary display, only a
  matching frozen receipt within the budget can start cover for a drawn trail.
  `Watch::display_at` selects the display under key-up, never the nearest one;
  its bounds and scale are checked through cover
  and watch. A stable secondary receives a picture without the primary trail. If a primary frame
  is still out at key-up, the pump stops sampling but keeps the gesture until the renderer
  answers. Only a successful paint decision before the same deadline can start cover. Where the
  platform has `Watch::MONITORS`, a screen hold lists the monitors as it starts (`Next::Monitors`)
  and its picture waits for them before cover, up to 250 ms, to name the one under the pointer
  ([screen.md](screen.md#display-under-a-point)). Losing the
  host or receiving a new display notification invalidates the trail even at the same bounds.
  A matching capture completion thaws the line so it continues fading without adding a point.
  If the mask exceeds the renderer's budget (as on a 7680×4320 primary), the confirmed
  opaque stroke supplies the release's ink instead and clears on completion without fading.
  The keys read the pointer at a recognition and at each end
  they deliver (`HoldKey`'s `pointer`, a `ReleasePointer` whose `Debug` prints no numbers); an end
  only the fence sees has none. `Begin` shows the screen only under the offer its key-down
  saw, still current: `current_offer` is the brain's `ScreenHolds::On` for exactly the target's
  model, by route and slug, with the show-screen choice on and the target on that model by the
  chat's committed answer (`Runs::screen_target`, never the thread list's row; an unread chat is
  voice only, [ipc](ipc.md#screen-holds)), while this shell draws and has a display, its watch and
  keys, and a release counter (`Watch::RELEASE_COUNTER`), which Windows and the Mac both have.
- **Narration.** On a `Conducted` pair, a speech step waits for Kumo's sentence. Each connection
  attaches its own narration to the presenter, so no step waits for the last pair's voice.
  `NarrationReady` runs the owner's pass on the pair that sent it. A narration too busy to answer
  is waited for on the blocking pool (`Act::RetryNarration`), then `NarrationRetried` runs the
  pass again, on that same pair only. A refused update seals the pair and ends it once. Windows
  and the Mac ask for `Conducted` where they draw.
- **Drawing ownership.** The drawing driver's plain Escape, activity and run callbacks are no-ops;
  the shell applies run state in Chat. Where it doesn't draw, the shell starts neither the
  drawing owner nor `text_profiles`, so it measures
  nothing, opens no host and refuses every drawing. Where it draws, each scene frame carries its
  run's `scene_disposition`, so a stopped run's later commit is admitted and dropped, and a
  cancelled input's newly named run is stopped through `named_run_stop`.
- **Draw timing.** A Gate build's `--draw-timing` gives the pump the replay's question. It
  stands in for a hold: once its pair admits turns, `ask_fixture` wakes the stage as a hold's
  start does and sends the question once the stage has reported `Warmed` (or stopped, so a
  refusal still shows), as a hold's speech outlasts the warm. So step 0 times first ink in a
  session already up, through `typing::submit` as a typed send
  does but with no box to answer ([offline drawing timing](input.md#offline-drawing-timing)).
  On the input counter, `drawing/paint_stamps.rs` stamps each step the presenter accepts as
  shown into `draw-paint.stamps` beside the brain's receipt. Each stamp comes with the wait
  since the stage answered the presented frame that counted the step. The same observer
  records readiness, activation, the activation route, and watchdog and frame ages in
  `draw-rest.stamps`. A watchdog wake from a stale generation is not recorded, and a step's
  timing is retained only when its matching paint counts as shown. No other launch opens
  these files.

### A stored drawing from history

A work row offers Show drawing for each stored drawing it names (`chat_view/work.rs`), numbered
when there are several, then Cancel while it comes and Hide once it shows. `shell/chat/stored_drawing.rs`
gives it one owner: the conversation visit that pressed, its member's history (Kumo's chat or the
task it shows) and that history's open thread. The press asks that history, whose pump sends
the request with its pages, and the visit is kept as `Model::drawing`. `follow_preview` checks
the owner before anything else, at the start of each host settle (`Shell::drawn`) and again in
`chat_settle` after the hosts are checked: it revokes the ask once the visit is gone or no longer
admitted, the conversation moved to another history or thread, that thread's Clear or delete is
under way, an erase is requested, or the pair has closed: a replay answered after the session
closed but before its end reaches the pump never opens the host. Then it hands the whole log to `Driver::show_preview`,
takes down a drawing no longer wanted, and marks the ask unavailable when the presenter refused
it or stopped showing it; a change made in `chat_settle` asks the pump to wake at once, so the
host follows in the next turn rather than at an unrelated event. Each ask carries an id
(`Threads::drawing_ask`), and a row's Cancel or Hide names it, so it counts only from the visit
that asked and only for that ask, never for a newer one. While a drawing is still coming or
shown, Esc after a hold (its question still waiting for an answer included), consent, question or
voice sample takes it down and nothing else, and
plain Esc is held for it; an unavailable ask only offers its retry and takes no press. The peek's
fallback Esc control (`escape_control`) stays away meanwhile, since a press would only hide it,
except its Stop for a waiting question, which comes first. The rules are in
[presence.md](presence.md#a-stored-drawing-shown-again).

## The hidden window's binding

The backend's `Host::REPORT` fixes the roles' `Report`
([presence.md](presence.md#roles-and-surface-bindings)): `Surfaces`, `Keys` and `Pointer` have
the binding below, [the dock's keys](#the-docks-keys) and [the screen watch](#capture-exclusion)
as their backends, `Escape` has the dock keys' plain-Esc lease (Held Esc in [the message box](#the-message-box)), and
`Drawing` has [the drawing owner](#the-drawing-owners-port). `Dock` and `Tray` report `Unavailable(NoBackend)`. Windows' `Host::run` registers the marker
components on `AppOptions::components` (the dock's, the panel's, the app window's and the quit
question's). The root mounts the dock's at 0x0: a disabled, untitled window of its own class that
NativeShell initially adopts under its hidden host if the dock window doesn't exist yet.
The bind resolves the marker element's window after the mount batch and reparents the marker
from that host to the dock if needed, without waiting for paint. It refuses the host as a dock.
The marker's view has no visible rectangle, so the marker is never shown, takes no input and
covers no pixel. Only the dock's placements (below) move, show and hide the dock window.

When the pump starts, the reducer asks the bind (`presence::surface::Binding` for the dock's
slot) with `ANSWER` (1 s) to answer, and the root runs it on the UI thread with
`run_on_main_thread`. That runs after the mount's batch, so the framework has tried to adopt the
marker by then.

The marker keeps the parent it was adopted under. The root mounts it with one prop, so the pin
hands it its props in the mount's own batch on the UI thread, straight after the adoption's
`SetParent` (the pin's `native::component`, then `native::component_props`), before any closure
from `run_on_main_thread` can run. Closures don't always run one after another, though: the pin's
`WM_SIZE` waits up to 16 ms for the engine's layout and runs every closure that arrives meanwhile,
so one can run inside another's window call. The dock guards for that ([The dock](#the-dock)). Its first `set_prop` records its immediate parent then, once a
marker. The bind takes the marker's immediate parent as the dock's surface only if it is still that
recorded parent and a top-level window of this thread and process. It never searches: a missing or
destroyed marker answers `Gone`, and one never given its props, moved to another window since,
under a window that isn't top-level, or of another thread or process answers `Refused`. No title,
enumeration, foreground or class is consulted. A marker binds once: after any bind it refuses.
A successful bind records its surface in the marker's record, and only a retire for that surface,
or the marker's destruction, clears it; any other retire answers `Done` and changes nothing.
When Windows destroys the marker while it holds a binding, its procedure sends the pump
`Destroyed` with that surface: one `try_send` on the unbounded native route, which never waits
and logs nothing. The sender reaches the UI thread in a call the root queues before the pump's
first request. The dock's proxy sends the same `Destroyed` when its own window is destroyed from
outside ([The dock](#the-dock)), so either window's end settles the binding and stops the
placing; the dock may then stay where it is, without its proxy, until the quit. The pump settles
the binding, and when no bind was out the root logs `the hidden window's marker or proxy was
destroyed before its binding retired` from the blocking pool, with no field. The notice is about
the marker's or the proxy's own window: it doesn't show that the main window is gone.

The marker's record on the UI thread is this module's witness. It holds the marker's window and
its binding until Windows destroys it, and the one marker's place until its Rust owner drops, so no second marker
gets a window, even after the first one's window is gone. Its procedure ignores a close sent from
anywhere else, so only its owner's drop destroys it on the normal path. The witness guards only
this module's own reads: the framework keeps its own copy of the handle and hides that window as
it unmounts the component, before the drop, so a marker destroyed by other means first leaves that
copy stale. The class is registered once a process, with this module's procedure, and markers are
made by its atom; with no module handle or a failed registration, a taken name included, the marker
gets no window and the bind answers `Gone`.

A short task the root owns waits for each answer and hands it to the pump. A request with a
deadline sends `Due` instead when the deadline comes first, and the task ends there: the closure
still runs on the UI thread, and the retire the pump then asks is queued behind it. An answer that
never comes back (the closure dropped or panicked) arrives as `Lost`. The binding's rules are in
presence.md: one bind, only the matching receipt before its deadline, a failure is final, and the
retire is queued behind the bind and stays owed until it is confirmed or the window's destruction
settles it.

The reducer decides the bind's outcome once, and the root logs it from the blocking pool as `the
hidden window's bind answered` with two fields: `kind`, and `ms`, the whole milliseconds from the
ask to the pump's decision. `kind` is `done` only as the binding takes the answer, `late` when
the deadline fails the bind first, a success already queued included, and `refused`, `gone` or
`lost` for a failure answered in time. The marker's destruction ending the bind is `gone` before
the deadline and `late` at or after it, even if `Due` hasn't been heard. A bind the quit retires
before its answer logs nothing. The line carries no handle, id or other value; the retire logs
nothing.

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
transparency for the entire window. This was measured on 0.8.0; 0.9.0's code for it is unchanged.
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
reads the lease again, and tells Kumo quiet, and gives plain Esc back (Held Esc, below), once it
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
app's hidden host window, which was silent too when measured on 0.8 (0.9.0's code for it is
unchanged), so it isn't used. An event raised on a window's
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
goes through the working-task question below. The proxy's callback reads only the tray's own state,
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

## The typing panel

The click-through overlay draws the panel's glass, Kumo and his trail. A separate, transparent,
frameless `Panel` owned by the overlay draws the Chat transcript and composer at their final size.
A click inside the exposed peek, a double tap, the tray icon, or **Open Kumochi**
asks for the keyboard. The bar, hover, voice and status changes cannot make that request.
The native editor uses the theme's body font, line height, and text and hint colours. Equal
padding above and below the line keeps the editor centred in its minimum 44-point hit area.
Chat and an open task share a static AI notice below the composer, regardless of the model.
It isn't part of the transcript or a live announcement. It leaves the room to the draft and
conversation in a short host and gives way to offline and recovery guidance. The room that
sizes the transcript and draft is measured above the caption.
The icon toggles; the menu command only opens. Dismissing an activated tray request does not
restore focus to the taskbar.

If the current drawing pose is not proved clear of the proposed glass, the pump reserves the glass
rectangle before it asks the dock to admit the panel. A drawing sample and the site it was submitted
for share a pose stamp: even a work-area change that keeps the same logical stage invalidates it.
Shell-core's `stage::admission` waits for a complete positive presentation since ink last moved:
a scene, step or place that came, went or changed (`Presenter::moves`). A fade or another motion
that stays in the card renews the pose, which the dismiss picker matches exactly, but not this
proof. Only resting cards are compared with the glass, so nothing proves it clear while a motion can
carry ink outside its card (`Presenter::ink_travels`): a position, scale or rotation track, or a
slide, fly or pop entrance. Chat then waits for a frame from after the motion, or the limit. Submission
and dropped, partial or stale answers do not release it. Both native docks check the permit's
opening and geometry before granting glass or input. If a dock moved, it rejects the
offer once; the pump waits for fresh proof or the original deadline. If Hide or dock loss reaches
the pump first, the rejection settles that ticket without waiting for a native hide. At 100 ms
the opening proceeds even without proof. Hide, loss of the dock, quit, or a revoked shortcut cancel
the held opening. A known empty or disjoint pose needs no paint wait. The receipt proves a successful
surface present, not when the window system first composed the panel and drawing together on-screen.

A 60-point header sits over the glass: Kumo's place (the overlay draws him there), the Chat,
Tasks and Settings tabs as one nsh-base `Tabs` switch, and Kumo's state word, which says nothing
while he is ready. A silent hold shows “No speech detected” in both headers. The smallest
window can cut it short; the peek and screen readers keep “No speech detected. Try again.”
Above default text a full-height dock (`short_for_text` is false) reserves
eight em for the state, even when empty, taking the second row with the button if needed.
A short dock keeps the room for the box and its notices. Beyond that the state gives way first: it is cut to one line with an
ellipsis, down to nothing if need be, while the host's button keeps its width. The panel's is an
icon wherever it shows (`AS_WINDOW`, a window with an arrow out of it, through `compact_icon`),
with the quiet look of Dismiss one…'s icon beside it: a screen reader and its tooltip say Open as
window. The pop-out's Back to the dock keeps its words.
A button that no longer fits beside the tabs takes the word with it to
a second row, and the header grows to hold it; Kumo's place and the tabs stay in the first. The
pop-out's words do so only above default text, so a first waiting task never adds a row there. The
panel's icon does so at any text size, which at default text takes a panel under about 377 points
wide; up to about 400, a first waiting task moves it down. A dock under 240 points tall times the
text size (`TALL`) keeps one row. Above default text the
Tasks count keeps its place while it is nothing, so a count never moves the button between rows,
and a count past 99 reads 99+.
`presence::navigation::Navigation` holds the tab and Settings section;
every opening starts on Chat with the cursor in the field. The tabs take no input, and Ctrl+,
does nothing, until the opening is activated. Input admission ends when the opening starts to
close. Arrowing onto a tab selects it and keeps focus on the tabs; a click, or Enter or Space
on the selected tab, moves focus to the Chat field, the Tasks tab, or the current Settings
section. Ctrl+, focuses that section even when Settings is already selected. A Settings
destination may name a row instead of a section: the row implies its section, and arriving at it
scrolls it into view and focuses its control. Escape from
the header, Settings controls or the field goes through the shell-core Escape decision; IME
composition and an open overlay take their own Escape first. Only `Dismiss` reaches presence
to close the panel and apply the opening's foreground-restore policy.
Only the selected body is laid out, so Tab, hit testing and a screen reader find one body;
the hidden field keeps its text. The Tasks tab carries a count of the tasks that need you
([Tasks](#tasks)). Above the default text size the tab always keeps the widest count's room, so a
count that comes or goes moves nothing; with no count that room is split around the word, which stays
in the tab's middle. The Settings tab marks connection attention, including when
another tab or Settings section is selected; its accessible name carries the same information.

The panel and pop-out render the same section views.
Each host can save Appearance through the profile settings authority. A panel save carries
both the current activated panel's ticket and the generation whose settings were shown.
Delete… confirms where it was pressed, in the panel or the pop-out, with the same Cancel-first
dialog ([Delete everything](#delete-everything)).
Settings updates reach every mounted view without moving the foreground.

The panel (`panel.rs`, with `panel/header.rs` and `panel/fit.rs`) is shared code. It reaches the
system only through `platform::Panels`, on the UI thread: the dock's confirmed geometry and
whether the dock is mid-turn, the opening's frame, its input shape, whether its field lays out
inside it, the one foreground claim, the field check, where the foreground went, the hide and
whether the panel is shown.

Both halves serve each opening through one machine, `panel/serving.rs`, with its own conformance
tests. It owns which opening is served and its one claim (ready, claiming, tried, confirmed):
- a new opening waits while the last one claims or still holds what it took;
- the claim runs once, and a refusal stays;
- the field confirms once while the hold still holds;
- a hide waits while the dock is busy or a claim or give-back is in progress, and gives back what
  the claim took only when it restores.

Each half keeps its own UI-thread slot and does its OS work in the machine's closures:
- The Windows half (`platform/windows/typing.rs`) supplies the activation and read-back, the
  foreground to give back, the region, the foreground's owner and the tray menu's continuity.
- The Mac half (`platform/macos/typing.rs`, [The Mac](#the-mac)) supplies making the
  panel key and reading it back.

Where no backend runs, the frame answers that no dock is placed, so every opening ends
`TypingEvent::Refused`.

### Open as window

`surface_view::Mount` gives the panel and pop-out the same Chat, Tasks and Settings bodies and
separate focus targets. The hosts still own native placement and admission. Each host's box is its
own custody editor; the arriving view's box is read-only until custody hands it the slot and its
words (custody.md, "The view's duties"). The box that hands over keeps an editable field, whatever
its host's admission, until it enters again, and its last leave still takes a key already on its
way after that: each is late words for the slot it left, which custody takes only while the slot
stands where that leave left it, so they join the taker's draft, merged onto what it typed since,
and never reach another conversation's (custody.md, "Late words"). The active view
supplies the tab and Settings section when it hands over, and Chat focuses the destination composer.
A click on Open as window or Back to the dock leaves the keyboard where it was: on Windows a press
focuses the button it lands on unless a `focusable(false)` view holds it, so the button sits in one,
and letters typed as the box moves hosts reach the box, not the button. Tab still stops on it.
The incoming host restores the shared reading place in its own native list viewport. The admitted
host takes a stamp that decides only which host is admitted; which box writes the words is
custody's, so an older editor can't overwrite them after a handover.

Open as window asks `presence::wanted::Surfaces` for a window generation. The native owner
reports `Shown` and shows the contents once the new window is visible; the reducer then hides the
old panel. The pop-out takes the keyboard only once admitted. It activates the app only while it is
the host: it is declared non-activating, a parked window comes back with `show`, and `admit` makes
it activating and focuses it as a new or reused window becomes the host, before it reports `Shown`,
while the dock is still in front; a hide makes it non-activating again. Until then keys stay with
the dock's box, which still writes the draft and hands it over with them. A restore the OS or the
shortcut makes asks for no focus; a tray or peek reopen of a window that is still the host, shown
or minimized, focuses it at once, since its box still writes. On Windows a tray pick opens it in
front: the menu's owner keeps the foreground the tray's click gave it until the window takes it,
or for at most its own five seconds. The pump returns it at once if there is no window ask; the
Popout returns it at dispatch if it refuses that menu's ask without opening or showing a window. A
pick whose window is never admitted hides at its deadline without returning it, so the owner's
five seconds end it (a shortcut). Later window reports do not return a menu handoff. Focus still never gates
`Shown`: Windows can refuse it, for example with an elevated app in front, and the requested tab's
field focus then waits for the first real focus. A tray open that reuses a shown window selects its
tab at once. On a previously parked host, matching focus proof lands the field; a matching
visible-only sample lets a later focused State land it instead. Before the sample, State can still
report minimize and restore but cannot spend or cancel the field request. After proof, a later
minimize cancels a field still waiting for focus. Missing or late proof at five seconds drops only
the field request. Navigation in the admitted header supersedes a pending field request even if
the user returns to the same tab.
Back to the dock asks for a panel on the current tab and keeps the window until
the panel reports `Activated`. A refused panel leaves the window open. Close hides the pop-out
without quitting; close confirms the native window is hidden, not just minimized. Minimize leaves
the dock at rest, and the shortcut, peek or tray open restores the existing window on the requested
tab. A shortcut restore rechecks the paired session and binding at the native focus boundary.
Only confirmed native focus grants its tab request; a refusal leaves later manual focus alone.
An OS restore keeps its current tab and shows its contents even without foreground focus.

The pop-out (`popout.rs`) owns the shared lifetime. `platform::Panels::popout_hidden` confirms
a hide, and `popout_restore` confirms a shortcut restore that is shown and in front. On Windows
both read the window that `WINDOW_MARKER` binds. On the Mac the hide readback excludes the host,
dock and typing panel, then weakly pins the exact window in the marker when neither visible nor
minimized. The Mac makes the app active and the window key in turns of its own, so its shortcut
restore asks once, then reads the window until it is out of the Dock with the keyboard or `ANSWER` is
up. Where no backend runs, both answer `false`. A restore that's never confirmed grants no tab.

A withdrawal reserves the pop-out slot for its generation. Repeats for that generation do nothing,
and a different opening is refused under its own generation, without clearing the old withdrawal.
A confirmed hide parks the same window and mounted content for reuse by a fresh generation.
Reusing it sends a read-only command to its mounted marker after `Show`; `Focus` follows admission. Both native bindings
check the marker's exact parent and send a serial-matched reply on the same event queue as window
reports. A visible, non-minimized reply admits that opening once, even if `WindowState` stayed
equal; neither a cached state nor an earlier report (including one delivered late) can admit it.
Visibility doesn't imply foreground or a key window. A separately observed focus can land the
selected field; a repeat while opening replaces the sample, not the deadline. A read of a still
hidden host permits one delayed recheck without another Focus. A minimized host, missing proof at
five seconds, or a reply at or after the deadline takes the existing withdrawal path. Quit or
removal disqualifies outstanding replies. This is a visibility sample, not proof of paint,
activation, or settled AppKit presentation.

If the hide is unconfirmed, the app requests Core close and ends the logical intent separately,
keeping the withdrawal hold. Core removal is not native teardown: the slot stays reserved until
app teardown, with no automatic replacement. Pending, parked, hiding and retiring windows
aren't offered by `Popout::switchable` for the Mac's switcher, Dock or Reopen.

The normal opaque window starts with a 920 × 720-point content area and a 520 × 480-point
minimum. Under 720 points (`shell-core::tasks::wide`) it uses the panel's margins, 136-point Settings
sidebar and the panel's Tasks; the wide layout uses 28-point Chat margins, a 190-point sidebar and
Tasks in columns (see Tasks in a wide window). NativeShell remembers the placement
under `popout`, keeps a reachable title strip in place and otherwise centers it on the primary
work area.

Settings holds text up to 225% at every width of the dock and the window. Above 100%, the
section list's scroll is as wide as its longest name, so a name never breaks inside a word; a
row's control goes under its label once the label would get less than 160 points
(`ui::setting`); a button's label wraps where the button would be wider
than its place (`ui::button::growing`); the pictured choices take another line; and the model
picker's rows grow, its two lists each scrolling. At 100% only two of these rules can show: a
pictured choice is never narrower than its label, so the choices take another line in the
narrowest panel, and the picker keeps inside the window, as it does at every size.
`panel/large_text_tests.rs` mounts every section and the open picker at each size, 100% included,
and both of Privacy's questions at 125, 175 and 225%, and fails on text or a control that is
shortened, overlaps, or is cut by anything around it.

Every button in words grows with its text, in one place (`height` in `ui/button.rs`): it is never
shorter than its label's line, and in a window at least 14 body lines tall it has 4 points of room
around that line. So a compact button is 28 points tall up to 125% text, then 32 at 150% and 46 at
225%. In a shorter window (under 420 points at 150%, 630 at 225%) it is 28 and 42, and the words
between the buttons get the room. What keeps room for one, such as Latest's slot, Copy's row and the place for Dismiss one…,
reads `compact_height` and grows with it. An icon button stays 28 points square.

Built-in line glyphs paint on `ui::glyph`'s canvases. The compact header icons and the
18-point show/hide glyph inside the Anthropic key's 34-point toggle stroke path data, not
SVG images: both native builds leave the SVG image decoder off. Settings and Welcome share
the same toggle. Its input, accessible label and interaction are independent of the glyph.

Beside a button, words follow one rule at every text size. A sentence is never cut: it wraps, and
its buttons go under it when they leave it less than a few words' room (`ui::text::before_buttons`;
in a chat row, when the sentence and its button don't fit on one line). A name is cut with "…" and
keeps its whole self for a screen reader, and its buttons keep their size: Next and the message
box's model chip take one line (`ui::button::cut_to_fit`), an open task's name two. The talk keys in
an empty box are cut too, once they would leave the chip less than its smallest width (`CHIP_MIN`).

**After a relaunch.** A window left open comes back where the system brings an app's windows
back, and there's no Kumochi setting for it. The pump keeps whether the window is open
(`Next::KeepWindow`, from `Surfaces::window` after each step: shown or minimized counts, asked
doesn't), and the root writes it to NativeShell's storage beside the placement, under
`kumochi/window-open`. The press of the window's close clears it (`WindowEvent::Close`), before
the hide is proved, so a quit right behind it can't keep it; so does Back to the dock. A quit
takes the surfaces without a step, so its close leaves it set. While an erase is asked or owed
nothing is kept or read: NativeShell's storage loads its whole map on first use and writes it all
back, so it would put back what the erase swept. Where the system never brings windows back
(`Panels::POPOUT_CAN_REOPEN`: false on Windows, its default for an app that registers no restart,
and on the dormant platforms), the record is neither kept nor read (`Reopen::Never`).

At the next start one owner, `Shell::reopen_window`, checked after every native event and every
settings view, decides. Once this start's profile is open (`Shell::profile_open`: its link is up,
which on the Mac means it took the instance lock at the brain's READY, an ordinary settings view
came, and no erase is under way) and no quit is, it asks the root once (`Next::ReadKeptWindow`).
No window opens before then, whoever asks (the tray, the panel's handoff, the reopen):
`Shell::held` refuses `Event::OpenWindow` and `Event::OpenSettings` until the profile is open,
since an opening window loads the profile's placement from NativeShell's storage, so a launch
refused the instance never touches it. The record's own owner, `Peek::keep`, also keeps nothing
before the read, so this run's state never reads as the last run's. The root spends the record
and, on the blocking pool, asks `Panels::popout_reopens`. The Mac reads System Settings' "Close
windows when quitting an application" (`NSQuitAlwaysKeepsWindows`, the toggle's inverse): the
toggle on, the default, says no; off says yes. A relaunch by "Reopen windows when logging back in" follows the same setting for
now (a `shortcut:` in `platform/macos.rs`). A yes comes back as `NativeEvent::ReopenWindow`, and
the window opens on Chat, once, as a tray pick of Open as window would, when the dock's placement
is confirmed (its receipt; the Mac sends the geometry first) and Welcome is done. A window action
or a panel the user opens before then, or a quit, ends it; one taken before the read still spends
the record. The normal frame retains native minimize, maximize and close; the empty header
space drags it too. The window is opaque whatever the Backdrop setting, which is the dock's.
Its header draws its own Kumo (`kumo::view::header_face`, through `surface_view::Mount::kumo`):
the peek's facts, shaded at a header's pace (`Focus::Ambient`: Balanced's calm pace of every second
refresh or fewer, near 30 frames a second, every refresh under Uncapped, as frame-rate.md says, and no blink at rest, so a
settled header wakes nothing), and plain where shaders don't draw.

### Chat

Both hosts render one transcript projection from `Threads::bounded_pair()` and the bounded
answer prefix from `Runs`, which also takes the reply's mood hints (`ReplyMood`) and credits them
like its text. Each admission to the Chat tab starts its own visit, identified by
the panel opening or window generation and a fresh token. The pump accepts history actions
only from the current confirmed host and visit, and credits replies to their own session.
Outbox contention defers admission without reserving a request. A hidden or replaced host
retires its visit and stops exposing transcript rows to accessibility. The replacement uses
the same history without reloading. Losing the pair or entering profile maintenance retires
private text even while hidden. A failed page offers a retry, not a resend of the message.

The native virtual list renders only mounted rows. Stored text stays with its event,
streamed text with its run. For day separators and Today/Yesterday, the host supplies
the local date of the UTC instant. Windows uses its configured dynamic time zone and
`SystemTimeToTzSpecificLocalTimeEx` so past events use the rules for their date, not
today's DST rules. If conversion fails or the instant is outside the supported range
(Win32 `SYSTEMTIME` starts in 1601), the shared calendar uses the UTC day.
Today's date comes from the same conversion on the engine's clock. A list re-reads it
when it mounts and on each quarter hour, where every zone's midnight falls, so the labels turn
over at midnight. Timers don't count sleep, so after resume or a clock or zone change a label
can lag by up to a quarter hour.
Local day keys and the live-to-stored handoff keep row identity stable. Each stored row
keeps its original list key while it stays in this conversation's loaded window. Otherwise
finishing another answer discards the older row's measured height and can shrink the list
past the passage being read. The view publishes streamed text and its caret together on the
next display frame. Arrow keys move the message cursor without adding a Tab stop per row.

Every settled message, yours or Kumo's, has a Copy link under it; the answer still writing has
none. Its row fades in under the pointer, with the message cursor or the focus, and fades out
otherwise without giving up its height, so nothing under it moves; faded, it takes no pointer, so
a tap under a message copies nothing. Of these links only the cursor's Copy is a
Tab stop. A Copy code inside an earlier message can come first in Tab order.
The message link copies the words as stored (an answer's Markdown,
not its drawing) through Copy code's write and outcome. For 1.4 s the same button shows a muted,
non-underlined Copied caption with a green tick when the clipboard took the words, or Couldn't
copy when it didn't. The caption doesn't replace the focus or press target. The Copy action's
name says whose message it copies ("Copy your message", "Copy Kumo’s message"), so Tab doesn't
read a long answer again. A failed message's fill dims to half, and its words keep their contrast. Its
recorded `HistoryFailureCause` adds Kumo's sentence under the delivery line, with one move where
one mends it here: Sign in again (ChatGPT, Claude Code), Open Connections (a refused Anthropic
key or a Claude Code sign-in problem) or Pick another model (an unsupported or invalid request,
or a model that needs data retention the key has off).
The first two open Settings › Connections through the header's navigation; the last opens the
box's own picker, as the plan card's does, in Kumo's chat and in a task. What's wrong with the model
on this computer is said in its error's own words with no move, such as "The model server on this
computer isn't answering. Start it, then try again.", since Try again is on the line above.
A provider that couldn't be reached is named with no move either ("I couldn't reach ChatGPT."), under
Not sent and Try again.
Spending, billing and permission refusals point to the Claude Console rather than a key
replacement. A plan used up says so, and its moves are on the card below; a refusal (`Refused`), a message
stopped (`Stopped`) or replaced by a newer one (`Replaced`) before it was sent and no recorded cause
add nothing: the delivery line says Not sent, or Not delivered when the provider refused it. When Claude
Code failed the turn before any answer began, the row adds the live `RunState`'s reason in its error's
own words, with Open Connections when that error carries `OpenSettings` (`Mine::reason`). The pump keeps
it by run and conversation until the connection ends, or Claude Code's state becomes signed out (which
keeps a signed-out reason) or ready, since old advice to disconnect would then remove a working sign-in.
History never saves it, so after a restart only the delivery line is left. `claude_code_state` tells these errors by their catalog id, so a new one needs
only its `error-claude-code-` line. Not sent and Not delivered go, with their cause, once
a later turn may have carried the message ([store.md](store.md)). The cause never offers a resend. A message whose screenshot left
the machine (`Mine::screen`, a picture the page reads as `Attached` or `Screen`) has a small
monitor mark after its Copy, in a 24-point square that always shows and takes the pointer. Its note, "A screenshot of your screen was sent in
this message. Kumochi keeps no copy.", is its accessible name and its tooltip, which shows while the
pointer rests on it or, on Windows, the keyboard focuses it (macOS tooltips follow only the
pointer) and is hidden from screen readers, since the name already says it; like Copy it's a Tab stop only under the message cursor. A message with an image the user attached
(`Image`) has a picture mark there instead, built the same way, whose note is "What you attached to
this message may have been sent. Kumochi does not save images in chat history." The shell never
decodes that image, so the row doesn't show it. A turn whose picture wasn't included or was withdrawn
has the reason there instead, in `Text::held_screen`'s words as plain text, on every such message. One
whose picture never went (`Unsent`) or wasn't sent yet when history was read has neither; a later
read adds the mark only if a send may have written the picture.

Your message and every line under it share one column, 85% of the list wide. It has that width whatever
is in it, not just a largest width: the lines wrap to it, and a row measured before its lines wrap comes
out too short, so the next one is drawn over them.

The thread's newest message, when its page says it failed in a way that allows it, offers a
repeat on its delivery line: Try again for one that was never sent, whatever its hold held (a
repeat carries no picture, and one whose hold reads `Unsent` is labelled Try again without
images), and Ask again for one that may have been read (a broken-off answer, an unproven
delivery, or no recorded delivery), labelled Ask again without images when it reads `Image`.
`RepeatHow::offered` always allows Try again for Not sent. Otherwise it withholds both for
provider failures that need a change first. Not delivered
offers Try again for temporary refusals and ones with no cause to name (`Refused`), labelled Try
again without images when it reads `Image`. A message written for the model on this computer that a cloud model would now get
(`Shell::repeat`) sends nothing on the first press: its row shows "You wrote this for the model on
this computer. Press Try again to send it to …", read out politely, and a press under that line sends
it to that model only. If the model has changed since, the line changes and nothing goes. A turn that
fell back wasn't written for that model, so its line starts "I moved this one to the model on this computer."
The button's name is its label and the message's words. A press goes to the pump as
`chat::Input::Repeat`, which asks `Runs` and presses it through custody as a canned press
(`Custody::press_canned`, sent as `Claimed::Repeat`): it waits for its pair's `TextReady`, and
one that would stop another task's run asks the box's question first,
whose Send and stop it sends the repeat and whose Not now spends the press. Both answers carry
the offer they were shown for, and the question's row is keyed by it, so a replaced question is
remade and one queued before it answers nothing. While it goes the
button reads Sending… and can't be pressed, so the press hands the focus to the message box, as
Send's does; a refusal shows its reason beside it, in a polite
live region, and the button can be pressed again; a refusal because the page no longer offers that
repeat shows its reason alone. The store's refusal fails the run, shown as any failure is. The
message itself changes only with its page: once a later turn repeats it, it keeps its stored delivery line, adds "Asked again below"
and offers nothing. The list's row estimate, 82
points, is a one-line message with its Copy row.

Under the list, right above the box, a card says why Kumo can't answer now
(`chat_view/card.rs`). shell-core's `threads::chat::card` decides it once per projection:
- **No model yet** ("I need a model to think with", Open Connections) while nothing connected
  could answer: `Connections::no_engine` (ChatGPT's, Claude Code's and the key's states have all
  arrived and each reads not set up), no catalog lists a model and no model on this computer is saved.
  A saved one counts before its list arrives and while its server is stopped.
  An unknown, checking, failed or connected engine never shows it, so a signed-in user sees no
  flash while catalogs load. It wins over the other card.
- **Plan used up** ("Your ChatGPT plan is used up for now", Manage usage · Pick another model)
  while the page, read at its newest end with no live answer, ends on a turn stored with
  `ChatGptUsageLimit`: a later turn or a model change takes it away, and a reload shows it again.
  It reads only the stored cause. A usage-limit refusal that nothing ties to delivery, such as a
  429 that arrives before the turn's upload finishes, is stored as `Unproven`: the turn reads
  "Something went wrong. Kumo may already have started on this." with the plan's sentence under
  it, offers Ask again, and shows the card, after a reload too.

Open Connections opens Settings › Connections through the same callback as a cause's move. Pick
another model sends `chat::Input::PickModel`, which opens the box's own picker as its chip does,
only while the card or a failed message on the page still offers it. The
press hands the focus to the message box, as a repeat does, so it never stays on a card that's going; the picker's
search field takes it as the picker opens. The picker writes the default, whose model
change the brain notes only in Kumo's conversation, so only Kumo's card offers it
(`CardFacts::picks`) and a task's card has Manage usage alone. Manage usage opens ChatGPT's usage
page in the browser, once until that open answers, and says "Couldn't open the link." if it
couldn't. The link needs a Settings host and no unanswered ChatGPT account request. Its disabled
state and its press both read the current Connections projection, so a press before repaint can't
bypass the wait. This doesn't disable Pick another model, on the card or on a message, which is
disabled only while the box's chip is (`Unsettled` or `ReadOnly`), since its picker can't open then;
the message box takes the focus if the link held it.
Each move is admitted on the list's visit and spends nothing. The card is a polite live region.
`typing::Room` shares a height too short for everything, in this order: the message box at its
smallest with its question and notices, three lines of the conversation with the space Copy keeps
under the newest message, the draft in a short dock, the whole card, then a task's heading. So as the
room below the header shrinks, the empty place kept for Dismiss one… closes, a task's name drops to one
line (its tooltip has the whole name), the heading scrolls away above the conversation, and last the
card leaves the view. It is never cut to part of itself, which hid its button (`Room::under` counts
its measured height): it scrolls with the same mounted editor in one viewport, which rests with none
of the card in view; the wheel and Tab bring all of its button. While it waits there, a draft still
grows the box, out of the room past those three lines and the heading (`Room::draft_max`), so the
page gives up what the draft takes (`Room::page_min`) and none of it shows the card. A host under 600
points tall times the text size (`short_for_text`), the dock's height where its display has the room, is
short, with half a point to spare since the dock's height is rounded to whole pixels: there a draft
takes the heading's room, then the card's. The card then leaves whole and stays out until the draft is
sent or cleared, or the host is tall again, so it doesn't come and go as someone types; the wheel and
Shift+Tab still bring it. While one of its buttons has the focus, that button stays in view as the
room changes, and the card may leave once the focus moves on. A taller host keeps both beside a draft. Only a mounted card counts (`Room::follow_card`): New task's page has none. The message under a failed Manage usage
is revealed, since it makes the card taller and can leave it no room.
The heading and the conversation share the page's viewport, and the box and its rows the footer's, so
scrolling one never moves the other. Both rest at their end, where the newest words and the box
are, until the reader scrolls. A question or notice over the box is never shortened: where it and the
smallest box don't fit together, the footer rests at its start instead, and typing brings the box
back until something new is said (`FooterScroll::notice`). With “Delivery unknown; check history.”
after reconnecting, the editor scrolls under the notice to leave up to three lines of history
until the first edit, but only where those lines would not otherwise fit.
A notice taller than the footer scrolls. A move to another address
starts at the end again. Pressing the Tasks tab with a task open brings its heading back. A dock under about 400 points tall can't
always give three lines: the box stays whole and the conversation takes what it leaves. The room
below the header decides which viewport can scroll, and in a short dock the draft does too. Focusing the
editor returns the footer to the box, or to the notice that rests over it. The footer also reveals an already focused editor when the dock
admits it or the shared scroll range changes, including when the recovery card returns after the
editor took focus. Scrolling away to read does not move focus or snap back; editing again reveals
the same box. The header and virtual history stay outside the footer, and the editor's top
focus-ring clearance is inside the composer's scroll clip in either layout. A local-draft reminder
takes priority over automatically revealing the editor: its start comes into view on arrival
and when the footers switch between shared and separate scrolling. The editor can sit partly out
of view while that warning is up. In a shared footer the reminder is a reading stop, with arrow
keys to scroll through wrapped copy. Send and a fresh Enter on the same editor still answer it,
but held Enter does not.
The Latest slot still keeps its height while its control comes and goes, except where the footer
is shared: there the slot lies over the list's end and takes no height, so Latest coming or going
moves nothing. The list's end is blank under it: a settled message keeps Copy's height there, and
under anything else, such as words still being written or a slow turn's line, the list adds as much
itself. Further up, the rows end above Latest while it shows, and a strip under it takes the pointer,
so nothing it hides can be pressed or hovered. The strip is Latest's height with its margins, which three lines are kept
beside. The list's top fade is off at that least height, so all three show at full strength. The
strip isn't inside the list, so a wheel over it scrolls the page with the heading. It is also the
list's `scrollbar_inset`, which the thumb and a control that Tab reaches keep clear of. A list too
short for three lines keeps its words under Latest, and in one shorter than Latest with its margins,
as beside a task in the shortest dock at 225% text, Latest stays inside the list. What stands over the box, such as a reminder or a
kept message, is counted before the split, so the card gives way to it before the conversation does.

shortcut: a local-only setup can show No model yet for a moment at start, until the local
catalog arrives, since local chat has no Connections state; add one if it's seen.

A spoken reply's text shows as its speech reaches it (`runs::pacing`). The
live run's `Pacing` starts unpaced; `ReplySpeech { spoken: true }` before its first text makes
it paced, and from then `Shown::part` shows text up to the end of the furthest segment playback
has started or finished. The first time speech doesn't lead, the run opens for good and shows
everything received: no more segments, `RunEnd`, any stop of its speech (Esc, a hold, the
brain's revoke, a stopped worker), silent playback, a bad hint, 3 s of idle voice with text
hidden, or 32 s with a segment started and nothing finishing. Until the first segment finishes,
the 3 s limit gives the CPU time to start a long first sentence, with or without a missed GPU
opening. After that, a waiting segment gets at most 0.5 s of idle voice. Neither wait applies once
speech is known to be off or unavailable. If the first sentence fails without any audio, the brain
ends pacing immediately, even when the voice can still try a later sentence.
The output owner's changes wake the pump with a `Tick`; every settle reads the session's frontier and the run's one deadline, and asks to be woken at it. A run with no
`ReplySpeech` streams as before. The regular Windows and macOS NativeShell builds pace queued
spoken replies when Talk back and playback are available; they do not need step-by-step drawing
narration. While speech paces a reply, the live row starts with just its speaker's name instead
of adding each audible reveal. The stored parts before work rows use the same rule. A segment
that completes with no audio presented had no sound, so the voice
will never say it: its own delivered text joins the name then, and stays there when later
segments play or an ordinary gap passes. A segment with any presented audio adds nothing, and a
bits-only frontier update still refreshes the name even when the revealed text does not move.
Each stored part observes its own shown text, cut and clipped unspoken ranges together. Later
speech that leaves those inputs alone neither reparses the part nor rebuilds its name.
The name is the drawn text, not the Markdown source: a stored rich part maps its unspoken ranges
against the rendered answer's plain text. It keeps the mapped offsets (including misses) beside
that text until the source changes or pacing opens. Ranges that share an edge reuse it. The
written reading wins; only a range it cannot map needs the streaming reading that closes open
syntax. The prefix readers reuse settled Markdown blocks and omit the finished-diagram wrapper,
which writes the same plain text as its code block. A range whose mapping is ambiguous (an
image's alt text, a table) is left out rather than read as source.

The first name read still fills the cache synchronously. On optimized Linux cloud probes with
the full plain text already cached, `RichPart::name` first mapped all 31 silent lines of a
32,760-byte reply in 58.85 ms (median), down from 879 ms on the old path. The first read of all
three lines of a 4 KiB reply took 3.17 ms. These one-time costs exceed the original 8 ms and
2 ms goals and are accepted as such. Adding the last line to already-mapped ranges took
2.49 ms and 1.41 ms respectively; rereading the same ranges took 14.6 µs and 4.7 µs. These
are stored-name timings, not native UI Automation or live announcement timings.

For a silent drawing line added without a segment, the brain names the exact byte range with
`ReplyUnsegmented`. Shell-core merges it
with the skipped-segment ranges once it is visible, then clips to the retained part and rounds
both edges inward to UTF-8 boundaries. No hint means no guessed range, and a hint cannot advance
reveal. Once the run ends or pacing opens (a mute, a stop or a fail-open), the name follows
the whole text again.

A turn's work shows in an activity row (`chat_view/work.rs`, projected in
[chat-rows.md](chat-rows.md#a-turns-work)): NativeShell's `collapsible` under a `button` whose
expanded state screen readers hear. Enter and Space toggle it. Tab reaches it; the arrow keys'
message cursor moves between messages only. It has no title (the owner's
call): while a call runs it names it ("Drawing"), and otherwise it counts what happened ("2 tool
calls · 1 ended in an error · 1 note"). Open, it lists notes as selectable text and calls with
their outcome, in order; arguments, results and error text never reach the shell. Drawing
steps are said once, in the line, so a row of steps alone is a plain line, not a button. The
reader's open and closed rows are kept per key until the reading life ends. The chat takes
`Work` frames from the pump like reply text; a note fragment republishes the open live row
without reprojecting the list. A stored row reads its entries when it opens and again only when
the page changes.

A native reader movement names the committed visit, viewport and row mapping. Chat opts into
`reader_focus`: when revealing a focused control moves the list, the same reader samples as a
wheel move keep the passage in view. Focusing a visible control does nothing. Tasks leaves this
off so a focus reveal cannot turn a page. A layout clamp
or restore acknowledgment is not a choice to follow. Ambiguous movement detaches and retains
the last measured message or end across host changes until it can be measured. A new text size changes
every row's height, so the message being read is placed again by its fraction, and stays in view. The
panel's new width can come in a later layout, and that message then follows it by the same fraction.
A place in a row that isn't a message is kept in `known_end`, also while the list has no height. A day's or
loading line is kept by the first other row under it. Any other row, such as an opened activity row,
is kept by itself, since its height changes when it opens or rewraps. When an older page adds work
to the top of that activity row, either place moves to the row under it. While following,
the list stays within one point of the newest end. Page Up and Page Down request adjacent pages;
End goes to Latest, retiring any older in-flight request. A tall row keeps its relative depth
when it rewraps. A message shorter than the list keeps its depth in points at a new width, or its
relative depth when it unwraps and would end above that. Latest has a slot of its own below the list that keeps its height while Latest
comes and goes, so it covers no row, and following is a bound list setting (`follow_end_while`).
Arriving at the end or leaving it then changes neither the list's height, which would move the
extent under the scrollbar's thumb, nor the scope that owns its pending measurements (OSC-1735).
Once the newest end is established for a visit and viewport size, a row arrival or live-to-stored
handoff follows it with the list's anchoring adjustment, not another scroll-to-end command. This
keeps a held thumb alive. A fresh visit, a viewport resize, and explicit Latest still restore
the end when needed (OSC-1747). A send accepted for this conversation takes it to Latest too:
the pump returns history to its newest page, keeping a first read already underway. The list
starts a new reader visit even if the rows haven't changed yet, so a prior focus movement can't
detach it. Typed, pictured and repeated messages count when queued, speech when the released
hold gets its run. Background turns and incoming text have no such effect.
The anchor reconciles to the measured end even if a row is shorter than estimated or the bounded
history drops an old row as a new one arrives. A native overscroll remains under the platform's control.

#### Answers as rich text

A settled answer (`chat_view/answer.rs`) is drawn by NativeShell's `TextView` over the stored
Markdown, which stays the source. Both Chat hosts use `chat_view/writing.rs` while it grows.
The row reads only `Shown::part`, after speech pacing, never the unrevealed reply. The scan
keeps offsets into that append-only part. A blank line, heading, list marker or fenced block
can end the preceding paragraph. Blank lines and shorter runs inside a fence don't close it.
At a boundary, only the newly completed byte range goes to a new `TextView`. The row
keeps earlier ranges mounted by their starts: appending to a single Markdown view would
read its last paragraph again and could change earlier links when a definition arrived.
The views share the settled styles, safe link and image handlers, Copy code and one status
note. Copy has its own row above the horizontally scrolling code, including when a picture
falls back to code. Cross-range references, previews and the
finished-diagram pass wait for settle.

Plain prose uses `append_text` with the caret. Inline marks switch the open range to
`TextView` with streaming repair. Check the length before looking for marks. Above
2,048 UTF-8 source bytes the open block goes back to plain text until it closes.
Showing link addresses again can push a paused line down several lines; closing the
paragraph moves it back up. A selection keeps the formatted words in place and adds
the excess as plain text. After the limit, the next paragraph or sibling starts a
separate append cursor in the same selection area and takes the one writing caret.
The open block draws link labels and addresses as styled words, with no press, menu,
Tab stop or preview. Only closing the block gives them actions. The repair never changes
the source. A heading takes the pin's type and top margin, including across ranges.
An unfinished fence appends the code in mono, holding the opening line and any
possible closer. A bullet replaces its typed
marker once the space arrives. A sibling starts when its marker has the same delimiter
and starts before the previous item's content column. The previous step formats, including
its nested items, paragraphs and fences. The gap goes between steps, not wrapped lines.
Across a split, retain the list's loose spacing and the displayed number, not necessarily
the number typed in the Markdown. Apply that number after parsing so a wider number never
changes the indentation needed by a child.
If a list turns loose later, earlier steps keep their original spacing until the answer finishes.
The open item starts with one `TextView` and the same ten-point indent as the plain
item so a later bold word doesn't replace its selectable paragraph. Only siblings
take the running number. Unmarked lines skip the Markdown parser.
The limit counts the whole step, including nested items, paragraphs and fences.
Above it, the append cursor keeps the bullet or running number. The next step
starts with a fresh limit.
Recognize a table by its delimiter row, including after prose. Keep the open block
literal until it ends. Selecting holds the split and the formatting
already drawn, not arriving words. Clearing the selection catches up with the source.
Both open renderers hide their changing words from screen readers and report focus
to the row. The row exposes one answer name on the 500 ms clock, not another per word.
Retirement still clears it immediately.

The live scan recognizes top-level markers, not every Markdown container. Indented markers
and setext headings can stay plain until the block closes. An HTML container such as `<pre>`
can span a split at a blank line, so marks inside it may format while writing. Reference
links and footnotes defined in another range may stay literal. Stop and completion hand the
original source to the usual reader with the same row key for the final interpretation.

The selectable view keeps the answer part's identity across that change and its move to
stored history. The Markdown component owns new text nodes, so the pin's usual rule
(a selection ends with either endpoint node) would lose the highlight. For this view only,
both desktops give `SelectionModel::reconcile` every text between the ends, even an empty
cell or a paragraph touched only at its edge. It follows surviving nodes by key, comparing
replacement text from the start of each node through the last selected UTF-16 offset.
The model keeps each end before the writing caret's noncopying attachment, so the first
appended character cannot enter the selection. It allows the caret and final line breaks
to disappear, but never searches for matching words.
If a picture replaces selected code, the range stops on the anchor side; if the anchor went away, so does the
selection. A drag, Shift+arrows and Copy all use that same range.
Both desktops pass selection keys to `SelectionModel::extend` and reveal the caret in its
text view, including inside a sideways scroller. Windows maps Shift+Home/End to line edges
and Ctrl+Shift+Home/End to document edges. Both desktops leave selection keys for the
visible page when the answer is hidden. The Mac keeps its AppKit bindings and the selection
itself, but doesn't offer Copy or take Select All or Escape for a hidden area.

Link preview cards and the live region for Copy and link feedback stay outside the range.
The live region stays mounted and announces changes, but never adds a blank line or its
status to a selection. On Windows,
once a mouse move selects text, the area holds the drag instead of the text it started on.
Removing the area still cancels the gesture. The Windows `test-support` hook lets Chat's
picture tests apply real mount batches and mouse moves to a windowless surface: the model
alone cannot tell whether a pointer move reaches it or which texts the platform includes.

For a headless comparison, run `cargo test -p kumochi-shell-nsh --locked --profile bundle
writing_frame_cost -- --ignored --nocapture --test-threads=1` on Windows. The optimized
Dev profile keeps the assertions required by the Windows test hooks. For a closer release
comparison replace `--profile bundle` with `--release` and these three Cargo arguments:

```text
--config profile.release.package.nsh-engine.debug-assertions=true
--config profile.release.package.nsh-platform-windows.debug-assertions=true
--config profile.release.package.kumochi-protocol.debug-assertions=true
```

Use `--release` alone in place of `--profile bundle` on macOS. This times the
answer in a 520 × 600 core, from synthetic delivery through publication and commit, not the
GPU or screen reader. Compare the retained plain and split paths at the same scale, including
growth after mouse-up with words still selected. Without a block boundary, one long
unbroken paragraph still lays out its entire selected text on each update. Include
the 16–32 KiB growth case, after 24 warm frames over 120 changes (p95 target 0.37 ms).
For list comparisons use the same test file on both revisions. Compare `loose steps live`
(12 items with four fences) and `tight steps live` (40 short items) between builds, not
against the raw append control. Ordinary changed frames have a 256-allocation budget.
Report mounting completed blocks
separately: the dense case finishes one or two rich paragraphs on every measured frame.
It exceeded both targets on Windows; that tradeoff was accepted, not a pass.
It reports peak allocation requests on the test thread, marker-removal height changes and
first display separately. The whole-paragraph comparison uses the finished reader as a
cost estimate, not a shipped threshold or a measurement of styled append.

Plain paragraphs keep the body's 14/20 type and a blank line's spacing (inline code
gets a shorter leading, so its monospace face can't make its line taller), and the
pin's `preserve_line_breaks` option keeps single line breaks (standard Markdown joins them with
spaces), so the switch only adds what formatting adds. A row reads its Markdown once
(`answer::read`), when its body changes. The view draws a copy of that document (the pin's
`document` prop takes it by value) and the row's accessible name is its plain text, without the
Markdown's marks, so a long answer isn't parsed a second time on the UI thread for its name
(OSC-1434). Each list cell is drawn from a memo of its own row's inputs, so a publish that
leaves a row alone doesn't rebuild its text view.

The workspace uses the vendored `markdown` 1.0.0 reader for NativeShell and brain
task snippets. Its `patch.diff` keeps adjacent list items separate after an unclosed fence,
and uses the moved opening event when a stray Setext underline becomes part of another heading.
Both fixes keep the parsed text instead of dropping it or changing the saved answer. It also opens
at most 32 quotes and list items in one another and reads the marks past them as text: Chat draws no
deeper, and the reader's time grows with the square of the depth. A footnote it doesn't open is text
too, not a link definition, which would hide its words. Remove the pin when a release contains both
fixes and a nesting limit, and the answer regressions pass against it.

```mermaid
flowchart LR
  md[stored Markdown] --> read[answer::read: one parse] --> tv[TextView]
  read -->|plain_text| name[accessible name]
  tv -->|raw HTML| lit[shown as its text]
  tv -->|picture| hook[render_image: a line of text]
  tv -->|link or picture press| opener{Kumochi's opener}
  opener -->|https, http, mailto| core[core openUrl grant: same three schemes]
  opener -->|anything else| note[note: only web and email links]
  tv -->|Copy code| clip[set_clipboard_text] --> result[Copied / Couldn't copy]
```

Untrusted Markdown makes no request of its own: HTML and math are off, the image hook returns
before the pin creates or sizes an image, and links only report (`TextViewLinks::Report`). The
opener refuses a file, a relative path, a share, a protocol-relative address and every other
scheme, and anything the core's `check_url` refuses; the root's `openUrl` grant holds the same
`LINK_SCHEMES`, so the core refuses the rest too. Pressing a picture opens its address the same way.
An in-document anchor opens nothing yet. An `svg` or `mermaid` fence the answer closed (or an `xml`
one that starts with `<svg`) sits in a `diagram` node (`answer/diagram.rs`), and shows as its
code block while `DIAGRAM_PICTURES` is off (see [Diagram pictures](#diagram-pictures)). An answer that ended inside such a fence gets no node, even when what arrived reads as a
whole diagram. Code blocks carry Kumochi's own Copy code, which says
what the clipboard did instead of the pin's unconditional tick; the shell grants the clipboard.
Code is plain monospace: the pin's `highlight` feature stays off (OSC-940's C4b decides it).
A settled answer spans the list. Its paragraphs and headings keep the reading width, 85% of the
block they are in, so prose inside a list or a quote is narrowed once rather than once per
level. In the docked panel they also stop at 640 points at 100% text, about 80 characters, and that
grows with the text (`answer::reading_width`): Medium's panel doesn't reach it and Large's does. A
window has no such stop. Code blocks may use the whole width and only then scroll sideways.
Tables fit their contents, with 16 points between columns and none after the last, and wrap at the
chat's edge unless even one em per column won't fit, when they scroll sideways without taking the
vertical wheel from Chat.
Code in a line sits on the lavender `code` chip with four points of room on each side and a four-point radius.
In both the formatted prefix and the finished answer, that room stays with the chip.
`nsh-core` finds the Unicode line breaks without the padding, keeping real inline views.
Only an outer edge at one of those breaks may wrap: after a space, a slash or a hyphen,
for example, or next to Chinese text, but not before a full stop. DirectWrite gives the
placeholders break conditions. CoreText uses unpaired punctuation or a nonbreaking
hyphen only in its layout string, so a spacer cannot pair with a real bracket. The delegate
supplies the width. Neither changes the text readers select or copy.
On the solid ground it stands 1.83:1 off Dusk's and 1.44:1 off Day's, and at least 1.38:1 on a
blurred one over any desktop; its words read at 4.5:1 or better on every one. A table draws only hairlines under its rows,
with no outer frame, column rules or tinted header, at the body's 20-point pitch, its first column
on the text's edge. The list's top inset is 20 points. A `maskImage` on the list's box fades rows
out over that inset, transparent at the top edge and opaque from where the first row rests, so a
row scrolled under the header fades instead of being cut and the fade covers no row at rest. It
stays on rather than following the scroll, so text renders the same before and after the first
scroll. Chat and the Tasks detail share it. A tint over the rows would stack on the glass.
A note under the answer says Copied, Couldn't copy, Couldn't open the link or why a link stayed
shut, for three seconds. Its text stays mounted in a polite live region and only changes, since
the Windows backend announces a changed text, not a new one. Pictures and Copy code are their own
elements. A link inside the text is a span. Both desktops stop Tab at pressable spans in text
order (`AttributedText::focus_links`). A linked picture has its own named stop, not another
on its placeholder. Both text engines skip spans with no laid-out characters after truncation.
Tab scrolls a link into view and gives the span `focus:`, `Focus` and `Blur`. If scrolling then
hides every stretch of the link, Return (or on Windows, Menu or Shift+F10) only brings it back
(`input::link_ready`). Any part in sight is enough to act. The visible area excludes bars like
Latest, using the same insets as reveal (`scroll::clear_of_bars`). Return uses the same opener
and scheme check as a click. Space scrolls the page on a text link, but works like Return on a
linked picture. A screen reader's own press doesn't need a reveal.
In UI Automation each link is a Hyperlink element under the text's element, named by its
words; on macOS each is a link element that reports and takes the focus. There AppKit gives the
focus to views only, so the text's view holds it and remembers which link it is on. A text with such
links must then be a view, not just a layer in its parent's, and its sibling texts under the same
parent become views with it. `cargo test -p nsh-platform-macos --test link_focus` checks it in a
window that never shows. The answer's `TextViewClasses` link class fills a focused link with
`info`. Inline code follows its link's focus group so its own tint can't cover that fill.
A modal that closes gives the focus back to the link it took it from. A batch that removes
the focused link, or makes it or a focused view no stop, clears that focus and reports its
`Blur` in the same batch, before anything reads the focus.

#### Diagram pictures

While `DIAGRAM_PICTURES` is on, a settled answer's first two finished diagrams, SVG and Mermaid
alike, can show as pictures on Windows and [Mac](processes.md#the-mac-picture-helper).
If the worker is missing or refused, the diagram stays code. They count as written, across all the
rows work splits an answer into and with the refused ones, whichever row mounts first. A row counts
nothing while its answer's first rows may not be loaded, and a diagram in a footnote stays code.

```mermaid
flowchart LR
  node[diagram node] --> card[answer/picture.rs: the card]
  card -->|on screen, at this size| kept[Conversation's Pictures]
  kept -->|one at a time| thread[a thread: a chart as SVG, svg_check, then the drawing worker]
  thread -->|pixels and title| kept
  thread -->|refused| code[stays code until the conversation closes]
  kept --> plate[picture on a plate, Show code under it]
```

- **Nothing starts early.** A card shows its code block and asks for a picture only when its box
  overlaps the list on an active host. It looks 150 ms after the list moves, its contents or width
  change or a drawing ends, not at each step of a scroll. Nothing is queued, so a card that was
  hidden or scrolled away meanwhile starts nothing.
- **The size** is the card's width less the plate's room and at most 560 points tall, in the
  display's pixels, never over the SVG's own size. After a resize the last picture stays, scaled,
  until the new one lands.
- **Expand** shows beside Show code under every picture, and a press on the picture does the same. It
  opens the picture over the dimmed chat (`chat_view/lightbox.rs`), in the panel or window it was
  pressed in. The host disables its own content meanwhile and hides it from screen readers
  (`Conversation::covered`), so Tab and a screen reader stay in the picture. The picture is drawn
  once more, in a box twice as wide and tall as the message's and still never over the SVG's own size.
  Where it is larger than the room it scrolls both ways, and Tab stops at each way it scrolls. Until
  that one lands, or if it can't be drawn, the view shows the message's picture, and nothing else is
  given up on. The message keeps its own picture, so the chat doesn't move.
- **It closes** on Close, Esc or a press beside the picture, and with the visit it was opened in, which
  ends as the panel hides or a message is sent. `Chat::expanded` tells the pump one is open:
  Esc's press closes it before it stops Kumo or clears a drawing, though after a pending hold.
  Once its visit has ended or a message was sent, Esc passes it by, though the view may still show it.
- **One at a time.** A visit has room for one picture or one expanded video. Two fingers can press two
  Expand buttons before either shows, so the press itself takes the room (`Pictures::open`,
  `Pictures::video_opens`) and the second does nothing.
- **The focus goes back** to Expand, or to the message box after a press on the picture
  (`List::hand_back`). The system scrolls the chat to what takes the focus, so where the whole of
  Expand isn't in view, as when the chat moved on under the picture, the message box takes it and the
  chat stays where it is. It isn't a dialog, since the system gives a dialog's focus back whatever is
  in view. The system still scrolls Expand 16 points clear of the list's edge, so the chat can move
  that far when the mouse pressed it nearer.
- **Mermaid** is read and laid out by the scene crate, and `shell-core::mermaid_svg` writes that
  layout as an SVG for the same check and worker. Only its flowcharts draw
  ([scene.md](scene.md#bounded-mermaid-flowcharts)); any other diagram stays code. Group title
  plates and text paint after the chart's strokes, without changing the layout. Labels are
  sized and broken by `WideMeasure`, whose advances are at least Segoe UI's, so the text the worker
  sets fits its box. The layout runs in the shell, on the diagram's thread and outside the worker's
  deadline, so the whole chart, not each group, is held to 48 nodes and 96 links before it starts,
  and leaving the conversation cancels it.
- **`Pictures`** belongs to the conversation, so the panel and the window share it. It keys a picture
  by source, language, size and ink, keeps at most 8 and 32 MiB, counting the largest picture still
  to come, the old size included. Pictures no mounted card shows go first, unseen longest first. The
  list keeps cards mounted past both its edges, so next come the cards at least the list's own height
  off screen, farthest first. A position is a turn old when it is used, and that margin keeps an
  ordinary scroll from reaching such a card in between. A longer jump can, and its picture is then
  drawn again. The card keeps its buttons and an empty plate of the picture's size, so nothing being
  read moves and the focus stays. It is drawn again once seen. If it can't be, for want of
  room too, that card alone reads its code, as if Show code were pressed. If nothing is that far
  away, a card with no picture yet stays code until another goes.
- **A refusal** (the check, the worker, its deadline or its start) is remembered by the hash
  of the source and its language, so scrolling never tries again. A drawing that ran out of time is
  drawn once more first, with the same time again, unless the conversation has been left: the time
  counts the worker's start, which can be slow the first time. A drawing that found the worker's slot still taken is asked
  for again; after three in a row, what isn't drawn stays code while the conversation is open.
- **Chat with the real worker** is checked on Windows by two ignored tests, which CI runs after
  building `kumochid` (`pictures_worker_tests.rs`). An answer's SVG and chart become pictures, and
  inside a job that restricts the desktop, where Windows refuses the worker's start, both stay code.
- **Leaving the conversation** drops the pictures and cancels the drawing out. So do a cleared chat,
  a lost connection and an erase, which `Model::forget` marks and tells even a hidden view. That
  view takes the old rows down at once, without waiting for a frame. What a cancelled drawing still
  returns belongs to an earlier turn of `Pictures::follow` and is dropped.
- **The plate** has the card's corner and border. Under an SVG it is white in both looks, since its
  ink is usually black on nothing. A chart is drawn in the drawings' Day or Dusk palette on that
  palette's surface; when the look changes, the old picture stays until the new one lands. The
  picture is an Image named by the SVG's title, or Diagram, which a chart always is. The message's
  own name says that in place of the code, which it reads only while the card shows it.
- **The focus** inside the code, on Copy code, holds the picture back until it leaves.
- **A late picture** keeps the passage showing below it still. The list already compensates for
  whole rows above the viewport. Within the first visible row, the card asks the local NativeShell
  core (`ElementRef::keep_below`) to include its measured height change in the same `ScrollBy`
  if it was wholly above the viewport or shrinks past the top while the passage shows.
  If the code filled the viewport and the picture would disappear above it, the picture
  starts at the top instead. A card that still spans the top keeps its own top edge in place.
  The adjustment carries a gesture along, and Chat remembers the new depth in the answer.
  Following Latest and showing a pressed button keep their own rules.
- **Show code** is an ordinary button Tab reaches. It turns the card back to its code block, with
  its Copy code, and becomes Show picture. The choice is that one diagram's and lasts as long as the
  conversation.
- **A pressed button stays in view.** Show code and Show picture change the card's height.
  The list then scrolls just far enough to show the button and
  its focus ring (`List::keep_in_view`; the pin's `reveal` doesn't scroll lists). It doesn't move
  when they already show, after another press, when the reader or the rows have moved since, or while
  it follows its end. Show picture on code lists taller than its picture takes the card off
  screen before it has a layout, so its row is scrolled to first.

#### Issue cards

A saved issue's event is a `Row::Issue(draft)`. While its run goes on, a card or note stored after
some of the live answer waits for the saved one, since the live answer can't be split to place it.
An answer that was stopped or broke off is never handed over, so what waited follows it instead. A
finished one whose conversation is opened again is: the model tells the reopened history that the
answer ended before it asks for its page (`Model::refresh`), so that page proves the saved one.
Each history member's `Threads::requests` reads the
cards its page displays after its list and page reads, and the pump routes `IssueCardRead` and
`IssueCardsDone` to whichever member owns the request, so a task's card reply frees its read slot
too. A card conflict ends the pair. `ActionState`, `IssueRefused` and `IssueUnavailable` from the
current pair update the cache both members share (`shell/chat/issues.rs`); their requests and the
app's one review route live in the chat model's `Issues`. A notice for an unknown draft marks
the open pages for a reread through the same history pump; it does not fetch the draft by id.

`Chat::issue_row` projects a row from the conversation's member: `Strings::issue_row`'s status,
title, details with the literal body (no Markdown) and read-only line, the duplicate warning and
feedback; Check again and Dismiss as `action_allowed` offers them; and the guidance
`review_control` gives, with Open Connections when Connections can mend it (connect GitHub, or
refresh its repository list), and a note while the event's title was cut and no card replaces
it. The guidance reads the pair and GitHub as Connections last projected them: each Connections
projection hands the chat a snapshot and moves its version. That snapshot only guides the row; a
filing decision must read Connections' `github()` at press time. A row is computed again only
when the chat's version moves, not on every live-text publish. A press is checked again
against the admitted host, the current visit and `action_allowed` before `Reviews::send` sends
`Discard` or `CheckAgain`.

**Review to file and File issue.** The chat model's `Issues` holds the app's one review route
and at most one confirmation, `Pending<Ticket>`, bound to the visit and the surface (Kumo's chat
or a task) that showed the card as well as everything `Opening` records. A `Ticket` is the File
issue question's identity and is never reused. Every filing decision builds its `Facts` from the
open pair, Connections' own `github()` and the history of the confirmation's surface, never
from the row's snapshot.

- *Review to file…* (`IssueReview`) settles first, then `Opening::new` checks the card again and
  `Reviews::begin` sends `Rearm{draft, version, hash}`; the row shows "Saving a fresh review…" and
  Cancel (`IssueCancelReview`).
- The brain's `IssueReview{request, card}` reaches `issue_review_data`: `deliver`,
  `review_reply`, `accepts` and `Threads::issue_review`, then `offer(Ticket)`. Anything else
  retires the confirmation and cancels the review.
- The conversation shows `question()` while `Chat::issue_question` finds an offer that still
  stands for that visit and surface: the literal title, details with the body, and the
  consequence line, Cancel focused first and File issue styled Destructive.
- *File issue* (`IssueFile(t)`) takes the confirmation only if its dialog is `t` and the visit is
  its own, checks the binding, and calls `consent(true, ..)` then `Reviews::confirm`, which sends
  the one `Consent{draft, hash, approval, File}`. A second press, a press before the offer or one
  from a closed question finds nothing; a failed check cancels the review instead.
- Esc goes to `EscapeTaker::Consent`, right after a pending hold, whenever a question is offered
  (`issue_consent_open`), which can be just before the view has drawn it; it and the question's
  own Esc and Cancel (`IssueCancel(t)`) call `issue_cancel`, which sends
  `CancelReview{draft, review}` by the original rearm id. Esc never reaches the panel's dismissal
  while a question is offered.
- `issues_settle` runs at the start of each chat settle, before a hidden host drops the chat's
  visit, and cancels the confirmation when its host stops admitting chat, its visit or surface
  changes, or `stale` finds its card, scope, pair or GitHub origin moved on.
- A pair change (`Connected` or `State`) retires the route with no pair to send on, which retires
  the confirmation; the history caches, GitHub's new origin and `matches`' generation and issue
  session are each a further guard, and the brain's offers die with the old pair.
- Row guidance waits until GitHub's view for the pair has arrived, then says to connect, sign in
  again or refresh, with Open Connections.

```mermaid
sequenceDiagram
  participant V as chat row / question (nsh)
  participant S as Shell issues (Pending, Reviews)
  participant B as brain (offers + store)
  V->>S: IssueReview(draft) [admits_chat, visit]
  S->>B: Issue{Rearm{draft, version, hash}} (route r)
  B-->>S: DataToShell::IssueReview{r, card(A)}
  S->>S: deliver, review_reply, accepts, offer(Ticket t)
  alt File issue (t, bound visit and surface, card unchanged)
    V->>S: IssueFile(t) -> Pending::consent -> Confirmed -> Reviews::confirm
    S->>B: Issue{Consent{draft, hash, A, File}}
  else Esc / Cancel / hide / switch / card changed
    S->>B: Issue{CancelReview{draft, r}}
  else reconnect
    S->>S: route retired, nothing sent
  end
```

### The message box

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

#### The box's images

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
  focus to the field, and only a fresh press sends: the box binds Enter as a window key while its field has
  the focus ([custody.md](custody.md), "Pressing").

| Change | Motion | Reduced motion |
|---|---|---|
| The button and × under the pointer or pressed | the shared control states | the press lands at once |
| The row arrives | fades in over `LIGHT_MS`; its height changes at once, so the words never drift | at once |
| The row leaves, or an image is refused or removed | at once | the same |
| Preparing to ready | the spinner and the picture cross-fade in place, `LIGHT_MS` | at once |
| The spinner | turns only while an image is prepared | still |

#### The box's screen

`screen_view.rs` draws the pump's `ScreenShown` ("A typed send's screen" below) with the image's button and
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
  field reports only a plain Esc: upstream's Windows field also took one with Shift or the Windows
  key held, which our patch leaves alone, as the Mac's does (OSC-2017). An
  Esc from the field that stops or clears takes the focus back too, since the pin's navigation takes
  it on Esc.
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
  ([the tray](#the-tray)).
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

### Tasks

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

#### Answering in place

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
list's real end turns to the page after it, and one at its start turns back. The turn goes
through the same `Pager`, so a read that is out, a delete that waits, a page whose read failed
(Retry is the way on) or a turn already out still stops it, and no turn is taken while an editor
or a question holds words. The pump keeps the seek that turn reads: the pager carries it while
the read is out, and projects it once as landed when it is. The list is then revealed from its
leading boundary, or from its end for a step back, in the next frame, once the new page is laid
out. A failed read, another page landing or the page going drops the turn without a reveal.

shortcut: card times refresh with each change or visit, not on a timer.

#### Tasks in a wide window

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

#### A task open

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

#### One task at a time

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
refuses Esc, a waiting question's Stop button takes that line's place ([Esc that isn't held](#the-message-box)).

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

#### Kumo's line when its turn stopped a task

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

#### Rename and delete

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

### Connections

The Settings hosts and Welcome read four rows (ChatGPT plan, Via Claude Code, Anthropic API key and
GitHub) from the portable `Connections` section; Welcome draws only the first three. The shell
pump supplies ordered account updates and opens a visit while a host shows Connections. A saved
but unlisted GitHub account gets one repository listing request while a Settings host shows the
GitHub row: Welcome starts none, and the last Settings host leaving drops an unsent intent even
while Welcome stays visible. Loading a different Settings section doesn't list repositories.
Claude Code's Check is **Look again** (`FindClaudeCode`), offered wherever its owner allows it
except on `CleanupPending`, where `FindClaudeCode` belongs to the Disconnect control. While Claude
Code can't be used, the row says why under its status (`Line::Claude`, in
`Strings::claude_status`'s words). An unfinished Disconnect says to choose Disconnect again, in the
same words Chat uses. Being only signed out is no reason of its own, and a request
that couldn't be sent has its notice instead.

A Connections visit is also a revocable identity. Leaving the section, replacing its visit or
retiring its host invalidates native work for that visit, even while another host keeps the model
open. The panel revokes at the end of its opening, before the physical window fades or hides.

**Inline API key.** `Projection::read` projects the portable owner's saved revision,
attempt, admission and recovery status. One row is shared by Welcome Connect
and both Settings hosts. Only the editor and eye retire when removal consent opens; an ordinary
status update does not rebuild the editor. Eight placeholder dots mean a saved revision is known.
They're never derived from the key. The accessible hint says **Key saved**. Only an authoritative
Ready can add **Verified**. Both platforms announce changes to an existing text, not its
creation. One zero-height polite text stays mounted with the row and changes to the current
status or refusal, then **Verified** after a successful check or save, not on initial display. A recheck
can show dots with a check in progress, an unconfirmed check or a refusal reason instead. A new
draft, pending replacement, uncertain save, removal or entry error hides the dots. The eye is a named
toggle only for a draft, with no animation of the text. Its wrapper preserves pointer focus; a
completed press spends the original intent only if its observation is still current.

The field starts read-only. The pump must admit the exact host, visit and projected session
grant. A refused native bind can retry only on a newer empty observation of that still-live
mount, with one bind in flight. A successful bind is final; edits never retry.
Welcome keeps its Connections visit when minimized, but its editor follows the visibility
of that window. Before reporting a hidden or minimized Welcome window, the Mac adapter
retires its bound editor. Restoring focus before the engine processes the report cannot
reopen that editor for typing or Paste. Restore mounts an empty read-only field that needs
its own admission. Focus loss alone masks the draft without retiring the editor. Settings
hosts do not opt into permanent retirement on hide because they may keep the same editor.
Losing the link revokes that grant; reconnecting creates a new, empty native node even
if the user stayed on the same page. A late binding cannot use the new grant. The Mac adapter also
requires the app to be active, except for the nonactivating panel: the actual key window must
be both the window captured when the panel took the keyboard and the one its marker identifies
now, on the same still-confirmed opening. Other backends refuse binding by default.

At the accepted native Paste command, a private single-use receipt pins the clipboard owner,
selection epoch and 30-second deadline. Only the bounded worker reads text. Moving the
selection or losing admission revokes its permit immediately, even before event delivery.
A complete single line can replace the selection; it cannot submit. The raw byte limit
applies before wiping and trimming trailing line endings. Empty, multiline or unreadable
text and overlong pastes show a reason without changing the draft. While waiting, Submit
and Show are disabled, Return is ignored and Hide cancels the read. The gesture callback
blocks Show even before the queued Paste reaches the view. Submit and a focused plain Return
share one guarded take without a forced blur. Accepting Submit revokes the binding's earlier
Show permits before either queue runs again. Only a revoked Show can yield its pending slot;
its late reply cannot release the replacement. Hide does not depend on a Show permit.
A refusal or timeout can clear and report only
on the original epoch. A returned take can also report on its own empty epoch, never on an
unrelated empty observation such as Escape. A different editor visit revokes the request.
If a native clear retires the editor instead of emptying it, the row mounts a fresh field
and asks the person to try again if a draft was lost. A refusal stays until the person
edits, submits again or leaves, or a later status supersedes it. Opening and cancelling
Disconnect keep it; checking, removal or losing admission replace it. Removal and
retry come from the model's `Removal`, not the heading or notice. Both hide saved dots
and block entry until settled. Welcome points to Settings for the retry.
Submit and Enter request the [one frame loan](accounts.md#saved-keys-and-verification).
The native take checks both the editor epoch and the loan's lifetime. A private one-shot
channel returns that same frame; the ordinary input queue carries only a wake. A dropped
return or expired loan cannot start a check. The pump schedules the owner's deadline and
routes Escape to the submitting host. Quitting or covering that visit also cancels it.
Only losing the panel to another app leaves a retry notice for the next visit, and only
before Commit. The notice is spent once; Disconnect and Delete everything discard it.
A focused Submit stays in the tab order, unavailable until another draft.
On the Mac an empty field that handed over its draft can keep the keyboard while read-only:
only Tab and Escape pass. A later refusal never asks for focus. An accepted Commit makes the
old image recipient unknown until the new authority is confirmed. No staging fallback exists.

**ChatGPT's recovery.** The row's Check is the one recovery the account owner allows, under the name
its sentence uses: **Check again** (`CheckSavedSignIn`), **Load models** (`LoadModels`), or `Retry`,
which reads **Retry** after a temporary failure and **Try again** while another copy of the app holds
the account. Retry never starts a sign-in or a sign-out, but it isn't read-only: it can finish saving
a sign-in the person already approved. It names no state on the wire, so a **Try again** that arrives
after the account turned out to have a refused sign-out retries that sign-out.

The Disconnect control is named for its request too, and the question it asks says what the answer
does: **Disconnect** signs out, **Forget saved sign-in** (`ForgetSavedSignIn`) removes what's left of
an incomplete one, and **Retry** finishes an unfinished sign-out. Welcome withholds this control, so
its row says that Retry is in Settings → Connections.

**Sign-in controls.** The ChatGPT row offers **Continue with ChatGPT**, **Cancel** and **Open again**
while signing in, **Sign in again** and **Enable**; the Claude row offers **Connect…** (the local
notice review, nothing sent), then **Sign in…**, and **Cancel** while signing in. Each
is an `ActionKind::SignIn` or `CancelSignIn` whose label the view chose. `Connections::rows`
draws a control only where the account owner allows its op; at press time
`Connections::sign_in` picks the op from the view alone and dispatches through
`Accounts::send` or `ClaudeAccounts::send`, which are the only gate. The ChatGPT row's heading
and lines come from `Accounts::status`, so its errors, Backlog copy and send failure read as they
do everywhere else. There is no code to show: the brain opens the browser, and Claude Code signs
in through its own window.

Only Welcome cancels a sign-in when it's dismissed (Finish later, Esc or closing it), and only one
it asked for. `Connections` keeps one `SignInMark` per provider for Welcome; a press from Settings
settles it, so the attempt is the app's. Settings never cancels on hide: the panel hides as soon as
the browser or Claude Code's window takes the foreground (`wanted.rs`, `PanelReport::Left`), so
the panel's life isn't the sign-in's, and closing the pop-out doesn't cancel either. A sign-in ends
by Cancel, completion, failure or the brain's deadline, and the row offers Cancel again on the next
visit. Leaving Welcome's Connect step for any page other than through a dismissal hands its
sign-ins over. A dismissal while the pair is closed owes the cancel: it goes at the next
connection's first waiting view, or is dropped by one that shows none. The brain's attempt fence
drops a cancelled listener's result, so no late timeout lands. A sign-in error offering a new
sign-in settles Welcome's ChatGPT mark. macOS has no Claude Code lane, so its row never offers
Connect there.

```mermaid
sequenceDiagram
  participant V as row (Welcome or Settings)
  participant C as Connections
  participant A as Accounts / ClaudeAccounts
  participant B as brain
  V->>C: Press(SignIn, surface)
  C->>A: send(op) [allows?]
  A->>B: AccountOp::SignIn / ConnectClaudeCode
  B-->>C: SigningIn view (Welcome's mark shown)
  alt Welcome dismissed
    C->>A: cancel_sign_in (ungated, once)
  else Welcome left Connect, or Settings pressed
    Note over C: mark handed over: nothing cancels
  end
```

**GitHub.** The row offers **Connect** (`GitHubOp::Connect`), **Cancel** (`CancelConnect`) while
the device flow runs, **Sign in again** on `NeedsSignIn`, **Refresh** (`RefreshRepos`, **Check
again** on `NotVerified`) and **Disconnect**. Connect and Sign in again are offered only when the
build has a registered client ID (`GitHubAdmission`); otherwise the row explains that instead.
`sign_in` checks the kind first, so a GitHub Disconnect still needs its confirmation, and sends
GitHub's ops through `GitHubConnections::send` with no Welcome mark. The heading is
`GitHubConnections::status`, and the notice is, first match wins, the missing client ID, the
owner's error text, a refused send, or an expired code. An unlisted, empty or incomplete listing
gets its own line while no op waits. A refusal on GitHub's page reaches the shell as
`SignInFailed` and reads as the generic GitHub failure. While a code is live the row offers
**Copy code** beside Cancel, with the code and **Open GitHub verification** (`open_url` on
GitHub's fixed device page) below. Settings reveals these controls together after layout without
moving keyboard focus. At expiry they disappear and Cancel stays. `Connections::repo_choices`
offers a complete, non-empty listing as **Default repository**, bound to the view it was read
from, and disabled while an op waits; `choose_repository` sends one `SetDefaultRepo` for a choice
from that same view, and nothing for one from a replaced view or from Welcome. A refusal keeps the
previous default. Welcome skips the GitHub row (title, heading, notice) and its details.

No hide cancels a device flow: the code is entered in the browser, whose foreground hides the
panel. Reopening Connections shows the same code while it lives. An attempt ends by
Cancel, completion (the brain's durable Connected), the code's expiry, a refusal or failure, or
the pair ending, since the brain applies the disconnect fence to an interactive Connect.

```mermaid
sequenceDiagram
  participant V as Connections view
  participant C as Connections + GitHubConnections
  participant B as brain
  participant G as GitHub (browser)
  V->>C: Press(SignIn "Connect")
  C->>B: GitHubOp::Connect [allows? admitted?]
  B-->>C: Requesting, then AwaitingUser{code, expires_in_s}
  V->>G: Open GitHub verification
  Note over V: the panel hides as the browser takes focus: nothing is cancelled
  alt authorized
    B-->>C: Connected{repos, default}
  else Cancel
    V->>C: Press(CancelSignIn) -> B: CancelConnect
  else refused, expired or the pair ended
    B-->>C: GitHubError, SignedOut: Connect again
  end
  V->>C: ChooseRepository(visit, choices, repo) -> B: SetDefaultRepo(repo)
```

Each press belongs to its window and section visit and carries the displayed row's action.
Disconnect requires a Cancel-first confirmation, asked through `ui::question`. ChatGPT explains
session cleanup and possible app registration removal. The key and Claude Code explain what stays
at Anthropic; GitHub keeps the general question. Leaving the view, replacing the row action or
retiring the link invalidates the confirmation instead of applying it to a newer account state.
Copy resolves the current GitHub code at press time, checks its observed deadline, and only then
asks the Windows clipboard to write the code. The shell starts that deadline when the link receives
the remaining lifetime, so a delay in the Settings event queue does not extend it. The deadline
also removes the code and its Copy button from the view. Connections never reads the clipboard or
copies automatically.
The vendored Windows text writer supplies its own window to Win32's clipboard API: opening with
no window leaves `EmptyClipboard` with no owner to accept `SetClipboardData`. It also prepares the
replacement text before clearing the clipboard.

A secondary press on the shell's own notification icon is not a departure from Chat. Explorer
can take foreground before it requests the context menu, so the adapter distinguishes that press
from a switch to another app. When Chat owns the menu, Escape dismisses the menu and leaves
the field in front. A click into another app still closes the panel.

Nor is a front Windows gives away itself. When the file window downloads an online-only file, Windows
shows the download in a window of Kumochi's process that nothing owns, and puts another app in front as
that window goes. On Windows Server 2025 that was about a second after a finished download's answer,
and with the file window still open after a stopped or failed one. So the Windows adapter remembers
Kumochi's window in front while a dialog blocks the panel (`Continuity::dialog`). If it has gone when
the watch first sees another app in front, the panel, or the dialog still open over it, tries once to
take the front back; a refusal is a departure. While that window shows, another app in front is the
user's switch and closes the panel, so a download that never ends can't hold it. Known limit: a switch
in the 80 ms between two looks in which that window also goes reads as Windows' own.

`presence::wanted::Surfaces` issues one opening ticket and distinguishes a request, a confirmed
show and a confirmed activation. The native panel starts no work until a dock is placed.
Native requests and their replies carry that ticket. Callbacks from the mounted field belong
to the window lifetime; discarding the window retires its callbacks.

```mermaid
sequenceDiagram
    participant S as Surfaces
    participant D as Overlay and proxy
    participant P as Typing panel
    S->>D: Request the panel target and current input mask together
    P->>D: Admit this live opening
    D-->>P: Confirmed physical panel rectangle for this opening
    P-->>S: Shown (rounded region installed)
    par Native input ownership
        S->>D: Release the proxy mask
    and Keyboard activation
        P->>P: Request foreground and focus Chat
    end
    P-->>S: Activated or Refused
```

The reducer publishes the opening ticket and the proxy's wanted input mask as one decision.
Only the still-live opening can take the dock for Chat; an obsolete receipt cannot paint it.
Closing an active Chat therefore goes directly from panel to bar, not through a hidden picture
while waiting for the bar's mask. Fullscreen still requests a hidden picture. The glass grows
from the peek (from the pill on a direct open), while Kumo moves to the header. The same 150 ms
curves drive Chat growth and withdrawal. Every retarget starts a new path from the last drawn
picture, so reopening during withdrawal does not snap. A fresh display or scale ends the old motion.

On the Mac, AppKit mounts the panel and makes it key on the main thread. Full motion holds the
last picture until the frame after that opening's controls are admitted, so setup doesn't spend
the growth curve. This delays neither focus nor typing. A close, loss of placement or reduced
motion doesn't wait for admission, and a late answer can't release another opening. Windows
starts growth at placement as before.

The field installs the shape of the placement the dock confirms when that step runs, and takes the
foreground only while that placement is still current. One owner per opening (`panel/fit.rs`)
keeps the newest confirmed placement, the one whose region is installed, and the single shaping
step allowed out. A placement confirmed before the frame answer is where the panel opens; a step
that finds a newer placement shapes again instead of refusing; the opening is activated at most
once, within the arrival's deadline. A field that already holds the foreground goes mouse-passive
and is reshaped within its own deadline, and takes the pointer only once the newest placement's
region is installed. Only losing the placement, or an unfinished arrival's deadline, ends the
opening.
Animation does not resize the panel window and typing does not wait for the motion to finish.
Each field frame clips to its sampled rounded outline in panel-local coordinates. The overlay
and the field window present independently; a shared sample does not synchronize their scanout.
The editor stays mounted at its final position behind that clip, including when motion reverses.

The panel's native marker identifies its HWND by parent, lifetime and process. The panel stays
mouse-passive until its explicit foreground request succeeds. If the field then fails to confirm
focus, the panel returns the foreground it acquired before retiring, unless the user has already
switched away. A reopen waits for the previous opening to retire its foreground claim, including
a return deferred by a dock placement. Failure to place, shape or activate it ends the opening.
A refusal discards a partial first window but hides a reused
window without destroying its mounted field. Its callbacks then identify the field, not the
opening: an Escape is reported for an opening only once its panel was shown and while it is not
refused. The shell begins a reopen without a UI round trip, so an Escape the UI sent before it served
the reopen can be handled after the reopen began, but no later than the turn after its frame answer,
before the shape answer that shows the panel. Focus confirms only an opening waiting for its own
field focus. A hidden box stays entered, so a
composition the blur commits after a close still reaches its editor. A press from a host that
shows no visit goes nowhere (`ChatMount::composing`). Unsent words reach the pump only as a box's parked words
or a press, held in memory with a `Debug` that prints lengths; they are never logged or stored.

### Keyboard and accessibility

Choosing Open Kumochi in the tray menu opens Chat. Only while the dock's keys are heard
(`shortcut::heard_chord`) does the peek also advertise double-tapping the shortcut, independently
of its first-line hint; otherwise its hint names the menu.
The overlay and hit proxy are not keyboard surfaces. The peek exposes names and hints for its
pointer actions without advertising a keyboard stop or a separate Invoke action. Its hints name the
tray menu through `$tray`, which `Strings` fills in for every message from shell-core's
`platform::TRAY_MENU`: the notification area menu on Windows, the app's menu in the menu bar on
macOS. The native menu
offers the same Open and Retry actions with localized names, as well as Position and Quit. Retry
still requires its live offer. The tray callback receiver does not own the popup: either the
confirmed Chat handoff or a separate temporary menu window takes foreground for the menu.

The header is first in the panel's focus tree; only the active body follows it. Chat has
the draft field, Tasks adds no stop, and Settings has the section sidebar and its controls.
The selected tab keeps its `accent` pill and `foreground` label when focus moves into the body;
the others use `muted_on_card`. An outer ring marks keyboard focus on the tab itself.
The editor's focused outline uses the theme's primary color, two logical pixels wide with a
two-pixel gap. Escape outside composition may restore the previous window only if the panel
still has the foreground and the previous HWND still belongs to its original process. A confirmed
departure to another app closes without restoring. An activation change within Kumochi (any
window of its own process, such as the quit question or the pop-out) or an input-method
interaction is not by itself evidence of departure. Escape considers owned runs,
not passive task status; this shell does not start or cancel tasks.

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
  key-down in place of `Warm`: the root hears `ChordDown` from either, which pauses a playing video,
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

## Quit

The tray, Settings and native Mac user Quit share one confirmation decision: ask only when
the current brain says a task is Working and the confirmed warning preference is enabled.
An ordinary reply is not a task. Quit replaces a menu still waiting on capture. Once a menu
is requested, its ticket holds one Quit until the matching menu dismissal; a stale dismissal
can't release it and a late selection can't displace it. Further Quit requests don't duplicate
a pending confirmation or save. Once shutdown starts, a menu dismissal, capture retirement
or late save can't open another question or start a second quit. The separate question
opens centered on the primary display with Cancel focused; Escape and the close button cancel.
**Don't show this again** starts unchecked and is saved only when the user presses Quit. For a
checked Quit, the pump waits up to two seconds for the current connection's authoritative settings
answer; if it cannot confirm the save, the question stays open and the user can quit without
saving. Cancel during a save stops the quit, not a preference write the brain has already accepted.
The question blocks capture until the adapter reads back a native hide or destruction of that
exact window. A queued question revokes capture before it opens. If both proofs fail, capture
stays fenced until restart, but the tray remains usable. Other exits do not open this question.

There is one way out, owned by the root: a quit, or the restart an erase asks for (below).
There is one quit, owned by the root. Every way out asks it: the dock window's close press (the
window keeps `close_on_press` off and listens with `on_close_press`), the app's quit request
(`on_quit_request`), the tray's Quit, the deadline, the link's `OutputUnavailable`, its
`Failed` unless the tray shows Retry for it ([the tray](#the-tray)), the event channel's end, and
a link that couldn't start. The first ask goes on and later asks do nothing:

1. It switches the backstop to the quit grace, and sends the pump `QuitBegun`: the drawing owner
   retires the host for the last time and holds the sender it carries until that retire is
   answered. The quit is an ending, not a failure: after it the owner refuses no drawing, so a
   last retire that can no longer show them, or a receipt that faults on the way out, reports no
   failed scene; the scenes go with the session.
2. It calls `LinkHandle::begin_quit`.
3. It waits for `finish_quit` on NativeShell's blocking pool, since that can take 13 s and quit
   hooks get 200 ms. A link that never started has nothing to wait for. However that wait
   ends, a failed blocking task included, the quit goes on, and nothing is logged for it. Then it
   waits for the host's proof, the sender's drop, until `RETIRE_DEADLINE` (3 s) from the ask, so
   the two waits together take the longer of the two, not their sum. A native route too full to
   take `QuitBegun` skips this wait.
4. It retires the binding while the UI thread still pumps (`shell::retired`): it sends the
   pump `Quitting`, and the pump stops the dock's placing and asks the retire at once, with no
   hide before it, since the retire hides the dock itself. An open typing panel's hide, with no
   restore, is queued right behind the retire, and nothing opens it after. It lets the quit go on once nothing is
   owed, at once if the window's destruction settles it first; a pump that has ended retired it as
   it ended. Then a no-op queued on the UI thread after the
   retire runs. Both waits share one deadline, `ANSWER` from the start of this step, inside the
   1.8 s the grace keeps spare; a deadline in the first skips the second, and the quit goes on
   however they end. The no-op is a best-effort barrier, not proof that the retire ran. It
   first calls `kumochi_render::retire_all`, which closes the Mac's host panels on main
   (render.md) and does nothing on Windows.
5. It calls `Host::release` on the blocking pool and waits for it: nothing on Windows, where
   `main` holds the lock until the process ends; the Mac's slot empties.
6. After Restart to update on the Mac it installs the newer version on the blocking pool
   (`Host::install_now`, [updates.md](updates.md#on-the-mac)) and asks for the app to be opened
   again. Nothing on Windows, where the brain's last act starts the shell that installs.
7. It calls NativeShell's `quit()`, once.

The link's `Restarting` (an erase this shell asked for may be recorded) takes the same one ask
as `Act::Restart` instead: `Quit::restart` arms the grace but never calls `begin_quit` or
`finish_quit`, since the link already ended and must send no `Quitting`. The link decides the
restart on the owed `Restarting` answer itself, before anything hears it, so a quit asked after
that, before the pump heard it, finds `LinkHandle::restarting` and ends as the restart too. If the restart outstays its grace, the backstop exits with 76, not 124. The pump owes
the window's deleting row before the restart, so the root hears them in that order. Steps 1, 4 and the host's
proof run as above, then `Host::release` and `Host::restart`. On Windows that exits with
`SHELL_EXIT_RESTART` (76) and the brain starts the fresh shell. On Mac that requests NativeShell's
relaunch only when the outgoing brain was reaped; otherwise the shell quits and the erase stays
owed. Every later ask finds the quit already taken and does nothing.

With `--quit-after-ms`, `main` takes the deadline from the start. The app can't carry an
instant in its props, which take numbers, so the engine samples the milliseconds left when it
mounts the root, which can come late (up to 10 s after a replaced process): none at all when it
mounted late. The root's task waits those milliseconds on NativeShell's `timer`, starting one
commit after the mount, so the quit can trail the deadline by that commit, and then asks the quit.

The root sets `QuitMode::Explicit`: closing an individual window, including the last window,
doesn't end the app. It asks for the backend's `Host::quit_requests`: none beyond the app's own
on Windows, the system's on the Mac. Once `quit()` runs on Windows, NativeShell stops the engine
and `run_app` ends the process: 0 when the Windows message loop ends with 0, or 1 when it ends
with a nonzero code. The Mac ends as [The Mac](#the-mac) says.
The OS closes the lock's file handle; nothing in `main` is dropped on that path. If the framework's
host window can't be created, the error dialog precedes exit 1 unless the backstop ends the
process first. The shell's own code uses no Tokio API; NativeShell runs its own runtime inside.

**Windows sign-out, restart and shutdown.** The shell lets `WM_QUERYENDSESSION` pass without
a question or veto. Ordinary apps can refuse before Windows ends the shell, the brain or
its screen and voice workers. A cancellation then leaves them running. An app later in the
[shutdown order](processes.md) can still refuse after Kumochi has quit.
On `WM_ENDSESSION(TRUE)` the engine stops. Its
`on_app_quit` listener takes the same one Quit if it hasn't begun, without waiting on UI work.
It gives the link worker only NativeShell's remaining 200 ms listener budget to
[tell the brain and wait](processes.md). A sign-out just after tray Quit doesn't start a second
wait, so Windows can end the shell before its first Quit reaches the brain.
The brain stops running work and drains accepted writes; unsent words in the composer aren't
saved. Already committed history stays. An answer or task still running when the shell leaves
is interrupted. Claude Code can exit first, in which case its unfinished answer can fail instead.
Recovery marks a run left active as failed. A drawing can return if its clear didn't commit.
Forced shutdown wasn't measured and can skip the quit path altogether.

## Delete everything

The app-window host opens a normal, resizable window with a taskbar entry for the maintenance
and refused pages (`erase.rs`, id `app`), with a 520 by 480 minimum. Settings lives only in the
panel and the pop-out, which share Privacy's "Your data" group.
The same host opens the narrower [Welcome window](onboarding.md#welcome)
with a fresh identity after the first accepted ordinary settings snapshot if the profile owes
onboarding. Entering either name step selects the whole name once, so typing replaces it.

```mermaid
stateDiagram-v2
    Hidden --> Maintenance: maintenance status
    Maintenance --> Hidden: ordinary onboarded profile
    Maintenance --> Welcome: ordinary profile owes onboarding
    Hidden --> Welcome: ordinary profile owes onboarding
    Welcome --> Hidden: Finish later, Close or authoritative completion
    Hidden --> Refused: a refusal after the host that asked closed
    Refused --> Hidden: Close press, or the status moves on
```

**Who owns what.**

- shell-core's `Runs` holds admission, correlation, the retry offer and the status ([ipc.md](ipc.md#the-shells-side)).
- The pump's `Shell` (`shell/erase.rs`) feeds it the link's events and is the only writer of the page. After every event it hands the root a `Screen`: the page, the erase status, the link state, the page's link Retry, the erase opening and whether a confirmation can go. Only while the app window, the panel or the pop-out shows, or as one closes.
- The root opens, focuses or closes the one window for it.
- What each page says is a plain projection, `row` and `maintenance`, tested without NativeShell. The views only lay it out.
- The dialog's checkbox and open state live in the view. The checkbox is unchecked at every opening.

**Settings → Privacy.** `settings_view::privacy` draws Paper's rows: the screen switch, then It
all stays here, What leaves and No tracking, then "Your data". The switch reads a `PrivacyDisplay`
built from the shared settings and saves `Save::ShowScreen` through `Shell::privacy_pressed`, one
save at a time, under the settings view it was pressed on; a refusal returns it to the saved
choice with the reason, and a press the link can't take shows the row's unavailable line and
keeps the saved choice. A disconnect drops that line and any refusal with the view. The save's
revoke and refresh steps aren't run: no notice or marks show here, and a hold's `Begin` and
release read the choice in flight. The visible and accessible switch description and Welcome's
shortcut step read the same disclosure from `PrivacyDisplay`. While local screenshot permission
is saved, What leaves names the server address and the model's display name, never its file path.
The pump checks for an admitted drawing owner, a counter for an implemented screen release and
a build with speech input (`VoiceModels::speech_input`), not merely a wired keyboard, paint clock
or live screen offer. Windows uses its input counter and the Mac its input stamp
(`keys::input_stamp`).
Without all three, no shortcut screenshot can be taken or sent in
this session; the saved choice may apply after a restart. With them, the copy describes what an
eligible hold may send and notes that the local Claude Code process may keep a copy.
A typed message's screenshot needs no speech input, so `screen_hold_wired` doesn't ask for it.
While sharing is on, it names the recipient only under `Shell::current_offer`, from the brain's
offer for the current conversation, not the saved default, and only under `screen_hold_shows`:
in a build that hears, and not while Screen Recording's row read off (`recording_off`). Without
that offer it says a hold can't include a screenshot right now.
This does not grant capture: the hold still needs its setting, recipient, cover and watch checks.
"Your data" holds Clear Kumo's chat, then Delete everything. Under them it says when the brain
still owes physical cleanup, so old copies of deleted history are known to stay on disk until it
can run; the readout is the live `HistoryCleanupPending` bit kept by shell-core's `Runs`
(`history_cleanup_pending`), not a Clear receipt. Privacy ends with Your files: its
Open folder sends `PrivacyPress::OpenFolder`, which the pump admits like the switch and turns
into `Next::ProfileFolder`. The root asks shell-core's `platform::profile_folder` on the blocking
pool for this edition's product folder in the per-user data root (`%LOCALAPPDATA%` on Windows,
Application Support on the Mac). It answers only while that folder exists and is admitted as the
storage layer admits it: the user's own, through plain names, and no junction or link out of the
profile. It never creates the folder: on Windows storage's `existing_product_folder` looks it
up without making anything, as the Mac's `Support::product_folder` does. The answer is a
`ProfileFolder` holding what admitted it, which the root keeps until NativeShell's `open_path`
answers, or for 5 s if it doesn't, so Explorer or Finder shows that one path. On Windows the
held handle may list the folder and shares read and write but not delete, so the folder itself
can't be renamed or removed before the open, while Explorer can still list it and open what's in
it; folders above it aren't pinned or checked here. The brain's start holds the whole chain, so
a junctioned application data folder is refused at start, and the peek says it can't use a linked
folder and names the junction.
A Mac descriptor can't pin a name, so there the open follows the admission by one hop off the
blocking pool. The file manager looks the name up again itself in either case. Nothing else can be named,
and the path isn't logged.
If the folder isn't there or the system refuses, `NativeEvent::ProfileFolderFailed` puts a fixed
line under the row until the next press or Settings visit.

- Both ask first through `ui::question`: a solid alert dialog with Cancel first, which takes the
  focus, and the destructive answer last. Escape and Cancel close it; the backdrop does nothing.
- **Clear…** asks the way Delete… does (`privacy::consent`, mounted by `settings_view::content`):
  it takes the pump's current opening, shows while that opening is current and the host shows
  Settings, and the final **Clear chat** sends `PrivacyPress::ClearChat` under it once. The pump
  admits it from a Settings view it admits now and under the current opening, then sends
  `Runs::confirm_clear_main_chat` and issues a new opening (`Shell::confirm_clear`).
- The row reads Clearing… while the brain hasn't answered, and the button waits; it waits too
  with no settings view to send under, and without a connection the row says to connect. A
  `Busy` or `Failed` answer, or a Clear the link won't take, says so in red and deletes nothing.
  `CleanupPending` returns its credit to the pair, invalidates both history views
  (`Chat::main_cleared`) and says the chat was cleared. Each line lasts until the next Settings
  visit's opening.
- The box keeps unsent words: they aren't in Kumo's chat yet. A connection lost before the answer
  needs no invalidation of its own, since a lost connection already drops every history read and
  card, and shell-core discards the main preview.

- **Delete…** opens a solid alert dialog with the approved consent in the Settings host where it was pressed, the panel or the pop-out (`erase::consent`, mounted by `settings_view::content`). No other window opens for it. A host that leaves Settings, a panel that closes on a departure, fullscreen, Escape or the tray, cancels it, and the next visit starts fresh. Cancel takes the focus as it opens. The dialog is never taller than the window: its body scrolls and its buttons stay in reach.
- In the dialog, the four lines about what gets deleted sit close together. Wider gaps separate
  that list, what stays, the voice-model checkbox and its help, and what happens next.
- Escape closes the dialog. A press on its backdrop does nothing, and nothing clicks through.
- The final **Delete everything** takes its press before anything re-renders and tells the pump its opening and the checkbox in `SettingsPress::ConfirmErase`. The pump admits it only from a host it admits now, under the current erase opening: the panel under its own activated opening, the pop-out while its window is admitted.
- The pump issues each opening (`Screen::opening`): one when the profile opens, one at each host visit (the panel's activation, the pop-out's shown report, a restore from minimized included), and a new one after every press. A new connection ends it, and the view closes a dialog made under an older one. So a press made before the profile opened, in an earlier visit, repeated, from a host that has closed, or carried across a reconnect sends nothing. Only a press for the current visit's opening, while the profile is open, reaches `Runs::confirm_erase` (`Shell::confirm_erase`).
- After it the profile is inert, and the host that asked stays up: its row reads "Requesting deletion…" under its title, and its controls, Delete… included, are disabled. A refusal reads in that same row. If the user closed the host meanwhile, the erase goes on, and a refusal opens the app window's refused page (`Page::Refused`) once, until its Close or until the status moves on, as on a reconnect. A lost connection is not a refusal: its outcome shows only in the next Settings visit. Only a maintenance status withdraws the panel and the pop-out and opens the maintenance page.
- As soon as the confirmation is sent, the account check cancels reads and seals and replaces
  draft images with the Image removed line. If the brain refuses, Send still waits for a choice.
  The shell revokes the picker and keeps capture blocked until it retires. On Windows an already
  open dialog stays up and a later choice is silently discarded. Diagram drawings pause through
  the restart. Late answers can't restore the images.
- Opening, the checkbox, Cancel, Escape and closing the window send nothing.
- The brain's `SettingsUnreadable` refusal (models to keep, settings unreadable) reads as its own line, `erase-settings-unreadable`, which says to reopen Kumochi and tick the voice-models checkbox; the shell's `Models` type carries the checkbox from the dialog and from Try again to the frame.
- The too-old refusal (in Settings or on the refused page) and the maintenance page's remaining
  connections help each show a labelled link below the help text (`erase::Guide`). The controls
  expose the Link accessibility role and keep the shared button's Enter and Space activation.
  If a focused guide link scrolls out of sight, the first Enter or Space reveals it
  without opening it. Press again to open it.
  A press calls `open_url` on the corresponding `docs/user/accounts.md` anchor from
  `protocol::constants`, under the existing HTTPS grant. If opening is refused, the link shows
  `about-open-failed`. Nothing is fetched or opened until a press.
- The row then reads the status: requesting, the brain's refusal, a local refusal, offline or in use. In use is the key row's live paste (`Connections::key_paste`): while a pasted key's write holds its permit, Delete… is disabled and a final press sends nothing, so the erase can't run under a key write that outlives a disconnect. It never reads "deleted". On the brain's `Restarting` it reads Paper's "Deleting…", the asking shell's last frame before it exits.

**One switch, per platform.** `Host::DELETE_EVERYTHING` (`platform/mod.rs`) says whether a backend's
brain erases its system's own sign-ins and files. It is true in unscoped Windows and Mac builds
and false in Scoped builds and on unsupported systems. `Shell` takes it as the
value `delete_everything`, and shows it as `Screen::offered`. Where it is false the dialog's final
button shows disabled and `Shell::confirm_erase` sends nothing, while the row and dialog still
show. The shell tests never read the constant: the shared rig sets
`delete_everything`, so they run the same on every OS. `a_platform_that_erases_sends_the_confirmation`
and `a_platform_that_cannot_erase_disables_the_final_button_and_sends_nothing` cover the two
values. Maintenance's Try again isn't gated: it exists only after an erase was recorded.

**Maintenance.** The first maintenance status opens the window on the maintenance page, even on a
launch that never showed Settings. Escape does nothing there; the close press, Alt+F4 included,
quits Kumochi, and an unfinished erase stays owed for the next start. The erase itself
runs only after a restart (`ipc.md`), so this window is the asking host's row carried across it:
the same Privacy heading, "Your data" label and Delete everything row (`erase::erase_row`). No
Kumochi window shows between the asking shell's exit and the fresh shell's first frame. On Windows,
the next start runs the first attempt before it publishes. A complete first attempt opens on
Welcome's first step; anything else opens this window. On the Mac, the parent-bound
maintenance path opens on "Deleting…" when it sends `Erasing`,
before the attempt runs. A failure reads as the
row's problem line, in the destructive color: `Incomplete` puts Try again in Delete…'s place and
lists what's left under it, `Busy` offers nothing, and a link failure offers Retry below. While
the voice models are listed, the models checkbox shows under the row with help of its own,
unchecked whenever the page is built, and Try again sends it: an erase that keeps the models can't
finish while the settings that list them can't be read, and checking it lets it finish.
While a retry runs the row reads "Deleting…" with Delete… disabled.

```mermaid
flowchart LR
    A[Settings row: Requesting deletion…] --> B[Settings row: Deleting…]
    B -- Restarting: shell exits, first attempt runs --> F[Welcome, first step]
    B -- first attempt left something --> D[Window row: problem line + Try again]
    D -- Try again --> R[Requesting another deletion attempt…]
    R --> C[Window row: Deleting…]
    C --> D
    C --> E[Opening the new profile…]
    E --> F
```

- **No dock or tray.** The dock is never placed: placement waits for an ordinary settings snapshot, and the pump ignores any settings on a maintenance connection. So there's no tray either.
- **A window that can't open.** If NativeShell refuses the window, or it isn't open 5 seconds after it was declared, the root closes it and tells the pump (`Press::Unshown`). The pump issues an id for each window, one each time the page leaves hidden, and every close or unshown press carries the id of the window it came from, so a press about a window the page has since left changes nothing. The root opens at most one window per id. A maintenance page then takes the bounded quit, and the erase stays owed for the next shell, since nothing could ever answer the page.
- **Closing the window quits.** The close press takes the bounded quit, as an unshown window does, and the page has no Quit button of its own. Try again, like Delete…, is destructive. When the link fails while the page shows, the page offers the link's **Retry** under a new offer ID, and the backstop waits as it does for the tray's. That Retry is distinct from the erase's **Try again**, which only the current maintenance connection's Incomplete offers, under that offer's own ID.
- **Incomplete** lists exactly the reported categories in `Category::ALL` order, and adds the Connections help only while Connections is reported.
- **Opening.** A handover's `Complete` shows "Opening the new profile…" through the expected
  reconnect. The shell saves the receipt for Welcome until the fresh profile opens. A real link
  failure gets the link's own recovery instead.
- **Inert while owed.** While an erase is requested or owed, the typing panel, the double tap, holds, tray clicks, dock moves and the dock's hover and bar tap do nothing. A typing panel open when maintenance starts is dismissed. The link's fence already refuses every write but `Quitting` and `EraseProfile`.

The window isn't one of the capture exclusion's slots yet, so a capture is refused while it
shows. Headless tests check the guide controls and their queued URLs without opening a browser.
Native focus and announcements, scaled text and reduced motion remain desk checks.

## The backstop

NativeShell can keep running without the root that runs the link and the quit: if the engine
thread can't start, it only logs that and keeps a hidden window with no root, and a window or
UI-thread failure waits on a message box for a person. Either way a hidden process would keep the
session's lock, and no other shell of that edition could start. So right after taking the lock,
before even its first log line (a log write can block), `main` starts a thread of its own that
waits on a channel with a timeout and then exits 124. It's armed in every case but one, a shell
whose tray shows Retry, which the user can always quit from:

| Case | Fires at |
|---|---|
| With `--quit-after-ms` | The deadline plus the grace. A connection never disarms it and a quit never moves it later |
| With no flag | `START_LIMIT` after the lock, and again `START_LIMIT` after each `Reconnecting`, unless an open `Connected` is applied before that limit passes, which disarms it |
| While the tray shows Retry | Nothing, with no flag: the user decides, and a Retry arms `START_LIMIT` again. With the flag, the deadline plus the grace still holds; an offer never moves a quit's grace |
| Once a quit begins | The grace from the ask. With the flag, the deadline plus the grace if that's sooner; with no flag, the grace replaces the limit, so a quit just before it still gets its whole grace |

Each notice carries the instant it was decided, so one decided at or after the time the backstop
would fire changes nothing, however late its thread reads it. Nothing disarms a quit's grace.

Losing the backstop's channel disarms nothing: what's armed still fires. A terminal state or a
start error asks the quit, which switches to the grace before shutdown begins, so a quit that hangs in `finish_quit` still ends the process.
The thread writes nothing, since a log write can block; the code is how a run shows the backstop
fired, because nothing else in this shell or in `run_app` exits with it. If the thread can't
start, the shell lets go of the lock, logs `can't start the deadline backstop` and exits 1
without running the app.

The grace, 15 s, is a budget, not a bound: 13 s for `finish_quit` (10 s to connect, 3 s to quit),
200 ms for quit hooks, and the rest spare, which also covers the pin's 10 s wait for a process it
replaces (only when `NSH_RESTART_AFTER` is set) at a start with the flag. An install that is a
quit's last act begins inside the grace and has 30 s of its own, so `Order::Installing` moves a
quit's end to 32 s after the install began; no other order moves it. `START_LIMIT`, 30 s,
covers a brain launch and one connect attempt, at start or after a loss. One native run measured
a warm start connecting in 1.1 s, a reconnect after a killed brain in 0.2 s and a healthy linked
quit ending 68 ms past its deadline, so both limits have wide margins there; a cold start isn't
measured. Window creation, mounting and the engine's join have no time limit of their own, so a
start or quit that is slow but healthy can end with 124. The waits are minimums, and a suspended
machine stretches them.

## What isn't covered

- A brain that is alive but wedged stays `Connected`: nothing here detects it, and with no flag the
  shell runs on.
- An engine that hangs while a connection is open and no quit is in progress isn't caught with
  no flag; with a flag it is caught only at the deadline plus the grace.
- A killed process and exit 124 skip the ordered quit.
  A forced exit neither guarantees `Quitting` reaches the brain nor
  undoes one already sent, and a brain that survives may relaunch the shell.
- A close press or a quit request that arrives before the root has registered its listeners isn't
  guaranteed to be intercepted: it can close the app without the ordered quit, and with
  `close_on_press` off an early close press can simply be ignored.
- The marker and the bind are unproved in the app: the order of the mount's batch, its props and
  the bind's closure are read from the pin, not run. The tests drive the binding's machine, the
  two routes, the pump's yield and the quit's waits without a window, and the marker's checks on
  hidden windows of their own.
- `ANSWER` is a budget, not a measurement: no UI-thread round trip has been measured.
- Screen marks are unproved in the app: the tests drive the presenter's watch through the pump with
  a fake stage and the UI thread's answers written by hand. Same-window clicks keeping shown
  marks up (while clicks before first presentation still skip/clear them), each clear by hand (a
  key in another app, the wheel, Alt+Tab, Win+L, the next hold, Esc), the marks by eye over a
  light and a
  dark desktop and at 100% and 150% display scale, and the next hold's picture holding no marks
  are native rows, as are the 60-second limit by stopwatch and the "Marks skipped" line on the
  peek. The tests drive the limit through the pump's due timer with written times.
- Drawings going on an app switch are unproved in the app: the tests hand the pump the process in
  front. Alt+Tab, a taskbar click, the panel and back, and a switch during an answer are native rows
  on Windows, and Command+Tab and a click into another app on the Mac.
- The typing panel is unproved in the app: its first show, activation, focus and the foreground's
  return are native rows. The tests drive the pump's panel state, and the UI thread's once-per-opening
  activation, opening checks and dock-turn waits through a scripted activation on hidden windows of
  their own; no test takes the foreground. Nothing drives the root's `Panel` (its open, reuse and
  answer), which needs the NativeShell runtime: a reopen over a visible panel, the answer's
  recheck and the frameless rect are native rows. The pump's reopen after a dismissal is tested
  through the double tap. No unit test reaches the foreground's restore either: a scripted
  activation never yields a `Foreground`, so Q-18's native row owes it.
- No unit test reaches the pin's mount order or its first frame's move, so only the native
  typing-set rows show the panel's marker is under the panel at its first state.
- The Mac typing panel is unproved in the app: whether it reads back key while another app stays
  in front, the keyboard's return as it orders out after its fade, the front app's identity across
  two polls, and its fit at 1x and 2x are native rows.
- The Mac dock's pointer is unproved in the app: the pointer panels' first click without
  activation, their clear pixels taking the pointer, their tracking while another app is active,
  a move from the corridor's panel into the card's without a leave, and the rows' edges at 1x and
  2x are native rows. So are the bar's drag reaching its panel off the panel and over other apps,
  the dock's window following the preview, the drag's points while its panel moves under it, and
plain Esc reaching the drag. The tests drive the pointer's rules and the
  preview's placements over confirmed geometry without a window.
- The keys are unproved in the app. No test registers Raw Input, the session watch, the desktop
  hook or a hotkey: the tests drive the hold's delivery with no window, an uncertain Esc release
  on a hidden window of their own, and the pump's `KeysRole`. The shell uses a queued-required link;
  only native checks exercise a hold through OS input.
- Windows key dispatch tests both keeping and yielding plain Escape based on `owns_escape`.
- A placement that shows the dock is native only: the tests show no window, so they drive the
  dock's machine, the shell's wiring and the failure paths on hidden windows of their own.
- Placement still targets the primary work area only.
- A lost retire is never asked again: it settles only when its window's destruction is told. That
  notice wakes a waiting pump through `async_channel`, whose wake takes event-listener's short
  internal lock on the UI thread.
- The tests run the reducer on `Session::detached` and `LinkHandle::detached()` with
  `record_controls()`: they show its credit and refusals and that quit is asked once. `Quitting`
  on the wire, a real reconnect and a real kill are left to the native session.

NativeShell's `log` lines go nowhere: no logger is installed, and no NativeShell crate uses
`tracing`, so none reach Kumochi's log. Their content isn't vetted for it.

## What `run_app` does that matters to a user

Read at the pin, in `nsh-platform-windows/src/app.rs` and what it calls:

| What | Effect for this shell |
|---|---|
| Sets the process's AppUserModelID and registers a toast class factory with COM | For the process's life, and reachable by COM activation while it runs, with no persistent key. The registry key `HKCU\Software\Classes\AppUserModelId\<id>` is written only when an app asks for notification permission or shows a toast, and this one does neither |
| URL schemes, file types and one-instance handling | None are set, so it returns before any registry write or mutex |
| Login item | Off by default: no `Run` key |
| Data folder `%APPDATA%\<app id>` | Its storage file is made only on a first write, and this app writes nothing, so no file is created |
| Image cache | Off |
| Waiting for a replaced process | Only when `NSH_RESTART_AFTER` is set |
| DPI awareness and OLE | Process-local |
| A window or UI thread that can't start | A message box with the error text, which waits for a person, then exit 1; the backstop ends it first, with 124, if nobody answers |
| A message-only dispatcher window and a `WH_GETMESSAGE` hook on the UI thread | Thread-local, for keys a capture takes |
| Watches of this process's window cloaking, the session and the display's power | Notifications to this process's own windows only |
| F11 | Toggles full screen in the app's own window, which is hidden here |
| An inherited `NSH_FPS` set to anything but empty, `0` or `false` | Turns on the performance monitor, which keeps a refresh ticker running |

## The updater and network

NativeShell's update, network, web view, media and JS features are off, and `deny.toml` bans
them: its `[[bans.features]]` entries fail `cargo deny check` if `nsh-platform-windows`'s
`net`, `updater`, `websocket`, `webview`, `dev`, `js` or `media`, `nsh-core`'s `updater`,
`loader` or `websocket`, or `nsh-engine`'s `net`, `updater` or `js-core` is turned on. The
Windows backend's `video` is on ([Videos](#videos)). With
them off, this root asks for no connection: the engine gets no network, the updater serves only
JS apps, `nsh_engine::updates::launch` is called only by NativeShell's packaged runners, and only
the `updater` feature's code can leave work to run at exit.

That isn't the same as no network code in the binary. `nsh-core` still compiles its native
networking module (`runtime/net.rs`, on Tokio's `net`), but this root doesn't call it.
`nsh-updater` is now optional and isn't in this graph.

The root's capabilities grant no network or web view host, so NativeShell's shared core refuses
a remote image, video or web view source before any backend sees it. `app.rs`'s tests mount all
three under `app_capabilities()` on Windows and macOS and expect no source, beside a root that
declares nothing and loads them. On the Mac that refusal is the only guard (the macOS backend has
no features to turn the loading code off; see the pin below), so a change that grants a host turns
that test red.

## Videos

A message the person wrote that names a local MP4 shows a card that plays it. `CHAT_VIDEO` in
`crates/protocol/src/constants.rs` turns it on. With it false, no message is read for a path and no
file is opened (OSC-961).

The backends play one local MP4 inside this process, from a file the shell already opened:
`video_file(VideoFile)`. A string source, path or URL, is still refused, because the root's
capabilities grant no file or host.

```mermaid
flowchart LR
    F["an open File"] --> V["VideoFile::mp4: starts with an ftyp box?"]
    V --> E["video_file(..)"]
    E --> W["Windows: a stream only the MP4 reader can read"] --> MF["Media Foundation's media engine"]
    E --> M["Mac: the number of the open file"] --> AV["AVFoundation's player"]
```

- **One file.** The player gets the open handle and no path, so there is no file or folder to grant.
  On the Mac that is `/dev/fd/N`: opening it gives another descriptor of the same open file. The
  asset keeps the number taken for as long as it lives, so the number can't become another file's.
  The number means this file only inside Kumochi's own process, so it rests on AVFoundation opening
  it there, as macOS 26.5.1 does. `cargo test -p nsh-platform-macos --test video_file` plays a clip
  through the system's player, which has nothing to play if another process opens the number.
  `VideoFile`'s `Debug` prints the length only. The caller opens the file, checks that it is the
  local file it meant, and drops its `VideoFile` when the play ends. A closed video lets go of the
  file too, though its last frame may still show for a removal animation; on the Mac the asset holds
  the file until AVFoundation lets go of it, and on Windows a system thread that is mid-read keeps
  it until that read ends.
- **Its first length, on Windows.** Each read names its own place in the file and stops at the length
  the file had when it was opened. A file cut short while it plays ends early. On the Mac
  AVFoundation does its own reading.
- **Only the MP4 reader, on Windows.** `VideoFile::mp4` refuses a file that doesn't start with an
  `ftyp` box that fits in it, but anything may follow that box. Media Foundation's engine offers a
  file its MP4 reader refuses to every other reader on the machine, and nothing here checks what
  those do with a file. So `video/open_file.rs` gives the engine an extension that asks for the reader
  registered for MP4s and no other, and the stream gives its bytes only to that one. The engine still
  loads its other readers for a file the MP4 reader refuses (`mfasfsrcsnk`, `mfds`, `mfmkvsrcsnk`,
  `mfmpeg2srcsnk`, `mfnetsrc` and `mfsrcsnk` on Windows 11). Each is refused at its first read, and
  can learn only the file's length.
- **No other file or address.** An MP4 can say that its pictures are elsewhere. Microsoft documents
  that its MP4 reader has no external tracks. `open_file_tests.rs` checks it on Windows 11: it plays
  crafted files and watches both the address and the file they name, after controls that show each
  would be seen, and that a clip with the same box beside its own pictures plays. On the Mac the
  asset forbids every such reference, and isn't used unless AVFoundation confirms it. That
  confirmation isn't enough by itself: on macOS 26.5, bytes given through a resource loader followed
  a reference movie to an address and a plain path to another file, with the restriction set and
  read back. It holds for a `file:` address, which is why the Mac plays the open file's number.
  `cargo test -p nsh-platform-macos --lib native::open_file` plays the same crafted files there,
  without a window.
- **The Windows feature.** The vendored backend's own `media` feature adds sounds and XAudio2 to
  videos, so the copy splits out `video`, which turns on more of the `windows` crate and nothing
  else. `media` stays banned.
- **Windows N.** Those editions have no `mfplat.dll`, and a program that imports it doesn't start.
  `video/mf.rs` loads it by name for the first video, so there only the video fails, with an error.

### The card in chat

```mermaid
flowchart LR
    M["the person's message"] -->|"ClipPath::in_message"| C["card: name, Play video"]
    C -->|press| O["ClipPath::open, off the UI thread"]
    O -->|checked file| P["the one Player"]
    O -->|why not| L["a line on the card"]
    P --> V["video_file and our controls"]
```

- **Which messages.** The first full path to an `.mp4` in the person's own message, in quotes or bare
  (`shell-core::clip`). A network path, a device path, a web address, a relative path and one through
  `..` show no card, and neither does a path in an answer. The model gets the same text as before, and
  `ClipPath`'s `Debug` leaves the path out.
- **A model's words in the person's turn.** An
  [ask about a drawing's part](runs.md#asking-about-a-part) is stored as a user turn but quotes the
  part's label, its description and the drawing's text, all written by the model. So only a turn the
  store marks as typed or spoken (`PageEvent::written`) shows a card. A turn stored before that mark
  existed shows none.
- **Nothing before the press.** The card doesn't look at the file, or even at whether it is there.
- **The checks at the press** (`shell-core::platform::clip`). The folders are looked at from the root
  down, and a linked one, a junction too, is refused before anything in it is looked at. Windows
  keeps each one open until the file is, so it can't be renamed to put a link in its place. OneDrive's
  mark on a synced folder isn't a link, so a synced file plays when its content is on the device. An
  online-only one is refused, not fetched. Windows is asked what the drive letter stands for before
  the drive is looked at, since looking at a mapped drive could sign in to its server; only a local
  disk volume passes. The open file must then still be where its path says. On the Mac each folder's
  volume must be local and its listing here, and the open itself refuses a link anywhere on the path
  (`O_NOFOLLOW_ANY`, from macOS 11). The Mac doesn't keep the folders open, so one swapped for a link
  between the look and the open could be looked into, but nothing in it is opened.
- **One player.** `shell-core::clip::Player` has room for one play. Starting another ends it, and a
  file or an event that comes late for an ended play is dropped. The view mounts the video only while
  its play lasts, so ending the play closes the file. Until then
  Windows won't let the file be deleted, renamed or saved over.
- **In one host.** The panel and the window share the player, and the one that is left keeps its rows
  and hides late. So a card mounts and ends only the play it started (`clip::Own`). Otherwise the sound
  came twice, and a window's late hiding could stop the video just started in the other.
- **What ends it.** The video's end, its card scrolled fully out of sight (looked at 150 ms after a
  scroll, as a diagram's is), its window hiding (the Mac's Hide too; losing the focus or being covered
  isn't hiding), another thread, Clear chat, Delete everything, and sending a message, which lays the
  list out anew. Coming back shows the card, and playing takes a new press.
- **Expand** stands after the time once the video has loaded, and Close takes its place while the video
  is over the chat. A dialog is a view of its own, and a video can't move into one without a new
  player. So the card itself takes a fixed place over the panel or window (`position: fixed`), with the
  chat dimmed behind it: the backend moves the card's view, and the player keeps its place and its
  file. The message keeps the card's room, so the chat doesn't move. Its usual fill is see-through, so
  over the chat it takes a question's, `popover`.
- **Nothing behind it is reached.** The card is mounted beside the host's content while it is
  expanded, and the host disables that content and hides it from screen readers
  (`Conversation::covered`), as a dialog's window would. The move takes the system's focus from the
  card, so Expand and Close hand it back to the button. As for a picture, the system scrolls that
  button up to 16 points clear of the list's edge. Where the button isn't wholly in view once the card
  is back, the message box takes the focus instead, so the chat stays where it is.
- **It goes back** on Close, Esc or a press beside it, with the visit it was opened in, and when its
  play ends. `Chat::expanded` tells the pump, as for a [picture](#diagram-pictures). The chat can move
  on under it, so going back is looked at as a scroll is, and a card out of sight then stops.
- **Its message can go.** The list keeps the row that holds an open overlay, wherever it scrolls. The
  history keeps the newest 200 messages, and once it drops the video's the card goes back whole: the
  video stops, the chat is uncovered and the message box takes the focus.
- **The chat's keys.** The system gives the list its keys from a card in its rows, wherever that is
  drawn. While a picture or a video is over the chat, the list acts on neither them nor the wheel
  (`List::hears`).
- **Talking.** The talk keys going down pause it, and it doesn't start again by itself.
- **Controls.** One button through every state, so a press never takes the focus from under the
  keyboard, then a seek bar and the time. An arrow key moves the bar by a hundredth of the video. They
  are ours on both systems: the backends' own bars can't be reached by keyboard on Windows and tell
  the shell of no pause.
- **They stay in view.** A press on Play makes the card taller, and again if the picture's own shape is
  taller than the 16:9 it opens with, or adds a line saying why nothing plays. The list scrolls just
  far enough to show what is under the picture, as it does for a diagram's pressed button
  (`List::pressed`, `List::keep_in_view`). The picture's shape comes later, so the same press stands
  for it only while nothing has moved the list since (`List::pressed_still`). Where the end of the
  video takes the seek bar away, the focus in it goes to Play, unless another control took it first
  (`ui::focus::hand_on_focus`).

### The risk

The system's decoders run in the shell's process with the user's rights, and they are
large native code reading a file someone else may have made. A bug in one could crash Kumochi or
run code in it. What limits that: a person chose the file and pressed Play, the format is one, the
decoders are the system's own and get its updates, and on Windows a third-party reader or decoder the
user installed for these formats may be used as in any other player. Moving playback into a contained
process would need its own window and sound path.

## The NativeShell pin

The framework is consumed from upstream, `github.com/longbridge/nsh`, at one pinned revision:
NativeShell v0.9.0, `24aaed6cad66d4456cbaae5145694dd9c1aafae0`. Five of its packages are carried
patched under `vendor/` (below). The pin is written in three `[workspace.dependencies]` entries
in the root `Cargo.toml`, `nsh-core`, the Windows backend `nsh-platform-windows` and `nsh-base`, for the theme, with the
same revision; the backend's and `nsh-base`'s default features are off, and the update and
network features are banned (above). `deny.toml` allows that one git source.

The shared vendored Core tracks each Rust window opening separately from its public ID.
`open_window` still focuses an existing opening with that ID. Closing retires only the
opening that issued the ref, so a repeat close cannot remove its replacement. An imperative
opening cancelled before its row is made releases its detached owner without mounting content;
after the row is made, row cleanup releases that owner. A later opening can reuse the public
ID without reusing that row or its queued requests. A close-press subscription belongs to the
caller and stops receiving presses when the opening's signals are disposed. These are Core
lifecycle guarantees on Windows and macOS, not proof that either native host has finished
tearing down its window.

A fourth entry, the macOS backend `nsh-platform-macos`, is at the same revision with its default
features off and `shader` on. It's a macOS dependency: the Mac backend runs its `run_app`, and the
Mac's tests lay out text with Core Text (`platform::TextEngine`, the platform's engine in headless
tests on Windows and macOS). `deny.toml` bans its `updater`,
`websocket`, `dev`, `js`, `zlib` and `crypto`. Unlike the Windows backend, it has no `net`,
`webview`, `video` or `media` features: its URL-loading, web view and media code is always compiled. A
remote image or web view is refused only by the capabilities the root declares, which grant no
network host, so keep them that way. It's carried under `vendor/` too (below). Its patch
runs the backend's four SVG image tests only with the `svg` feature, as the Windows backend's are.

The backend enables `dx12-shader-recovery` for Kumo. It implies `shader` and requires the
removal-safe wgpu-core used by the drawing renderer (see [render.md](render.md#the-carried-wgpu-core)).
An ordinary build with `shader` alone does not opt into automatic teardown and replacement.
Direct3D 12 opened no new device on an adapter while the process's own removed device on it
lived, and a driver reset removes that one. So a replacement opens only after every view has let
go of the lost device (`Surface::lose_shader`) and the recovery worker has dropped it
(`Renderer::replace_dx12`). Then the worker waits up to two seconds for the adapter to be offered
again: some references outlive that drop, and which ones is not shown yet. The shared textures
and fence a frame went to keep the device as well. `Surfaces::drop` keeps them, since a removed
fence proves neither side at rest, and the worker releases them (`release_retired`) once the
removed device's queue is waited for: before each look for the adapter, so a set another
surface retires late can't keep it from offering a device, and once more when it stops looking,
whether it found the adapter, gave up or couldn't load the system runtime. A set retired after
that last drain stays until exit, since recovery is one-shot. Nothing waits for the
window's device: it holds its own opened copies, as on every resize, and its copy of a removed
fence reads the maximum at once. The worker holds the lost device's instance, and with it
`d3d12.dll`, across those releases: a set's slots can hold the last wgpu context that keeps the
DLL loaded, and the set's raw fence, released after them, calls into it. Without the instance
the release faults in `D3D12Core.dll`.

The engine's patch also pins the shader renderer's Direct3D 12 compiler to Windows' FXC
(`d3dcompiler_47.dll`). Every instance it opens, the first device's, a recovery replacement's and
the GPU views' (which Kumochi doesn't mount), comes from one descriptor (`shader_instance_descriptor`). wgpu's default, `Auto`, takes DXC
whenever a `dxcompiler.dll` is on the DLL search path (a Windows SDK's folder on PATH holds one),
so the machine chose the compiler, and one that loaded but failed stopped Direct3D 12 from
starting. FXC needs nothing installed beside the app; DXC's NCSA licence is outside `deny.toml`'s list. Other back ends
ignore the setting. The drawing renderer pins the same compiler ([render.md](render.md#drawing-with-the-gpu)).

`nsh-core` validates each shader with Naga and reads its uniform layout, inputs and use of time
before returning it. The patch keeps Naga's module and validation data only with the `glsl`
feature: the GLSL writer needs both later. Windows and macOS build pipelines from the saved WGSL,
including after device loss. Neither needs the compiler's copy of the program.

The engine's patch also makes the shader device's request smaller on Direct3D 12
(`Renderer::request_device`). The reference machine's driver charges every Direct3D 12 heap to the
process's private bytes in full, however little the heap holds, so two of the request's sizes cost
more than the data behind them:

- **Memory blocks.** wgpu places small buffers and textures in shared blocks. Upstream asks for
  `MemoryHints::MemoryUsage`, whose device-memory blocks start at 8 MiB, and the device's first
  512 KiB buffer took one. The patch asks for 4 MiB blocks (`MemoryHints::Manual`, still growing to
  64 MiB), the smallest wgpu accepts. Host-memory blocks are 4 MiB either way.
- **Descriptor heap.** `max_non_sampler_bindings` is 4,096 where upstream asks for 65,536.
  Direct3D 12 makes a shader-visible heap that deep when the device opens. A shader view holds one
  bind group, which takes at most 7 of its entries (two uniform buffers, four pictures and the
  sampler's index buffer; Kumo's shader has no pictures and takes 2), and Kumochi mounts fewer
  than ten shader views at a time. wgpu treats a full heap as out of memory and the device is
  lost, so a change that mounts shader views by the hundred raises this first.

With both, and with Kumo's cloud shaded, the release Gate shell's private bytes on the reference
machine went from about 155.5 MB to between 147.2 and 148.3 MB with the peek open, and from 165.3
to 158.8 MB with Chat open (27 December 2026, 40-second runs, three per state with the patch and
one or two without). The brain and both workers add 10 MB, so the whole tree read 157 to 158 MB
and 169 MB. When the computer is busy the shader can miss its wait and the cloud stays plain,
which reads about 6 MB lower. About 10 MB of the device's cost remains that its data doesn't
explain: that 512 KiB buffer still takes a whole 4 MiB device block and 64 KiB of staging a whole
4 MiB host block. Going lower would mean changing wgpu-hal's allocator. The memory limits on the
reference machine are set with that in mind, both for the shaded cloud: 160 MB of private bytes
with the peek open and 170 MB with Chat open, over the shell, the brain and both workers
(OSC-2098). A machine whose driver charges only what a heap uses needs neither change and loses
nothing by them.

On Windows the shader renderer is built with Direct3D 12 and OpenGL only. It asks Direct3D 12
alone first, then Direct3D 12 and OpenGL together (`backend_order`). That second request picks
one adapter, and a non-CPU OpenGL adapter ranks ahead of WARP, so a machine whose only Direct3D
12 adapter is WARP (Haswell's integrated GPUs, many virtual machines) can still draw on its GPU
when its OpenGL driver works. Nothing retries another adapter after that pick, and a device it
refuses leaves shaders unavailable. Vulkan is left out to keep the download small (OSC-1695).
The trade-off: a machine where Vulkan used to be chosen and work, with no hardware Direct3D 12
adapter, now gets OpenGL if its device opens, else Kumo's plain pose; WARP draws only when it
is the adapter picked. The
engine's patch moves `vulkan` to a non-Windows dependency table, and `vendor/nsh-gpu` (the
published 0.9.0 with its `patch.diff`) asks wgpu for no back ends itself, which would otherwise
turn Vulkan back on. Other systems keep it.

On the Direct3D 12 path the pipeline worker can [reuse FXC output](render.md#the-carried-wgpu-hal)
from an earlier device or run. It opens a cache job only on that worker, never on the inline
fallback. The shell admits the profile on an ordinary settings snapshot and revokes it before
asking for an erase. A scoped Gate run uses its own launch folder and skips this cache.

The Windows backend's patch reports the system's color scheme in the environment while the app
forces Day or Dusk, as the field's contract says, and resolves the app's appearance only for what it
draws itself (`system::dark`: the title bar, menus, the root's background, web views). Upstream
reported the forced scheme, so the core and `colorScheme()`, which resolve the app's over it,
took it for the system's. Returning to Match system then committed in the old look until the
backend's next report, a round trip through the engine thread that a `WM_PAINT` can beat (OSC-924).
An appearance change alone now leaves the environment as it is and re-themes the backend's own
parts (`environment_applied`). The macOS backend's patch keeps the same contract (OSC-1758): its
environment reads the application's effective appearance, not the root view's, which the app's
look forces, and observes it by key-value observing, since a forced root hears no system change.
Its `system::dark` colors the surface's background and the navigation backdrops, which a look
change re-colors, and the scroll indicators, which take the look when they next show. The Linux, GPUI and terminal backends upstream still report the forced scheme.
Upstreaming caveats: an embedder that forces a look only through `AppOptions::appearance`, with a
root that never sets one, now gets the backend's chrome in that look and its components in the
system's; on the Mac, an embedded `AppView` takes its host application's appearance as the
system's, not its host window's. Kumochi sets the look through the engine in its own windows, so it
never takes either path.

The Windows backend's patch also releases an idle shader device. Upstream keeps a surface's
device from its first shader mount until the window closes, with a hot driver thread at rest.
Once a device is open, a UI-thread timer checks it every 60 s (`SHADER_IDLE_MS`). When no view,
transition or reader held it at two checks in a row and none took it in between, so it has been idle
for at least a minute, the surface drops it on a thread of its own and goes back to unopened. The
next shader mount opens a new one through the usual `Renderer::open`. A device that is opening,
recovering or lost is never released, and neither is any device once the process has spent its
DX12 recovery admission, so a replacement is never thrown away. A healthy device's drop proves its
queue finished and runs no lost callback, so a release leaves the admission fresh.

Known limit: the carried wgpu-core's `Queue::drop` runs the lost callback when it can't prove the
queue finished. A device removed in the few milliseconds between the UI-thread check and the
release thread's fence read therefore spends the process's one recovery with no renderer left to
replace, and Kumo stays plain for the rest of the session.

The engine's patch also reuses a shader view's staging memory. Upstream writes a frame's
built-ins and uniforms with `Queue::write_buffer`, for which wgpu makes a staging buffer and frees
it later: on Windows, a D3D12 buffer made and freed twice a frame. Each view keeps a few mapped
buffers instead (`frames::Uploads`). On the reference machine with Kumo working uncapped at 144 Hz,
that took the UI thread from 0.69 to 0.64 ms of CPU per frame and the shell from 11.1% to 10.4% of a
core (median of six interleaved pairs); at 72 frames, 0.86 to 0.81 ms per frame. A
frame fills a free one, its own commands copy from it ahead of the draw, and its encoder maps it
again once those commands ran (`map_buffer_on_submit`), so there are at most about as many as
frames on their way (one for Kumo on the reference machine). A buffer that can't be made is mapped with an error rather than a panic,
and the frame then copies nothing, so the next frame tries again. Only what changed
since the last frame is copied, and a program that reads no clock (`Shader::animated`, which sees
only a direct `nsh.time` read) sees `nsh.time` as 0, so Kumo's built-ins are copied only when its
size or scale changes.

The Windows compositor still supplies ticks via `DwmFlush`. When only the animation
graph needs a frame and all its drivers request a frame rate, the surface samples the graph
at the highest requested rate instead of stepping and writing it on every compositor tick.
A tick can sample slightly early (up to half the observed tick spacing, capped at 3 ms)
so dispatch jitter does not turn a 24 Hz float on a 144 Hz display into alternating
short and long gaps. Late ticks do not trigger catch-up frames and pausing clears the phase.
Uncapped drivers, native frame clients, explicit frame requests, FPS diagnostics and the
test agent still take every tick; engine batches and deadline timers bypass the gate.
Windows treats every native frame client as uncapped. The macOS display link can also honor
rate requests from keyframe frame callbacks and treats queued batches as uncapped.
A compositor tick still takes a graph deadline that is due rather than making completion
wait for the next sample or the late fallback timer. The shared graph carries the previous
sample time through retargets, so repeated starts between samples do not stall a value.

A window's size reaches the core as `Core::set_root_size`, not `set_viewport`. Upstream, only
`set_viewport` counted as a resize, so a window resized in one step took no resize anchors. A
scroll view then kept an offset its grown viewport no longer had, because no backend clamped on a
frame change. Welcome's Ready page showed this on the Mac after its tour scrolled it (OSC-1869).
The `nsh-core` patch makes a root size change a resize too. One core hosts every window, so the
layout that follows covers the scrolled plain vertical scroll views of every window, not only the
resized one. Each one with a visible in-flow view to anchor on keeps that view in place and is
clamped to its content. A window drag already got this from its second step.

A resize isn't the only way a viewport changes height: a page that hides and shows again gives its
scroll views no height and then their old one. Upstream, both backends brought a resting offset back
within its range only when the content's size changed, so a footer scrolled to its end while hidden
came back with its box scrolled out of view (OSC-1942). With the patches, `scroll::resized` applies
the same rule when a scroll view's own frame changes size: an offset past the end goes back to it on
the next frame, after the rest of the batch. An offset within the range doesn't move, so a reader
stays in place while a page hides and returns. The Mac case opens a small window, so it's a
main-thread target: `cargo test -p nsh-platform-macos --test scroll_range`.

Upstream, a control that gets the focus is scrolled to within 16 points of its scroll view's edge,
even where a bar floats over that edge. With the patches, both backends keep it clear of the view's
`scrollbar_inset` too (`scroll::clear_of_bars`), so Chat's Latest never covers what Tab reaches.

Upstream, that scroll also keeps the end it first worked out. Rows built on the way can change
height, and the list then moves the running scroll with its rows, away from the control: Shift+Tab to
an older answer's Copy code stopped with the button out of view (OSC-1967). With the patches, the
scroll remembers what it shows and looks for it again on each frame (`scroll::reveal_again`), so it
ends with the whole control in view. Any other scroll of that view ends this one and is left alone.

A control more than a screen away in a scroll view may not be built, and a command such as a focus
builds it. Upstream, the command goes out before the new view's events and settings, and both
backends refuse to focus a view that isn't a Tab stop yet: the question on a task card scrolled out
of sight opened without the keyboard (OSC-1972). With the patch, the view's events and settings go
out first.

`nsh-core`, `nsh-engine`, `nsh-gpu`, `nsh-platform-windows` and `nsh-platform-macos` are carried under
`vendor/`. Their published 0.9.0 packages identify source revision `82eb033`, whose sources of these
five packages are
identical to the `24aaed6c` tag. Each `patch.diff` records the
changes from that package, including restoring its NativeShell sibling dependencies to the
same git revision. The root patches the existing `longbridge/nsh` source rather than adding
a fork. `cargo xtask check-vendor` checks the resolved paths and patch records. On an
upgrade, re-vendor the packages and their Apache licence, then reapply or retire the patches.

The Windows UI dispatcher carries Apache-2.0 code from
[NativeShell #8146](https://github.com/longbridge/nsh/pull/8146), commit
`692120a6a4797e39db77914f115ef2df8d175f1a`. Work stays in an owned FIFO for each
dispatcher window; its messages carry only a wake, and callbacks run after the queue lock is released.

The Windows shell opts into `AppOptions::prepare_graphics`. After single-instance admission,
one worker tries Direct3D 11 hardware, then WARP, each with video support and then without.
The device is thread-safe; no immediate context crosses threads. The worker sends the device
to a channel owned by the UI thread and posts a wake. Only that thread creates Direct2D and
window resources. It never waits for or races the worker with another creation. An early quit
drops the receiver, a stale generation or removed device is rejected, and loss after adoption
uses the usual cache invalidation. A paint missed while waiting is requested again for visible
windows. Welcome and Settings wait to paint before showing; if preparation fails, their first
paint uses the usual lazy creation path. A window opening hidden doesn't wait for the device
or force a dock frame.

Both native Tab walkers use mounted views. A bounded scrolling form must keep its offscreen
controls mounted so Tab or Shift+Tab can reach them before native focus scrolls them into view.
Welcome, both Settings columns, confirmation and erase recovery, and the drawing dismissal choices
use the Rust-only `Scroll::keep_content_mounted`. The Settings section tabs scroll independently
of the form so the selected tab and its focus ring can be revealed even at large text sizes.
Confirmation bodies take a keyboard stop only while their copy overflows; Cancel still takes
initial focus and both buttons stay outside the scroll. On Windows, a focused scroll view gets
its scroll keys on its own axis before the pointer fallback; native text fields keep their keys.
The scroll window still clips painting and hit testing, and hidden or disabled controls still
take no Tab stop. The setting applies to one viewport: an outer culling walk doesn't enter
a newly mounted retained scroll, and retaining an outer form doesn't keep an ordinary inner list.
Chat history, Tasks and the model picker list keep their existing culling or virtualization.
Upstream `58f2f641` still culls these
views before building the native Tab order; the opt-out is recorded in the `nsh-core` patch.

`WindowState::covered` is Kumochi's addition to `nsh-core`, set by `nsh-platform-macos` from the
window's own `occlusionState`; [Kumo](kumo.md) and the loading spinners rest by it. AppKit reports
some windows visible late or never, so one counts as covered only once it has been seen since it was
last ordered in. The Windows backend leaves it `false`.

A control's keyboard ring comes from `ui::control::focus_ring`: 2 points wide, 2 points off the
control, so the surface shows between them and the ring reads whatever the control's fill. The
message box draws its own, around the whole box. `nsh-core` draws a ring over its control instead
when an ancestor would clip it, and there a fill of the ring's own colour hides it. It used to
measure a control below the fold against the panel around the scroll view as if nothing scrolled,
so a filled control there lost its ring. With the patch, a panel that holds the scroll view's whole
viewport cuts no ring in it; one that cuts the viewport still measures as before. The content's own
edges still clip for good, so a scrolling form leaves `RING_REACH` around its controls. Mounted
tests focus the controls in Settings, its questions, Welcome, the drawing dismissal choices and
Tasks' two text fields, and fail on a ring that isn't outside. While a contrast theme is on, the
Windows patch draws an outline in the theme's window text or window colour, whichever is at least as
dark as the app's own dark ring or as light as its light one. The app's surfaces keep their look
under the theme, so a weaker colour could vanish on them: with neither, the ring keeps its own.

A question (`ui::question`) takes its room from its own dialog, which the platform sizes to the
window it opens in: the dock or the pop-out. `window()` is only ever the dock's outer size. The
card is never wider than that room and leaves 16 points above and below it; past that its body
scrolls, so the title and both buttons stay in view.

A dialog that closes gives the focus back to the control it took it from. Escape closes one while
its own window handles the key, but a button has the app remove it, in the main window's turn.
Upstream's Windows backend looked for the control only in the window handling input, so **Cancel**
gave nothing back in the dock or the pop-out (OSC-1988). The patch remembers the control by its own
window and gives the focus back there once that window is the active one, no other dialog covers the
control and nothing in that window took the focus meanwhile (`Nav::give_back`). The backend reports
one focus for all the windows, so a dialog that closes behind another window neither moves the
keyboard nor reports a focus until the person is back in its window.

For path-only file requests, the shared `EventPayload::FileRequest` formatter shows the request
ID, path count and failure status, never the paths or error text. `JsEvent` forwards to that
formatter; the waiting task still receives the original paths or error. Unsupported requests
have fixed messages on both desktops. Windows reports thread-start failure with a fixed warning
and logs only the HRESULT for open/save dialog failures.
This hardens diagnostics before delivery; it does not enable a picker or change `pick_files`.

`nsh-core` also has an `element::pick_paths_for` request for one file or several, with a title and
file types of its own. It requires
the render-captured window and a separate, per-engine backend (`Core::set_pick_backend`, which a
platform reaches through `EngineControl::set_pick_backend`). Windows and macOS register one as
each engine starts. The shell asks only for attached images ("The box's images").
Ordinary file-dialog support does not opt in, and refusal never opens a fallback.
Copies of `FileRequest::OwnedOpen` share one start right. Cancellation before claim rules
out a start even if a batch is lost. After claim it requests closure; only the running
owner can acknowledge cleanup. Losing that owner leaves the request unretired.

An empty root file event wakes the waiter. The paths stay on the ticket until the unique
future takes them or cancellation discards them, even after native retirement. The ticket keeps
only fixed errors, never backend diagnostics. The mounted window tracks choices through
transfer, independently of the wake slot. Detaching it or an ancestor, disposing the render
owner or dropping the waiter revokes an unclaimed choice. A choice transfers only while the
window's render owner and every owner above it are live, so no cleanup can take one while the
window or an enclosing branch is being disposed. Closing a window revokes every pending choice
before it runs any close callback, so one callback cannot start a sibling; if one panics, the
remaining closes are skipped but every waiter is still woken. The waiter is armed before the
host is notified, so an unwinding notifier still revokes the request. A detached window stays
closed to new requests even if it is attached again. Window records drop before the
reactive graph, so shutdown requests closure outside graph teardown. A caller must keep the same
control through cleanup and result disposal or transfer: retirement alone does not prove
disposal. No file is read and no attachment is authorized by this request.

On Windows (`file_requests::pick_owned`) the dialog runs on a thread of its own, over the exact
window that asked. Just before it shows, the thread checks that the window is still its thread's and
that the choice wasn't revoked, as closing the window does, and answers as cancelled otherwise. A
window that closes in the instant after that check is an accepted limit. The dialog is modal and
Kumochi never closes it from outside: the close step a ticket registers does nothing here, and a
choice revoked while the dialog is up is dropped when it returns. So a caller keeps the window alive
while it waits. Quitting doesn't wait for the thread. The picked file isn't added to Windows' recent files. A failed dialog logs its HRESULT
only: `with_com` turns an error into its code before the apartment closes, since the error can hold a
COM object. COM is uninitialized by a guard, so a panic can't skip it, and the ticket is acknowledged
only after the dialog is released.

On macOS `file_requests::pick_owned` shows an `NSOpenPanel` sheet on the requesting
window only. A missing or hidden owner or an existing sheet means refusal, not another window.
It disables alias resolution, automatic iCloud downloads and conflict resolution. Only a local
file URL can give a path. On both systems a chosen file that gives none fails the whole choice, so none
is left out unsaid. Kumochi's picker code doesn't read the file or save a last folder.
[AppKit runs the panel separately](https://developer.apple.com/documentation/appkit/nsopenpanel)
and can [remember folders in user defaults](https://developer.apple.com/documentation/appkit/nssavepanel/identifier).
We set no panel identifier. Apple doesn't specify the defaults domain or keys for this case.
Copies with the same bundle ID share app preferences. Delete everything doesn't clear them.

Switching apps doesn't dismiss Chat while it has a sheet. Hiding or closing the owner, stopping
the surface or revoking the pick asks the main thread to end the sheet with Cancel. A late choice
is discarded. The handler reads a valid choice before ordering the sheet out. If the sheet is
still attached, the request stays live and the main queue checks again on its next turn.
Another close can try again. A close that finds the sheet already gone, even without a reply
from AppKit, retires the pick as cancelled and runs the pending window action. Showing the
owner again cancels a pending hide, not a close.
If AppKit ignores the request, Chat stays on screen so the person can dismiss the sheet and
reopen Chat; Quit doesn't wait for completion.

With NativeShell's pinned gallery font under `examples/gallery/fonts/`,
`cargo test -p nsh-platform-macos --lib -- file_requests::tests panels::tests` checks dismissal,
late answers, pending window actions and URL conversion without showing a panel.

Kumochi reads the file at the chosen path when it opens it, so a file replaced between the
click and that moment is the one attached.

In the runs on Windows Server 2025 and with OneDrive on Windows 11, the file window fetched an
online-only file itself and answered once it was on the device; in the former a stopped or failed
download gave no path. That isn't promised for every provider, so `picked::open` still refuses a file
whose content isn't here.

Ordinary workspace tests don't run the vendored core and engine tests. CI runs their library
tests only for changes under `vendor/`, in a disposable NativeShell source tree at the pin.
It verifies that the recorded patches reproduce the vendored source and unit ledgers.
The source tree supplies the gallery and compatibility fonts, engine example apps, and the
Android `Native.java` event table. This checks the real Java codes against every Rust kind
without building Android. To also run the engine integration target, use the commands below.
Keep the source-tree manifests and licence: the recorded manifest and licence changes are
against the published packages, not the source tree. With `nsh_src` set to the absolute path
of the clean pinned tree, run from Kumochi's root:

```sh
for crate in nsh-core nsh-engine nsh-gpu nsh-platform-macos nsh-platform-windows; do
    git -C "$nsh_src" apply --directory="crates/$crate" \
        --exclude='*/Cargo.toml' --exclude='*/LICENSE-APACHE' "$PWD/vendor/$crate/patch.diff" || exit 1
done
cargo test --locked --manifest-path "$nsh_src/Cargo.toml" -p nsh-core -p nsh-engine \
    --features nsh-core/shader --lib
cargo test --locked --manifest-path "$nsh_src/Cargo.toml" -p nsh-engine \
    --features websocket --test engine
```

The macOS backend activates the app before one of its windows comes front, unless the app is
already in front: `focus()` takes the keyboard, and `show()` asks macOS for it. Upstream took
`NSApp.isActive` to mean in front, but it is also true while a panel that does not activate the
app (the dock card) has the keyboard and another app is in front. So Open as window from the card
made the pop-out key without ever activating Kumochi, and the keyboard went back to the other app
as the card hid (OSC-1868). The patch skips activation only when the app is active and also the
workspace's frontmost app. It applies to `focus()`, to `show()` (which now asks in that state too),
and to an open or save panel or alert shown alone.

The macOS backend focuses an `autoFocus` input mounted by a batch at the end of that batch, in the
same main-thread turn. Upstream waited for the next draw. That left the old field first responder
for a frame, so keys typed right after a box switch went to a field the engine no longer had
(OSC-1875). An input not yet in a window, or inside an anchored overlay (its panel takes the view
after the batch), still waits for a draw, and a secret field keeps its own deferred focus. Before a typing key, or Space while a text field has the keyboard, the key
monitor drains what the engine sent and applies every batch that waits for a frame, in order, so
the key lands where they leave the focus. If those batches moved the keyboard to a control, that
Space (with its release and repeats) is dropped, so it never presses a control nobody has seen yet. It does this only when something waits. It skips Command and Control keys, keys during an
input method composition, keys while a secret field is focused (checked before the key's
characters are read), and keys that arrive inside a batch or a frame's callbacks. A key typed after
the engine has left a box but before it has sent the next batch still reaches the old field.

The macOS backend's `tray::under_item` (OSC-1468) places an ordinary unpositioned context menu
below the status window while the pointer is on it. That is not a deferred tray click: the
pointer can move during admission, and a status window's bottom need not be the menu bar's.
The Rust `nsh-core` patch adds a macOS-only `PopupTrayMenu` command (OSC-1740) using the same
menu handlers, icon checks, owner cancellation and close answer as a context menu. A surface's
binding changes when it acquires the item, not on a tooltip update. At dispatch the backend
checks ownership, that binding and the clicked point against the live window, so a replacement
in the same slot cannot inherit the click. It temporarily attaches the menu and restores the
current binding when tracking returns. A refusal still answers unpicked, but only tracking can
consume an app press. The backend also reports a secondary click on an item with no menu
of its own like a primary one (`tray::opens_menu`, OSC-1433); upstream sends it to that menu, so
Kumochi's item, which has none, never heard it. The patch also gives Chat the typed reader samples the Windows
backend sends (OSC-1672). The Mac backend has its own scroll engine, which only reported
offsets, so Chat never saw reading on the Mac: it kept following, and a window handoff or changed
rows restored to the end. Like the carried `nsh-core` engine, it now tells reader input (wheel,
trackpad and its glide, thumb, keys, selection autoscroll, release snaps and opted-in focus reveals) from commands,
clamps and zoom. A reader move on a viewport with a `reader_scope` sends its first visible marked
row and inset (`scroll::reader_sample`). A counted scroll command drops trackpad input not yet
shown, so End or Latest is never followed by an older reader move carrying the command's count.
`cargo test -p nsh-platform-macos --lib reader_input` and `--lib a_counted_command` check them. While a trackpad
holds a list pulled past an edge, the backend keeps the fingers' travel, 20 times the pull. A page
that lands there leaves the content within the list's limits, so the patch makes the next move go on
from what shows; upstream went on from that travel, and Chat jumped by up to 19 times the pull
(OSC-1978, `--lib a_page_landing`). The patch also drops the package's dev-dependencies, which only its integration tests
use, so Cargo runs its unit tests from the workspace. The tray tests run only on a Mac:
`cargo test -p nsh-platform-macos --lib tray::tests`. The patch also exports the backend's
`LoginItem`, which the core reaches only asynchronously and without its approval wait.

The macOS backend announces a text that changes in a live region. Upstream compared labels, but
VoiceOver reads a plain text's value, so its label is never set and no change was announced
(OSC-1949). `access::update` now compares what VoiceOver reads, and that is what it announces. A
text isn't announced as it first mounts, nor when it becomes empty. Kumochi keeps hidden windows
mounted, and the dock and the pop-out can both hold Settings, so a change is announced only from a
view that shows in a window on the screen (`access::is_on_screen`): not one ordered out, in the Dock
or of a hidden app. The window may be covered and needs no focus. An alert that appears is read as
before, whether or not its window is on the screen yet.

`tests/live_regions.rs` holds the cases, with two windows showing the same state. It stands in for
AppKit's `NSAccessibilityPostNotificationWithUserInfo`, so it hears each announcement where it leaves
the backend, not what VoiceOver speaks. Like `hidden_window_popups` it puts small windows on the
screen for a few seconds: `cargo test -p nsh-platform-macos --test live_regions`, which the macOS
workflow runs.

On macOS `NshView::set_content_frame` clips a retained text picture when its layer shrinks.
An old line can still reach the next paragraph from above the viewport or the next column
from the left. A frame change alone need not mark the text stale, and clearing the stale mark
only requests a redraw. Installing a matching raster or finishing a synchronous draw removes
the clip. If the same lines fit a narrower box, the mounter can remove it without repainting:
it checks after all changes in the batch have marked the text stale, requested a draw or
installed the new picture. During a window drag the frame can arrive after that check, so the
mounter checks again when it places the waiting view. Ordinary text scrolls without a clip.

The macOS patch also turns AppKit's own window animation off for each of the app's windows the
backend makes: the main one, and every normal window, dialog and panel (`window::own_ordering`,
OSC-1794). An overlay's own panel (`popup.rs`) keeps AppKit's default, which wasn't measured.
Kumochi draws the coming and going of the peek, the typing panel and the popout itself. Under
AppKit's default behaviour its animation ran as well, and while it ran the window server held the
main thread's layer commits back. That wait isn't the ordered window's alone: the frames it held
came after the panel or the popout had been ordered out, so they were the dock's. The rule
therefore covers every window, and Settings, the welcome window and the quit question, which
have no reveal of Kumochi's, now open and close with no motion on the Mac.

On a 120 Hz MacBook Pro display, over four launches of an optimized build before the change, the
largest gap between frames was 65 to 67 ms while the typing panel closed, 100 to 102 ms while a
window went back to the dock and 99 to 159 ms while a panel opened as a window. Over two launches
with the animation off they are 17 to 19 ms, 19 to 20 ms and 58 to 59 ms. What is left in the last
is the window's content's first frame, not the order (OSC-1800). No unit test holds this: AppKit
makes a window only on the main thread, where no test runs.

The macOS patch also keeps an overlay's panel off the screen while its window is off it
(OSC-1769). An anchored overlay shows in a panel of its own, a child window of the window it
belongs to (`popup.rs`). AppKit takes a window's child windows off the screen and brings them
back with it, so a panel that was open when its window hid or went to the Dock was never on the
screen alone. Upstream also ordered each new panel front as it opened. Beside a window that is
hidden or minimized, that put the panel on the screen by itself, which Kumochi met as two model
pickers at once, the pop-out's own and the hidden panel's (OSC-1766). `open` still attaches the
panel, and now orders it front only when its window is visible, which AppKit says of neither a
hidden nor a minimized one. The panel then shows when its window does, with nothing for the
backend to hear. The Windows backend already opened popups only for windows that are visible
and not minimized.

A view of such a panel that takes the focus while its window has no keyboard (off the screen, in
the Dock or behind another window) becomes the panel's first responder, but the panel doesn't
take the key window then (`make_first_responder`), so another window keeps the keyboard. When
the window became key again, AppKit gave the keyboard to the window, not to its panel, and the
field looked focused but took no typing until it was clicked (OSC-1820). While panels are open,
`popup.rs` now watches for windows becoming key, or coming back from the Dock as the key
window, and hands the keyboard to the panel that holds that window's focus once the panel is on
the screen (`hand_keyboard_over`). A window that had never been shown already worked: as it
first shows, AppKit makes its root view the first responder, and the panel ended up key (seen in
the test, not traced further).

`tests/hidden_window_popups.rs` holds the cases: a menu mounted in a window never shown, one
mounted in a minimized window, a window that hides or minimizes with its menu open, a menu
mounted while the whole app is hidden (Hide, then Unhide brings it back with its window), a window
of the app's own that reports the app's Hide while another covers it (`states_changed`), and a
field focused in a menu mounted in a hidden or minimized window while another window is key. That
other window keeps the keyboard until the field's window shows and becomes key, and then a key
the app hands out reaches the field with no click. It needs a real window, so it runs on the
process's main thread without libtest's harness and puts small windows on the screen for a few
seconds: `cargo test -p nsh-platform-macos --test hidden_window_popups`, which the macOS workflow
runs. The typing cases need the app in front, which a hosted runner refuses, so they run only
when named, on a Mac nobody is using: add `-- typing_hidden typing_minimized`.

The macOS patch implements `sensitive::Editors` for a single line. `Surface::new` installs the
main-thread handler; a ticket finds a mounted editor by node and process-wide epoch, not by
whichever window has focus. `text_input::sensitive` uses its own `NSView` responder in the
ordinary input pad. AppKit's shared field editor can keep undo, handle Services and read the
pasteboard before notifying a delegate; swapping a secure field for an ordinary field on reveal
would also expose the text to accessibility. This responder has no field editor, text input
client, drag source or undo history. It accepts keyboard characters directly and uses the core's
text boundaries for selection. Only an initial, unmodified Return or keypad Enter submits.
Opening and validating the menu never inspects the pasteboard. A bound editor emits the bare
Paste request only after the caller accepts the receipt. The context menu retains a one-use target, not the field:
changing the selection or leaving and returning to the editor invalidates its request. A fill replaces
the selected range only if the result fits `maxLength` in Unicode scalar values, then shows
bullets. UTF-16 offsets address the native selection, never the limit. Selection, word deletion
and the caret after a splice keep whole clusters. Lowering the limit does not truncate a draft
or prevent deleting from it.

The optional `bind_sensitive` associates a disabled field's observed ticket with its eye and
Submit buttons on the same surface and window, before editing is enabled. Both stay mounted
behind nonfocusable wrappers even when hidden. A click keeps the field's focus; the enabled
buttons themselves remain keyboard and accessibility stops. Disabling clears the draft; a field
already disabled keeps its empty ticket across presentation updates, so the first public
observation can be used for binding. The window, button and reverse
association are weak. The caller supplies the live window policy. Once bound, an unguarded
take, fill or reveal is refused. The adapter checks the actual visible key window, current
authority, epoch and operation permit. Insertion needs the field as first responder; Show needs
the field or its eye, never Submit. Show requires the pressed direction and exact acknowledged
epoch at the gesture and at completion, then the guarded reply path. A completed Hide on the
same bound eye masks and cancels a read locally even when selection advanced the epoch or the
caller refuses the intent. A stale Hide cannot become Show.

Submit checks availability before any pointer focus change and again on release. A rejected
down creates no press. A successful one keeps the field ticket from down; keyboard and
accessibility activation take it at acceptance. The button and the field's own Return or
Confirm publish that exact ticket to one private slot per binding before sending their usual
event. The event alone authorizes nothing. The slot's lease excludes another submission or
paste until the request finishes; a paste excludes submission from stamp capture through
queued delivery and the read. A later draft cannot be substituted. Taking checks the host,
not field focus, so the button can be reached by Tab. A scripted event or a connected test
agent (including attach) cannot invoke the bound clipboard stamp.
Leaving the eye also masks and retires the ticket, even without a blur listener. App resignation
and hiding mask independently of the key-window notification.

The binding's lifetime is distinct from key-window and responder checks. Before applying a
mount batch or running a main-thread request, the surface wipes and hides each revoked pad
and retires overlays that sampled it. Thus panel fade and consent coverage do not depend on
a later blur, successful guarded edit or node removal. Placement cannot unhide a revoked pad;
the drawing path checks lifetime and epoch again before drawing the line.

The draft lives in `SensitiveText`. Reveal draws the line with Core Text; it does **not** enable
dictation or give accessibility a value in this stage. The element stays a secure text field.
The OS's key events and temporary strings and glyphs used for drawing are outside the buffers
we can wipe. Losing focus hides the text; taking, clearing, cancelling and removing the input
empty it. Logical removal retires the responder and its tickets immediately, even if an ancestor
is animating out or the input pad is hosted above that ancestor. When a stack changes its top,
the outgoing screen can still move, but its sensitive pads and their layers hide before motion.
Any navigation shader that could have pictured the retiring field loses its output layer and
stops sampling or collecting frames. Navigation settles that motion immediately so a popped
page cannot obscure the new top. A returning page publishes its fresh empty, hidden draft
only after all changed stacks agree on their tops. Reattaching also starts a new epoch. This follows
mounted ancestry, not a portal hosted elsewhere. A sensitive input never becomes an ordinary
editor again.

The field accepts the first mouse click like its pad, then checks editing eligibility before
moving focus or the caret. Blur, keyboard dismissal or a newer accepted focus in the same
window cancels pending sensitive autofocus. An explicit focus request for a returning page
waits for stack reconciliation.
A held key belongs to one uninterrupted responder visit, independent of draft edits. After
responder, window or app focus loss, the monitor suppresses its repeats until release or a
fresh press. Run `cargo test -p nsh-platform-macos
--lib sensitive` with the pinned gallery font available under `examples/gallery/fonts/`. The
detached tests cover mounted transitions, focus intent, key routing and the paste selector,
not real window focus, displayed pixels, app-menu dispatch, VoiceOver or speech.

The `nsh-core` patch also carries a sensitive input (`Input::sensitive`, `nsh_core::sensitive`) for
the Anthropic key field. Windows and macOS install `sensitive::Editors`; until then,
`sensitive::supported()` stays false. Sensitivity is fixed for the mount. It makes
the input secure and clears any value it had. From then on the core keeps no value for it and
refuses `secure`, `value`, `defaultValue` and `Command::InsertText`. An insert queued before the
input turned sensitive is dropped too, and no attribute store keeps a `value` or `defaultValue` for
it: not the builder, in either order, nor a view reusing its node with an ordinary builder, nor a
binding's later runs (`Core::seal_attrs`), and an input turned sensitive after it was bound loses
the values the views kept for it. Every event passes `Core::seal_sensitive` before any listener hears
it: the engine asks for every native event, and `Core::component_event` asks for hosts that
dispatch without the engine. The seal is an allow-list. On a sensitive input it drops edits,
compositions, pastes and drops. A submit keeps only its count, a key event keeps only a named key
or the letter of a Ctrl or Cmd shortcut's fresh press (never with Alt or AltGr, never a release or
a repeat, whose modifiers can come after the letter) and no code, and any other event
passes only if it holds no string. On every node `SensitiveChange` carries exactly `filled`,
`shown`, a whole `epoch` and a whole `visit`. The visit identifies the editor across edits,
focus changes, takes and clears. `PasteRequest` carries nothing. The operations are
guarded `take_into`, `fill`, `show` and `clear`. Each runs in order on the main thread after the turn that asked
(`run_on_main_thread`). A fill that runs at or past its deadline, on that thread's clock, is refused as `Stale` before the
input changes. For a revocable operation, `sensitive::guarded(ticket, live)` checks the caller's
permit on that thread and passes it to the backend to check again at mutation, including the
deadline for a fill. A backend without the guarded method refuses the request; it never falls
back to an ordinary edit. Losing the permit must not prevent native masking or clearing.
A backend refuses any operation as `Stale` when the input's epoch moved on
since the app's `Ticket`. Epochs come from one process-wide counter, so a ticket can't match
another input or incarnation. With no editors installed, every operation answers `Unsupported`.
`take_into` writes untrimmed UTF-8 directly into the caller's storage. On Windows the
existing wiped UTF-16 read rejects unmatched surrogates; an open composition refuses the take.
On Mac the draft is UTF-8 and this responder doesn't support composition. Both recheck the
permit before emptying. Overflow consumes the draft with zero output. Failure before writing
leaves the destination alone; any failure after writing zeroes it. The caller wipes the
whole allocation on drop, including abandoned requests and late replies. Deleting the last
character remasks the next draft. An empty field refuses Show, including over saved dots.
The placeholder is accessibility help on Windows and a placeholder on Mac, never a value.
`SensitiveText` wipes its whole buffer on drop and prints `***`. The wipe (`sensitive::wipe`) is
hand-rolled with volatile writes and a fence, as `zeroize` does it, because a vendored manifest
can't add a dependency the vendored CI step would build. `pasteBehavior: request` asks a backend
to report a paste as `onPasteRequest`, with nothing read, so the app reads the clipboard through
its own bounded reader. The backends adopt it with their editors; until then they treat it as
`report`, whose text the seal drops. `ui::sensitive_tests` checks the seal in this repository's
CI. NativeShell's own checks need its fixtures, so they run in NativeShell's source tree at the pin
with the patches applied: `cargo test -p nsh-core --lib sensitive`, and
`cargo test -p nsh-engine --test engine sensitive`, set up as above. Android's `Native.java` stops at
`READY`, so `androids_event_codes_follow_the_kinds` leaves out the two appended kinds; upstreaming
them needs two lines there.

On Windows, creating a surface installs the sensitive editors on its UI thread. The field starts
empty and masked. A promotion discards any old composition and pending ordinary values. It also
replaces a GDI editor with DirectWrite, using a fallback face for GDI-only fonts. RichEdit
has undo, text services and spelling disabled. The adapter blocks IME input, value writes and
ordinary text reads. UI Automation reports a password even when revealed. Its Value pattern
returns `UIA_E_NOTSUPPORTED` for password reads, not a successful empty string. Sensitive fields
refuse replacement before conversion. Dictation and accessibility disclosure on reveal are not active.

The draft belongs to one visible native window root, not to the listener. Routed editing uses
the receiving root even when another window retains logical focus. First focus and autofocus
wait for admission; later focus, blur and removal supersede a pending request. Waiting inputs
do not reserve focus against an eligible sibling. Immediate and deferred autofocus both require
a shown root. The first live mount, a new listener and each
reattachment report fresh state
through `SensitiveChange`. Reordering within a root preserves the draft; moving to another clears it.
Edits, selection changes and blur invalidate tickets. `Submit` keeps focus; `BlurAndSubmit`
blurs first. Both publish a fresh masked ticket before the empty submit event. Neither sends an extra
Enter key press. Deactivating a window masks and invalidates all its fields, even unfocused
and already masked ones.
The first Escape leaves the field even if clearing fails; it does not dismiss the dialog.
Removal of the field or any ancestor, modal dismissal, a change of stack top, and window hide,
minimize or close retire the field synchronously, before any exit animation. A focused field
retained for a stack transition reports one blur after retirement; node removal stays quiet.
Navigation skips transition images of sensitive subtrees. A ticket requires a live editor and
no outstanding change or selection notification.
Promotion and clearing empty the undo buffer. If clearing fails, the editor and its cached
drawing are discarded, reporting an empty new visit to the admitted listener before losing
admission. The native buffer is then freed without a successful wipe. No draft is handed out
twice. Wiping app storage cannot erase OS input events, clipboard history, native glyphs,
revealed pixels, swap or process dumps.

Typing belongs to the backend alone. The contract is C1–C6 in `nsh_core::sensitive`, and
`sensitive::key_action` says what a key can be on each OS. On Windows, a key's removal decides
whose it is and its dispatch decides what it means:

```mermaid
sequenceDiagram
    participant Q as Thread queue
    participant H as WH_GETMESSAGE hook
    participant L as Message loop
    participant W as Window procedure
    Q->>H: WM_KEYDOWN removed
    H->>H: turn::claim stores one turn, id n
    H->>L: WM_NSH_FIELDKEY(n)
    L->>L: TranslateMessage ignores it
    L->>W: DispatchMessage
    W->>W: turn::take(n), translate, type or command
```

`turn::claim` runs before `TranslateMessage`. A held field key comes first, on any window of
the thread. Then a new key is the loop's while a menu or move/size loop runs. Otherwise only a
sensitive field focused in the receiving root, with no dialog over it, owns keys, and modifiers
and lock keys stay the system's. An owned key becomes `WM_NSH_FIELDKEY` with a fresh turn id, so
no character of it is ever queued. With no sensitive input on the thread, it leaves every key as
it was. One turn is stored at a time. The next key-down removal, a protected release's removal,
each focus change, a take or clear of the draft, a dialog and a loop's entry empty it, so a key
acts only in the dispatch right after its own removal. A press ends at its release's removal,
so a late release can't end a newer press of the same key; until then its repeats are the field's
and do nothing once its focus interval ends.

At dispatch the key's text comes from one `ToUnicodeEx` that changes no state, checked clean by
translating the layout's own Space with no keys held. Only when a dead key from elsewhere is
pending does a stateful Space with an empty key state spend it, twice at most, before the key is
translated again; if it won't clear, the key types nothing. Those Spaces are the only stateful
translation the backend makes. A dead key pressed in the field types nothing (D12, the owner's
call, reversible in `turn::dead_key_in_field`). Paste carries any character, including those a
layout reaches only through a dead key, such as `'` on US-International or `_` on Greek
Polytonic. Printable text with Ctrl held goes first, by virtual key, to the window's shortcuts,
the app's bindings, the menu's shortcuts and the field's own commands, never to a raw key
listener; AltGr text always types. A `VK_PACKET` unit is read at its removal, and a surrogate
pair across two packets types one character. Text goes in through the splice `fill` uses, whole
or not at all, while the field still owns the focus interval the key went down in, its input
method is detached and no paste is pending. Queued `WM_CHAR`s never reach a sensitive field.

A menu or move/size loop entered while another field key is held ends at once (`EndMenu`,
`WM_CANCELMODE`), so a repeat can't reach the loop's own translation. The loop count resets in
the outer message loop, so a missed exit notification can't keep it open. Binding a field
refuses on a thread without the hook. Copy and cut stay off even when shown.
The inline row shows a refusal even before `ReadyToSubmit`. If the link drops before
Commit, the row says it can't accept a key while offline. Once entry is usable again
on that visit, it says “Couldn’t verify this key. Try again.” once, without resending.
After Commit the saved state decides: an unknown save isn't a refusal, but the same
attempt can still report one after the saved key is read back. Replaying a request
doesn't restore a refusal that editing dismissed.
An alert or action sheet owns its window's keys and blocks covered sensitive menu actions.
Otherwise the focused sensitive field takes fresh Ctrl+V, Shift+Insert and plain Return
(main or keypad) before application shortcuts. Modified Return never submits a sensitive field.
Once the field or its covering alert or sheet consumes Paste or Return, even via a fallback
like Ctrl+Shift+V, the held key cannot repeat as a second command or a shortcut after dismissal
or modifier release. Paste on a sensitive or `pasteBehavior: request` field emits an empty
request, never a native text insertion or a submit. Building its menu never probes the clipboard.
Sensitive edit menus, including host commands for auxiliary windows, bind the field's root,
focus generation and selection ticket before posting, then recheck before tracking and on choice.
Only the posting window's matching wake can take the pending popup. An ordinary menu cannot
follow a field promoted to sensitive.

The Windows binding associates one empty read-only editor with distinct mounted eye
and Submit buttons in the same root. Either wrapper can initially be hidden; activation still
requires a visible, enabled control. Submit is not a member of the reveal focus pair.
The shell supplies the host check and a separate mount, visit and session lifetime. The panel
also needs its confirmed opening. A bound draft refuses unguarded fill and show.
`take_into` allows a submit button to own focus, fill requires the original focused selection,
and reveal requires focus in the pair. Each rechecks the caller's permit just before mutation.
Revocation retires the editor before the next batch or main-thread request; redraw also checks
the lifetime. The motion cache excludes subtrees containing a drawable sensitive editor so an
ancestor bitmap cannot replay a revoked reveal. Mask and erase don't depend on a request.

Only a native key or menu choice can ask the caller to capture a paste stamp and deadline.
Application menu commands and simulated keys carry no such authority. The editor
owns the selection lease; the caller owns the pending operation. A second paste and Return wait
for neither: they are ignored while it is pending. Edits, selection changes, cover, blur, Hide
and retirement invalidate the selection. Pointer down records the actual press target and
keeps the caret. Show requires the matching pressed state and acknowledged epoch before and
after focus handoff. A visible Hide masks immediately even if a selection change is still
awaiting acknowledgment. Accessibility reports a local Hide as handled without sending a
duplicate press. A stale gesture never sends a new intent or reverses direction.

Submit checks the host and pending work before the press can change focus. A refused down
cannot become a press on release. An admitted down keeps focus and records the exact draft
ticket and press generation. Only a completed press on that button at that ticket can submit.
Keyboard and accessibility activation check the ticket at acceptance. Return and Submit on a
shown draft mask synchronously, then publish the exact ticket from the mask notification.
A late Hide cannot invalidate that ticket. Each path publishes to the same one-use slot
before sending its usual event. A paste blocks submission from capture through the read;
a queued submission blocks a fresh paste and Show.

`Editor::with_text_wiped` reads UTF-16 into wiped scratch, never an ordinary text value.
`fill` checks editability, representability, and the Unicode scalar limit after replacing the
selection. Multiline fills accept LF, not CR, so the text round-trips. The adapter verifies
the whole native write and restores the prior draft and selection on failure. Lowering the
limit doesn't truncate a draft or block deletions. CI runs
`text_input::sensitive` and focused ordinary RichEdit checks with the pinned gallery fonts.

On Windows, deleting the last text marked with a language can leave its colour at RichEdit's
insertion point. Changing the host's default colour then misses the next letter. When the text
colour changes in an empty field, the Windows patch sets just that colour on the collapsed
selection too, without adding an undo step or changing the keyboard layout.

On Windows, changing text size need not change display scale. RichEdit keeps explicit formats
on existing runs and paragraphs even when its defaults change. The field compares the resolved
font size, letter spacing and line pitch as well as display scale, and reapplies changed metrics
to the draft after any composition ends. A one-line draft then fits again when text shrinks.
After reflow, the field restores the scroll offset. If the insertion point was in view, the
field scrolls just enough to reveal its line. This uses the character's position because
RichEdit can ignore a request to reveal the caret while Windows Settings has focus.
The field then limits the offset to where the last line meets the bottom of the box, because
RichEdit itself accepts any offset up to the text's height. It does both again when the layout
changes the box's size, which comes after the new text size.
Typing and moving the caret get the same limit: RichEdit follows the caret by whole lines, which
left part of a line empty under the draft in a box that doesn't hold a whole number of them.
On Windows, Tab and Shift+Tab select the text of a one-line field they reach, as Windows' dialogs
do. A field with several lines, such as the message box, keeps its caret and selection, so the next
letter doesn't replace the draft.
The Windows `a_draft_` tests type into a focused field and check existing text after a theme
switch, the typing position in a scrolled draft, a box filled to its last line after text or the
box changes size or as lines are typed, the final metrics after a simulated composition, and the
caret and selection after Tab leaves and returns.

The `nsh-core` patch adds `Input::stamped_value` (`Prop::StampedValue`, `nsh_core::StampedValue`),
for the message box's writes, and `Input::on_stamped_change` and `Input::on_stamped_submit`
(`nsh_core::StampedEdit`). The core
takes the value as `value`, and a new stamp always reaches the input, with the text the core holds,
in `MountItem::InputValue`'s `stamp`; a new input gets a non-zero stamp with its first value even
while its text is empty. The Windows and macOS backends keep the stamp of the last value the field
shows and report it in `EventPayload::Text`'s `stamp` with every edit and Enter. Both decide a value
by `nsh_core::ValueFate`: a value they apply, or whose text the field already shows, sets it, and one
they drop as stale (the user typed since the engine saw the field, or an input method's commit
changed the text) leaves it. A stale drop on
Windows no longer makes the field report its text again. So the message box can tell an edit made on
its newest write from one made on older text, and merge the older one (custody.md, "The write
handshake"). Plain values,
JS and sensitive inputs carry stamp 0. A sensitive input refuses it like `value`, and the Debug of
both types prints the length, the stamp and an edit's range, never the text, as does that of
`EventPayload::Text`, the event that carries an edit. `EventPayload::Text` and `StampedEdit` also carry
`splice`, the `InputSplice` an edit replaced in the text before it, for the box's clear
(custody.md, "What an edit replaced"). It is `None` wherever a field can't say, and a sensitive
input's sealed event never carries one. `InputSplice::then` joins two edits into the one range
that covers both. The Windows backend reports a range only when it is sure of it: for typing, a
paste, Backspace, Delete, a cut and a value set through UI Automation. RichEdit's selection
before the edit message, its caret after and the text's change in length say it
(`richedit::Typed`), so a letter typed over itself is reported though the text is the same, to
a field bound with a stamped value; a plain field hears of its text only when it changes. A
composition says `None`, since the field can't tell a commit from a cancel, and one that puts
the words back reports nothing. So do undo, redo, a drop, any other change no edit message made,
and edits that didn't follow one another before the field looked. Each look at the notes and each
app write drops what was noted, so nothing carries to the next edit. The app's own write is no
edit and reports nothing; one that matches the text already there drops an edit the field hadn't
reported before it takes the new stamp. The macOS backend keeps the same rule with the range its
editor is asked to replace (`shouldChangeTextInRange`): one edit of plain text since its last
report says it, a letter typed over itself included. A composition, committed or cancelled, an
undo, a redo, a second edit before a report, an edit the backend makes itself (one cut to
`maxLength`, `insert_text`) and a change that reached the text another way say `None`; the app's
own write is no edit, reports nothing and drops a range no edit followed. The core's tests, `stamp` in its library tests, run in
the pinned source tree with the patches applied, as above; the Windows backend's run in CI's
Windows text input step, the macOS one's in its `ime` target on a Mac.

For a conditional composer write, `StampedValue::stage` opts into `Input::on_input_write`.
If the input is offscreen and has no native view yet, its first mount carries the pending
stage and the edit count from when the write was requested.
The field either shows that exact stamp or rejects it; a value received during composition
is rejected after the final edit and composition end. The view can cancel a stage up to the
native claim, even when a mount or its result is in transit. Only the composer decides whether
to try again (custody.md, "The write handshake"). A late join includes an `InputSplice` in
UTF-16 units. Both native editors map the live selection through it as part of the same edit,
not in a later selection command. A join is one undoable edit; an ordinary replacement still
resets history so Undo cannot reach another draft. Unstaged fields do not request results.

The Windows and macOS backends' patches submit a field only on a fresh Return. Upstream submits on a
held key's repeats too, so one long press sent twice, or pressed a button that hands the focus to a
field and then submitted that field. A repeat that would submit is taken and does nothing; one that
breaks a line (Shift+Return, or a field that doesn't submit) still does.
`an_ordinary_held_return_submits_no_field_it_moves_to` holds both to it.

The `nsh-core` patch finishes a computation that a read earlier in its own run disposed, such as a
list letting a row go while one of the row's memos catches up (OSC-1727). Upstream stops that run
with `resume_unwind`, and Kumochi's release profile is `panic = "abort"`, so the shell ended there.
Now a signal or memo disposed while any run is on the stack keeps its slot, generation and last
value until the outermost run returns (`release_retired`), so the rest of the run reads what it
last saw. Roots and effects are still freed at once: a region's run makes its root again in the
slot the old one freed, where what was made under it finds the new one (`Graph::parent`). A memo
let go before it had a value computes once, untracked, on its first read. Probes (`try_get`,
`try_set`, `is_live`, element refs and animated values) already call such a node gone. `set` on
such a signal is dropped, while `update` stores its value, observed by no one. A run that replaces N rows peaks at about 2N slots until it returns.
App code the core calls outside any run (a listener, timer, task or method, through `caught`) holds
what it lets go the same way until it returns (`enter_hold`), so a listener that closes its own
view can still read the view's signals (OSC-1732); after it returns they are gone. A disposal
that starts while nothing runs holds until its cleanups have run, so a cleanup reads the signals and
memos its owner made wherever the disposal started: a window the OS closed, a recycled list cell
(OSC-1750). They are freed before the owner itself, so its slot is still the next one taken, and a
value's `Drop` run as they are freed finds no hold. The same
abort makes the component-failure display test-only in release: any other panic in a component
still ends the shell, and so would one inside `svg::guarded`, which Kumochi doesn't use for
untrusted SVG today. In an abort build, `guarded` now fails closed with `Error::Panicked`,
and the `svg` ban in `deny.toml` stays.

The core's patch also adds `ListLayout::follow_end_while`, `follow_end` as a bound setting that
`None` turns off. Upstream sets following only as a list is made, so Chat made its list again each
time the reader arrived at the end or left it, and the tasks that list's scope owned, such as Page
Up's measurement, were dropped (OSC-1735). Following also starts from the end a laid-out list has
when it is turned on, so a row growing in that commit is followed; upstream anchors at the grown
end and stays a line short. And a reported offset at either end of the range is taken as it is:
within its 2 pt rounding slack (`PIN_SLACK`) upstream keeps the core's own offset, so a reader's
last 2 pt to the end left the list 2 pt short of it, and a 1 pt threshold unmet.

When a row returns in its own spare cell, the list needs no new render. The core checks that
cell's current size against its last measurement. If it changed while out of view, the normal
measurement and anchoring pass runs again in the same batch. Otherwise Latest can stop at
the end of a partial answer even though the full answer is already drawn (OSC-1932).

The Windows backend's patch keeps the process's multithreaded apartment alive
(`CoIncrementMTAUsage`) once `richedit::lib` loads `msftedit.dll`. msftedit keeps COM objects
such as the spell checker for the whole process; without that hold, when the last apartment
ends COM unloads their DLLs while msftedit still uses them. The backend's three SVG image
tests run only with the `svg` feature, which Kumochi's build leaves off. Text on Windows is
greyscale-antialiased on every target since 0.9 (ClearType level 0), so the patch makes the
motion-cache text tests assert no colour fringes; upstream's versions skip that check on every
host. A file request whose worker thread can't start is answered failed at once
(`file_requests::answer_unstarted`); upstream only logs it, so Open folder's caller waited for
good and never showed its failure line. Of the vendored tests, CI runs this backend's graphics
startup (`gfx::startup_tests` and `app_window::tests::startup_`, including software device
handoff, first show and missed paints), reader
rows (`scroll::tests::reader`, below), its file requests, the focus a closing dialog gives back
(`a_dialog_the_app_closes`, `keyboard::tests::a_modal_`), the release of a closed window's text field
(`a_closed_windows_`), its backdrop placement reuse
(`render::tests::backdrop_placements_reuse`, which skips without Windows 11 and Direct3D), and when
a fill counts as settled (`shader::host::tests`). The rest run with
`cargo test -p nsh-platform-windows --lib`, with NativeShell's `examples/gallery` fonts and animations copied to `examples/gallery` at the
repository root.

A window of the app's own draws areas that lie close together as one box, when that adds at most
256 × 256 pixels (`BOXED` in `render.rs`). Direct2D clips to several areas through a layer, which
costs more time than it saves in a nearly empty window such as Kumo's puffs'.

A window with a DirectComposition tree draws only what changed unless its last frame placed a
composed item (a web view or a component's visual). Upstream draws such a window whole for as
long as the composition lives, and a transparent window's composition lives as long as the window.
The frame that first places an item may be partial, so it asks for a whole frame after it: what it
left outside the damage is in the base, under the item. The layers' swap chains, two
window-sized buffers each, go with the last composed item instead of staying until the window
hides. An item inside a subtree drawn with perspective is not shown, since a visual takes no
perspective, and starts no layer: upstream still started one, which the release would drop in the
frame that drew it. Shader views on their own visual (OSC-1683) build on this.

A fill shader in a see-through window of the app's own, such as Kumo's cloud in the dock, can
present its frames to a DirectComposition visual of its own (`shader/host.rs`). It does so once
it has kept drawing new frames in one place for 500 ms (`SETTLED`). A gap of 100 ms or more
between two frames starts the count again (`PAUSED`). Hosting makes a swap chain and a move
ends it, so a fill that only pauses on its way is drawn all the way, and so is one that rests and
changes for a moment now and then, as Kumo does on the open peek when he blinks or a pull begins.
The window composes the visual where the view is, as it would a web view, and a frame where only
the shader changed draws nothing of the window: no Direct2D pass, `EndDraw` or `Present1`. The
window's pass decides, from what it already knows: the fill draws nothing else (no content, children, border or overflow), its
frames have the placement's pixels, the clips around it are rectangles and it isn't turned,
no view reads what is behind it, and its frames are shared with the window's device. The main
window never hosts. A frame that finds it moved, resized or no longer eligible sends its frames
back to shared textures. The visual stays placed until one of them can be drawn, and that frame
drops it. A pass the window's frame draws offscreen (a filter, a perspective, a motion cache's
capture) can show no visual, so a fill it meets leaves the same way, its visual kept where the
window last placed it; a window holding a hosted fill is not motion-cached. Promoting draws a whole window frame that places the visual and still draws the
fill's shared frame under it. Only after that frame do the fill's frames go to the visual, and
the window frame after the visual shows one stops drawing the fill; a frame that finds the
visual already showing composes it without drawing. Acquiring a frame never waits: the renderer's
instance tells wgpu not to wait on the swap chain's latency waitable, and the view polls it
itself, skipping a frame while the last one is on its way. A visual that takes no swap chain at
its configuration (a refused one, a lost device) or fails to give a texture three frames in a
row is dropped, and the fill is drawn again; an opaque window never asks to host. Hiding or
closing the window, removing the layer and replacing the Direct3D 12 device end hosting at once:
the visual's content is cleared and committed before the surface goes, so a hidden dock holds no
swap chain. A fill whose window hid renders one frame to shared textures right away, collected as
it comes back into sight, so the window's first frame after the show draws it. Snapshots draw fills only from textures, so they miss a hosted one (a `shortcut:`
in `host.rs`). The hosting tests (`app_window/hosting_tests.rs`) need a GPU, so all of them are
`#[ignore]`d: each runs by name with `--ignored`, locally, not in CI, and fails rather than skips
without one. Some use nsh-engine's `test-support` hooks
(failing a visual's waits, opening and removing a Direct3D 12 device) and the display capture
behind the platform crate's `test-support` feature, which only shell-nsh's dev-dependency turns
on; a release build that turns them on stops at a `compile_error!`, so no shipped build has them.
Two fail a visual's waits three frames in a row and check that a promote whose window frame
never presented asks nothing, after proving the next frame presented. Two run on a desktop
nobody is using. One keeps a hosting window out of capture, as the dock is for a screen
hold, and checks that a display capture of its rectangle reads only a solid backdrop of its own
(the pixels stay in the test). The other removes the fill's device in a process of its own and
checks that hosting ends and resumes on the replacement.

The shared scroll owner distinguishes actual reader movement, including the continuation
of a wheel, drag or key animation, from scroll commands and layout clamps. On Windows and the
Mac a named viewport can opt in with `on_reader_scroll`. Its receipt carries the mounted host
id, viewport, offset, displacement and the leading visible cell's mounted row id, size
and signed inset. A recycled cell needs a named row at its outer view (or inside single-child
wrappers). Without a mounted, unambiguously placed row the receipt carries movement but no
row; it never consults a newer engine layout. Both backends find that row with the carried
`nsh-core` walk, `scroll::first_marked_row`, reading their views through its `ReaderCell` trait.
`scroll::check_reader_rows` holds the cases each backend's `reader_rows_pass_the_shared_cases`
runs on its own views; CI runs the Windows backend's (OSC-1715), and on a Mac
`cargo test -p nsh-platform-macos --lib reader_rows` runs the Mac backend's. The engine rejects an obsolete visit before
changing the viewport. The handler may measure the offset only when the engine installed it and
no newer command superseded it. If the current list's offset was installed but row geometry
was unavailable, or the sample's mapping or viewport size is stale, Chat measures the
viewport afresh instead of trusting the sample.
The ordinary coalesced `on_scroll` is unchanged.

Chat's list never decides to load history. It tells the shell three things, and
`Wants::look` in `shell-core` (see [chat rows](chat-rows.md#asking-for-a-page)) is the one
place a page is asked for:

- `Input::Heading`: the reader moved toward an edge. Every reader sample, each key that
  scrolls the list and each wheel notch sends one, the notch included because at a native
  clamp it moves nothing and so produces no sample.
- `Input::Scrolled`: a look at the settled list, with the reader's place and which edges are
  in view. A reader sample with current geometry is a look. `List::look` takes one, moving
  nothing, on the frame after the mapping, the viewport or what can load changes, and on the
  frame after a notch that no sample followed. A look is dropped if the visit, mapping,
  viewport or reader moved while it was measured. Older messages is a look from the start of
  the list, where the button is drawn.
- `Input::Nearing`: a reader sample that has just come within `AHEAD`, 600 points, of an edge. It
  counts as a look with that edge in view, so a flick or a steady wheel carries on into the page
  instead of stopping for it. In 30 ms, about the longest a page took, the hardest flick logged on
  a Mac covered 512 points.

One approach asks once: `Nearing` is sent only by the sample that crosses the line. A list with
less than that to scroll, or an approach made while another read is in flight, asks at the edge
itself, as a page key does.

An edge is in view from half a point short of its clamp, for a sample and for a measured look
alike: the engine moves a list no nearer than that, so a notch from there moves nothing.

So a page that arrives is looked at, but asks for nothing: only the reader's next move does.

A look that arrives while another read is in flight can't ask. If that read then changes
nothing the list shows, no new look follows it, and the page comes with the reader's next notch.

The list hears every notch over it, including one the composer's own scroll still owns. At a
clamp under the pointer that notch loads one page, and the reader's place is kept.

A page of older messages goes in above the reader without moving what they see. A message cut by
the top of the list holds its own place, by its anchor. When a day's line or the loading line is
there instead, `List::keep_row` holds the first other row under it, as far from the top as it was,
and only if every row above that one has been measured at this width. If the page adds work to the
top of the activity row held, the row under that one is held instead. That place goes to the
list in the same commit as the new rows: the row the list holds by itself can be another. It goes as
`ElementRef::keep_index`, which the `nsh-core` patch adds. Upstream's scrolls to a row are absolute,
and the backends end a wheel's glide on one, so a notch turned just before the page landed was
lost. `keep_index` sends the list's own relative scroll, which the glide moves along with. The wheel
can also move the list after that commit and before the backend applies it. The held place moves by
as much, so that part of the notch isn't taken back. The space above a message depends on who wrote
the row before it, so `Conversation::publish` corrects a held place when an older row changes that
space. While the page loads, the loading line can be shorter than
the Older messages button it stands in for. The list can't scroll above its start, so the message
sits higher by the difference until the page arrives.

Chat may not know the reader's place when a page lands: the engine refuses a wheel's sample that was
taken before the list's last change, and at the very start no other sample follows it. The list's
own offset is still right then, so the list holds its first visible row by itself, at its very
start too because Chat listens for `on_load_more_at_start`. The `nsh-core` patch makes it hold the
next row when the page replaces that one, as it does a loading line. The key Chat gives the list for
a day's line includes the row under it, so older messages of the same day replace that line too.

The list takes a scroll to a row by the row's number, and reads it after the same commit's row
changes. A newer page can land in the frame that would put the reader back at their message, and
evict rows above it: the number would then name a later message. So that scroll waits while the
chat has rows the list hasn't been given, and the frame after they arrive puts the reader back.

The `nsh-core` patch lets `native_id` take a reactive value. Chat binds the viewport and
row IDs to the mapping instead of rebuilding their contents when the mapping changes.
This keeps focus on an older answer's controls when a later answer finishes, while a
scroll sample from the previous mapping still carries its old IDs.

Tab can reach a mounted cell beyond the virtual list's render window. When an earlier
row grows or shrinks (for example, when Copy code shows or clears its confirmation),
`nsh-core` updates the offscreen cell's position if it still shows the same item.
Both desktop backends reveal the button from that frame. A stale frame would aim the
scroll at its old position and could hide the focused cell as the window passes it.

Finishing a reply replaces its own live controls. If one held focus, Chat asks
`nsh-core` to return focus to the list with the cursor on the replacement message,
without scrolling. `if_focus_unclaimed` runs at most once, when a batch starts with
focus and ends without it. Another focus command in the batch wins. If focus already
left before the update, Chat does nothing. Waiting a frame would race the next Tab.

The open part of the active assistant reply binds its append-only preview to a raw text node.
Each append copies only the new suffix into that node. The core keeps at most three
attributed snapshots per opted-in text and extends only an unshared snapshot, keeping
mounted text immutable. Rebinding, replacement, style or attachment changes rebuild
normally. If the platform has not released any of the snapshots, publishing makes a
full copy rather than waiting on the platform. On Windows the text engine keeps the
reply's settled lines and typesets again only its last few; each cut it settles is first
checked against a standalone layout of the same text. Each frame's layout shares those
settled lines rather than copying them, and drawing skips the lines the window doesn't show.
Right-to-left text, bidi controls, a new width or a replacement take the full path. Reuse
needs the text measured and laid out at one width, so open prose is 85% of the list wide,
or the docked panel's 640-point stop, instead of shrinking to its text; code can use the full width. CoreText takes the normal
preparation path for the open block.
The reply's accessible name reads the latest body on mount and focus/selection,
then at most every 500 ms while writing, independently of animation frames.
Completion and privacy retirement bypass that timer. A paced reveal does not add audible words to
the name. Silent words stay in the name across later audible segments and ordinary gaps; an
opened run names the whole text. The live row exposes the reply on one grouped Text (Windows
UIA Name, macOS `AXValue`); its append copy is hidden from accessibility. A stored part exposes
its name on the Group (Windows UIA Name, macOS `AXLabel`). Windows batches name property changes.
Real screen-reader behavior isn't verified by the tests.

The writing row has one selectable area across its texts. The Windows single-text append
identity `nsh:append:` includes the conversation lifetime, thread, run, part and start. Rewriting the body,
changing that identity, hiding the selected text or closing its window clears the selection
and Copy target. Keyboard and menu Copy resolve only within the receiving window. Showing
a previously hidden window or tab does not restore its retired selection.

A Windows surface which loses its shader renderer publishes shaders unavailable. Kumo's
plain pose stays mounted while the worker proves a replacement. Only confirmed Direct3D
removal can admit one independent device on the same adapter; a core-only loss, failed proof
or second loss refuses shaders until restart. A fresh window cannot reset that admission.
Restoring availability waits for the surface to apply the fallback and for the new device
to return the expected bytes from a GPU copy.

Move all four together in a dedicated change. This app embeds NativeShell directly; it
doesn't launch through the `nsh` CLI, which checks a Rust app's pin against its own revision.

## Shared shortcut section

The Settings sidebar and Welcome mount the same `platform::shortcut_section`. Each mount
gets its own opening. Its initial projection reads the host's `REPORT` without waiting for
Settings or the pump's first update. With no `Keys` backend, the pad is not a Tab stop and
the controls stay disabled across binding updates, including for a saved custom chord. On
wired hosts `app.rs` hands each press to the system's `Keys::press` on the UI thread.
Leaving panel Settings unmounts the editor rather than
only hiding it. The app-wide projection lets separately opened windows read Settings without
inheriting context from the dock. The root owns the checked Raw Input route;
the host doesn't write settings or register keys. Leaving the section or its window retires the
editing attempt. Save and Restore read the route when pressed and stay mounted across a route
change: a remounted, focused Save would leave the section and retire the attempt its own check
needs. A confirmed save may still settle, but it cannot reopen or refocus the editor.
On wired hosts a saved custom shortcut is live in every app at once, and the default does nothing.
The editor's live description says so before a non-default candidate is saved, and points to
Restore default. Welcome distinguishes practice from a real hold
and points to Settings → Privacy to turn screen sharing off.
An enclosing window's Escape handler must ignore already handled or modified Escape; the section's
named, focusable pad claims plain Escape during an attempt, but NativeShell still bubbles the
notification to Rust handlers.
