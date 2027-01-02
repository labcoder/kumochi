# Start-up, quit and erase

[NativeShell shell guide](shell-nsh.md#shell-guide)

## Staging it beside a brain

The brain admits only the shell named `SHELL_EXE` (`kumochi.exe`) beside its own executable, and
the shell checks the brain's full path too, so `kumochi-nsh` can't pair with a brain from its
build folder. `stage-nsh`, on Windows only, prepares a folder with those names, where the shell's
[link](shell-link.md#the-link-and-the-pump) can reach its brain.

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
3. It arms the [backstop](#the-backstop), before anything else can block.
4. It logs `shell started` with the build, the identity and the edition.
5. `app::run` builds the shared root and `Os::run` runs it; the root starts the link.

When the placed pill first has visible geometry and positive opacity, the Windows Gate build
queues a clock reading on the UI thread, after it applies that style. On quit, off the UI
thread, the shell writes `pill-style <pid> <qpc>` to stdout. The
[cold-start gate](input.md#cold-start) excludes presents before the marker. The marker is
not a paint callback or proof that the pill reached the display.

`Os` is the system's backend, picked by the one OS `cfg` in `platform/mod.rs`; `main` reaches
it only through `Host::start`, and the root through the traits [in the platform contract](shell-nsh.md#platform-contract). On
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
normal window, preferring a non-minimized one, never the ambient dock, panel or quit dialog, and
shows it with NativeShell's `WindowRef::show`, which restores a minimized window and makes it key.
Unlike `focus`, `show` only asks macOS for activation, so a delayed request can't take back the
keyboard after a switch away.

NativeShell's quit request listener (`hear_quits`) sends every quit it hears to the same pump
decision as tray Quit, including the working-task warning and Cancel: the app menu's Quit,
Command-Q, the Dock's Quit, a script's and, because the Mac asks for the system's requests too
(`QuitRequestOptions::system`), a logout, restart or shutdown. So a session end while a task works
shows the quit question and waits for its answer, as other Mac apps ask before a logout.
NativeShell holds whoever waits for the outcome: AppKit's termination
[reply](https://developer.apple.com/documentation/appkit/nsapplication/reply(toapplicationshouldterminate:))
for a session end, and the quit Apple event of another process, such as the Dock's Quit or System
Settings' Quit & Reopen after a privacy grant. The shell's quit approves them. The pump's decline
is `Ask::Declined`, which calls `cancel_quit_request`: it refuses them at once and makes a later
Quit a new request. The pump sends it when it accepts a Cancel (the question's or General's), when
a question closes before anyone answers it, when a quit is asked for while a cancelled
question closes, and when Restart to update can't tell the brain, so nothing quits. A Cancel the pump ignores, because Quit already won, declines nothing. Answering
Cancel and then quitting anyway closed Kumochi without Settings reopening it (OSC-1741). Requests
that arrive during the decision share it. NativeShell refuses a session end or another process's
request left unanswered for 110 seconds, before AppKit's own logout timeout; the question stays
open, and its Quit then quits as the app's own.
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
with a build that can complete it (80). After a session end's quit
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
display ([Fullscreen](shell-dock.md#fullscreen-on-the-primary-display)). A display change (plugged in, unplugged,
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
- **Icon.** The Mac adapter embeds the shipped `assets/icon/tray.svg` and gives it to
  NativeShell's tray. NativeShell rasterizes at the display scale; AppKit tints the template
  for the menu bar at 18 points. Ordinary color icons and the application icon are unchanged.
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
  shell-core's `MacKeys` feeds the shared `Hold` (see [the dock's keys](shell-dock.md#the-docks-keys)), whose talk Esc is a Carbon hot key on
  Control+Command+Esc (`MacEscape::register_talk`); its press ends the gesture with a `Reset`. A
  refused or lost tap tells the pump `KeysLost` and loses the hold, and a lost hold drops the tap.
  Plain Esc stays the pointer's own lease (`EscapeSource::Own`). The tap is also the shortcut
  router's listener (`macos/shortcut.rs`), so a chord counts only on the router's
  lease, taken at a proven neutral, as on Windows.
- **Every other role** answers dormant (see the [platform contract](shell-nsh.md#platform-contract)).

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
`Failed` unless the tray shows Retry for it ([the tray](shell-dock.md#the-tray)), the event channel's end, and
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
  On the Mac, if a focused guide link scrolls out of sight, the first Enter or Space reveals it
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
