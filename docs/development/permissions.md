# Permissions

Welcome saves progress independently of a build's pages: `Permissions` is onboarding wire
tag 8, after Connect and before Voice in progress order. `WelcomePages` in shell-core owns the
page list, including Back, Continue and the progress dots. A build without a Permissions page
resumes a saved `permissions` at Voice. A save at Voice or later never moves backward.

Some features need the system's permission first: Input Monitoring for the talk shortcut on the
Mac, Screen Recording for the screenshot a hold or a typed message can include ("Screen
Recording" below), and Microphone for Welcome's local check and, where a Mac build has speech input, for a hold. The Mac's permission to
read and use other apps has a row too, though nothing uses it yet ("Other apps" below). One machine in shell-core,
`grants.rs`, owns every ask. It is plain state with no I/O, no text and no timers. The pump owns
the one instance and carries out its effects, and a platform backend, `platform::Grants`, does
the reads and asks.

## Three facts per permission

| Fact | Question | Owner |
| --- | --- | --- |
| Capability | Can this build use the permission at all? | The feature's own build fact, which decides whether a row exists |
| Access | What does the system say for this process now? | The system, read without prompting; the machine keeps the last answer |
| Consumer | Is the feature switched on and working? | The feature's owner (the keys role, the microphone gate, the screen policy) |

None stands in for another. The machine knows only access. It never says whether a feature may
run, and a row never turns a feature on.

## The machine

`Grants::new` takes the grants this build can use, once each. A row keeps the last accepted read
(`Seen`: `Access` and the `Offer` the backend last saw), whether the last read failed, what the
machine saw that the read doesn't say (`Witness`), whether this launch has used the system's prompt,
and a revision. `Access` is unknown, off, limited (on for the apps the person chose) or on;
limited and on both count as granted. `RowState` is what a view draws, and
its revision rises whenever any of it changes.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Checking: press, at the row's revision
    Checking --> Idle: the read says on (Allowed)
    Checking --> Idle: the page or session went (Invalid)
    Checking --> Launching: the read says off or fails, Ask
    Launching --> Question: asked Prompt
    Launching --> Idle: asked Handed, or refused
    Launching --> Idle: a read says on or the dialog answers first
    Launching --> Settings: asked Settings, Follow and Helper
    Question --> Idle: answered (Allowed or Answered)
    Settings --> Settings: a read says off, a drop, Show, Ask macOS instead
    Settings --> Idle: a read says on (Allowed)
    Checking --> Idle: end
    Launching --> Idle: end
    Question --> Idle: end
    Settings --> Idle: end (Not now, Dismissed, Invalid, Gone, Quit)
```

The rules, each held by a test in `grants/tests.rs`:

- **Only a press asks.** `refresh` reads the rows its page draws and nothing else, so a page
  never starts the read of a row it doesn't draw. The Mac's worker is shared, though: a read
  that began while Privacy was open and hangs still holds up every later read, Input
  Monitoring's in Welcome or Shortcut included.
- **One attempt across all rows, and the newest press wins it.** A press on another row ends the
  open attempt as its Not now does, in any phase, and then starts its own, so no row is disabled
  for another's handoff. On the open attempt's own row the only presses taken are Show System
  Settings and Ask macOS instead, once System Settings is open. A press carries the
  revision it was drawn at, and one from an older drawing is dropped.
- **One read in flight per row, accepted by id.** A read wanted meanwhile reads once more when the
  one in flight lands, so a drop, a focus change and a refresh collapse into one more read. A press
  takes a new id, which retires the read before it, and the dialog's answer retires any read
  started before it. A late answer can't overwrite a newer one or finish another attempt.
- **Valid until dispatch.** The pump checks the pressing page and session at the press, and again
  as `Page` when the check read lands. Once `Ask` is out, the handoff stands.
- **Every attempt ends by name.** `Effect::Release` carries the `End`: Allowed, Answered,
  Handed, Refused (with why), Not now, Dismissed, Invalid, Gone or Quit. A read that says off
  never ends a handoff. A gone Settings window is never success: the row is read once more.
- **An early answer counts.** A read that says on, or the dialog's answer, may arrive before the
  backend reports where the ask led. The late report is dropped.
- **The last truth stays.** A failed read keeps the last `Seen` and sets `failed`. A failed
  check still asks.
- **Off has a history, for this launch only.** The system says only off, so the machine keeps
  what it saw: `Asked` once an ask led somewhere (a prompt, a handoff, System Settings, or the
  dialog's no) and the row hasn't read granted since; `Lost` when a row that read granted reads
  off. A granted read forgets both, a new ask replaces a loss, and a failed read or an ask that
  was refused changes neither. Nothing is saved: after a relaunch an off row is plain off.
- **On can be out of date.** A system can refuse a use while its read still says on (macOS does
  for Screen Recording, below). The feature that was refused tells the machine (`refused`), and
  `Refused` means only that: the read says on, and that's wrong. While it stands no read that
  says on forgets it or ends an attempt `Allowed`, and an ask doesn't replace it; a press opens
  System Settings like any other. A use that went through (`used`) forgets it. It never outlives
  a read that says off: after on that is a loss, as ever, and on a row refused before its first
  read it is plain off, with no loss invented. A refusal on a row that already reads off tells
  nothing new and changes nothing, so `Asked`, `Lost`, the prompt and an open handoff stay as
  they were. A refusal never counts against the prompt: the system refuses an app it never asked
  about too. Nothing is saved, so a relaunch forgets it.
- **A link that didn't open is remembered.** When an ask is refused `Unopened`, nothing opened
  System Settings, so the row keeps `unopened` and draws its path in words, with Open Settings
  to try the link again and, while macOS can still ask, Ask macOS instead. A press there starts
  a checked attempt like any other; nothing asks by itself. An ask that leads somewhere, or a
  granted read, forgets it.
- **Limited ends a handoff from off.** Choosing some apps is what the person came to do, so a
  granted read, limited or on, ends the attempt `Allowed`. A press on a row that already reads
  limited is there to change the choice: its check, still limited, goes on to the ask, and its
  handoff stays open through limited reads and ends allowed only on a full grant.
- **The prompt budget isn't status.** An ask that could prompt uses this launch's prompt as it
  goes out, so no order of reports, endings and reads can lose it. Only a live report that nothing
  prompted gives it back: System Settings opened, or the ask was refused as unopened, unprepared or
  inactive, Ask macOS instead during a handoff included. A report with no ask out, before the ask
  or after its report, does nothing. A `Spent` refusal keeps it used, and no read or refresh gives it back. Once it's used,
  a main press goes out as `How::Settings` and Ask macOS instead is refused.
- **Cancel is state first.** `RowState::open` carries the attempt's `AttemptId` from the press
  on, so Not now can end it while its check is still out. `end` clears the attempt and retires
  its row's read and any read wanted meanwhile, then releases it. A late read or callback for
  the dead id can't change the row, ask, show a helper or announce. Gone and a late microphone
  answer each trigger a fresh read of that row, not a new attempt.
- **The microphone is never guided to the list.** Its pane has no Add button, so a `List` guide
  becomes `Switch`.

The machine has no timers and no deadlines on the person. Not now is drawn in the row whenever
`RowState::open` is set, helper or not, and ends the attempt by the ticket drawn with it. A press
raises the revision, so a press carrying the revision drawn before it is refused; the check read
is admitted against the pressing page, not a revision.

## The backend

`platform::Grants` in shell-nsh is the system's side. `GATED` names the grants a backend can read
and ask for; with none, as on Windows, whose microphone stays in the Voice section, the pump has
no rows and never calls it. Each call returns at once:

- `read` reads one grant without prompting and tells `Read` once for the newest read of that
  grant, with none when it failed; a read a newer one replaced tells nothing;
- `ask` carries out one press the pump admitted, reading the system afresh first. It tells
  `Asked` with the route or why nothing was asked, unless the attempt was retired first.
  A microphone dialog also tells `MicrophoneAnswered`; a fresh grant that beat the request
  tells only that answer;
- `follow` follows the System Settings window the attempt opened and tells `Anchor` when where
  the helper can show changes, `Gone` once when the window or System Settings is gone, and `Due`
  when the grant is due a read while the helper shows;
- `helper_shown` hears from the helper window whether it shows, for the attempt still followed, and `poll`
  runs the read `Due` asked for only if the helper still shows as the read starts, else tells
  `Unread`, which leaves the row as it was;
- `show` opens the attempt's fixed link again, and `retire` marks the attempt dead and ends its
  follow. Neither tells anything.

The Mac gates Microphone, Input Monitoring, Screen Recording and the permission to use other apps. Their
reads and asks run on one worker thread, so a hung system call holds that thread and never multiplies them; each job drains its own Objective-C temporaries.
Each grant has one pending read slot on the worker: a newer read replaces the job in that slot
without adding another queue entry. If the receiver shuts down before taking the read, dropping
the queued wake reports failure for the latest read in that slot, not for any replaced read. If
the worker cannot start, one best-effort warning is written
off the UI and engine threads. The backend serves one attempt at a time. A press prepares any
drag tile and reads the grant afresh, then claims the attempt just before its system call: an
attempt retired before then, even while that work was blocked, asks nothing and tells nothing.
A press that makes two calls, macOS 27.3's request and then its link, claims the attempt again
before the second, and no claim holds the lock over a call. Show presses behind a busy worker
queue one reopen of the link, not one each. A
read is `CGPreflightListenEventAccess` for the access and `IOHIDCheckAccess` for whether macOS
can still show its alert. A press asks:

| Pressed | Condition | It does | It reports |
| --- | --- | --- | --- |
| Allow | Running in Kumochi's Dev app bundle | Input Monitoring's link | `Settings(Tile)`, or `Refused(Unopened)` |
| Allow without a tile, or Ask macOS instead | macOS can still ask | `CGRequestListenEventAccess` | `Handed` |
| Open Settings, or Allow without a tile | Any for Settings; macOS can't ask for Allow | Input Monitoring's link | `Settings(Tile)` for the bundle, `Settings(Switch)` without it, or `Refused(Unopened)` |
| Ask macOS instead | macOS can't ask | Nothing | `Refused(Spent)` |

The links are constants in shell-core's `platform/macos/privacy.rs`; Chat's link allowlist isn't
widened. A link that opened means a handler took it, not that the pane showed. Show System Settings only opens the list
of the row that was pressed again: it asks nothing and reports nothing.

### Microphone

Launch the signed Dev bundle with `open` so macOS attributes the request to the app, not the terminal.
Only the shell asks. On macOS 14 and later `AVAudioApplication.recordPermission` reads
granted, denied or undetermined. Only undetermined offers **Allow**. An absent class or
unknown value fails the read; neither stands for a denial. Before requesting, the worker
checks the active edition's shell bundle identifier and a nonblank `NSMicrophoneUsageDescription`.
Without them it refuses `Unprepared`: macOS can end a process that asks without usage text.

`Asked(Prompt)` goes to the pump before `requestRecordPermissionWithCompletionHandler`:
macOS can answer inline or on another thread. The callback carries only the attempt id and
the answer. A no ends the question; it doesn't launch anything. Only a press with a fresh
denial opens **Privacy & Security › Microphone**. Its helper points to a switch, never a
drag or an Add button. A read, the Voice page, Check and a hold never ask.

### Screen Recording

The shell reads Screen Recording for its own process with `CGPreflightScreenCaptureAccess`,
which never prompts (`platform/macos/screen_access.rs` in shell-core). No read says whether
macOS can still show its alert, so every read offers the prompt and the machine's budget keeps
it to one a launch. A press works as Input Monitoring's does. Each press prepares the drag tile
afresh: there is one only when Kumochi runs from its Dev app bundle and every check on that
bundle passes ("The pump" below), and a press without one goes on as the table says:

| Pressed | Condition | It does | It reports |
| --- | --- | --- | --- |
| Allow | A tile was prepared | Screen Recording's link | `Settings(Tile)`, or `Refused(Unopened)` |
| Allow | No tile, and not asked this launch | `CGRequestScreenCaptureAccess` | `Handed` |
| Open Settings, or Allow once this launch has asked | Any | Screen Recording's link | `Settings(Tile)` with a tile, `Settings(List)` without, or `Refused(Unopened)` |
| Ask macOS instead | Not asked this launch | `CGRequestScreenCaptureAccess` | `Handed` |

The request goes out on two paths, which end differently:

- **From an idle row** (Allow without a tile, or Ask macOS instead after a link that didn't
  open), the press starts a checked attempt: a fresh read, then the request. `Handed` ends the
  attempt, and the row says it was requested and is still off, with the path and **Open
  Settings**.
- **From an open handoff** (Ask macOS instead while System Settings is open), the press takes no
  new read: the request goes out at once, and `Handed` leaves the handoff open. The row keeps
  **Finish in System Settings**, **Show System Settings** and **Not now**, and no longer offers
  **Ask macOS instead**.

macOS tells nothing back from its alert, and its answer to the request isn't kept: false can
come before the person decides, so it's no refusal. How a press is admitted, and what a grant
does and doesn't mean for capture, is in [screen.md](screen.md), "macOS Screen Recording
consent".

The row exists only while the build captures displays (`CAPTURES_DISPLAYS` in shell-core), as
the Mac's does. A signed build on 28 December 2026 showed that macOS charges the brain's worker
to the app, so the row speaks for the process that captures: System Settings listed the app by
its own name, and with it allowed there a hold and a typed message each sent a screenshot. With
it switched off again no screenshot went and macOS asked nothing; switched back on, a screenshot
went only after a quit and reopen. **Not measured yet**: that the alert shows from the signed
bundle, and whether a running Kumochi sees a first grant without a reopen.

**The read can be out of date.** Apple documents no notification for the switch, and the page
for [`CGPreflightScreenCaptureAccess`](https://developer.apple.com/documentation/coregraphics/cgpreflightscreencaptureaccess())
is a bare declaration that says nothing about when its answer changes. All macOS says is its own
alert when the switch moves: Quit & Reopen, or Later. On 29 December 2026, in a signed build,
Screen Recording was switched off with Kumochi open and Later chosen: the shell's read went on
saying on, while the worker's capture of the next hold was refused. Switched on again with no
quit, the next hold's screenshot went. Others report the same out-of-date read in a running
process ([electron#36722](https://github.com/electron/electron/issues/36722)). So the read is
kept as a hint, and a refused capture is the truth:

- The capture's own end is the only word on it. `CaptureFailed` with the reason `NotPermitted`,
  for a hold or a typed message on the open connection, tells the machine the grant was
  `refused`; `CaptureDone` there tells it the grant was `used`. The brain sends the first when
  the worker's own check refuses a capture a person asked for (its read, or ScreenCaptureKit's
  `SCStreamErrorUserDeclined`), whether or not the hold caught any words, so a silent hold counts
  too. The hold's line on the peek and the typed message's failure line say the same thing to the
  person and tell the machine nothing. Nothing captures to find out and nothing asks macOS.
- While macOS still says on, the row doesn't say Allowed. It says macOS didn't allow the last
  screenshot, to turn Screen Recording on in System Settings, and to quit and reopen Kumochi if
  it's already on, with **Open Settings**. The 28 and 29 December runs differ on whether a reopen
  is needed, so the line covers both. A read that says off shows the ordinary off row, with
  whatever it offered before.
- Holds and typed messages can still try: Privacy still says a hold could send a screenshot, and
  where the box's screen button offers to include the screen it stays pressable, with the
  refusal in its name. If it were off, someone who only types could switch Screen Recording back
  on and Kumochi wouldn't find out before a restart.

### Other apps

The permission to read and use other apps belongs to the app itself, and the shell reads it for
its own process (`platform/macos/control.rs`). Kumochi reads and controls no other app: the row
only asks, shows and copes. macOS has given this permission three ways:

| macOS | Its pane | How it's given | What Kumochi reads |
| --- | --- | --- | --- |
| 14 to 26 | Accessibility | One switch per app; macOS's alert lists the app | `AXIsProcessTrusted` |
| 27.0 to 27.2 | Device Control and Data Access | Taken to be as before | The same |
| 27.3 and later | System & App Protection Override | The person adds the app from those that asked, then chooses apps, each asking first or at any time, or bypasses system protections | The same, and whether that holds for every app |

From 27.3 one chosen app is enough for `AXIsProcessTrusted` to say yes, so the read also asks
about all apps, with an option whose two names it looks up in the running system. Yes for all
is on, yes for some is limited, and yes with the names missing is no answer: the row says
Kumochi couldn't check. Before 27.3 there is no such question and yes is on.

| Pressed | macOS | It does | It reports |
| --- | --- | --- | --- |
| Allow with a tile, or Open Settings | Before 27.3 | The pane's link | `Settings(Tile)`, `Settings(List)` without a tile, or `Refused(Unopened)` |
| Allow without a tile, or Ask macOS instead | Before 27.3 | `AXIsProcessTrustedWithOptions` with the prompt option | `Handed` |
| Allow or Open Settings | 27.3 and later | The same request, so that macOS lists Kumochi, then the pane's link, with no tile | `Settings(Choose)`, or `Handed` when the link didn't open |
| Ask macOS instead | 27.3 and later | Nothing | `Refused(Spent)` |

On 27.3 the request is out before the link is tried, so a link that fails still leaves the row
asked for; before 27.3 a failed link means nothing was asked.

macOS tells nothing back from its alert, and no read says whether it can still show, so before
27.3 a read offers the prompt and the machine's budget keeps it to one a launch; from 27.3 a
read offers only System Settings. The row's path names the pane as the running macOS does.

**None of this has been run on a Mac.** The older flow rests on Apple's reference for the two
calls. The 27.3 flow rests on Apple's release notes and support pages for what the person sees,
and on other developers' reports for the rest: that the prompt option shows nothing there, that
one chosen app makes the old read say yes, the option's names, and that a grant or a removal
reaches the running app without a reopen. The link's anchor is unpublished and unseen. Each is
a step of the signed check listed on the issue, which a 27.3 Mac must pass before a release.

The Mac's follow runs `Follow` on a thread of its own, one per attempt, which sleeps until the
follow's next look or a wake. Its samples come from shell-core's `platform/macos/settings_window.rs`:
`CGWindowListCopyWindowInfo`, read for the windows of one process, which needs no permission. The
follow keeps the System Settings process it first found, so one launched later is never taken for
it. Each entry's owner is read first and another app's entry is dropped there, so only System
Settings' windows are decoded, for their id, layer, bounds and on-screen flag. Its wakes are the
workspace's notices, observed on the main thread, which `watch` takes a `MainThreadMarker` to
prove: an app activated, hid or came back, which hides or returns the helper only when System
Settings' place in front changed; a Space change or a wake, which looks afresh; sleep, which hides
it. The follow reads the front app itself as it takes each of these and each Show, and `Follow`
alone keeps whether it was in front, so a notice and a Show arriving in either order agree; System Settings quitting, read from the notice's application by bundle and process, which
ends the follow if it was the process followed, or any System Settings before one was seen, in
front or not (another app's quit says nothing); and Reduce Motion changing. The follow starts from
where System Settings is seen, not where the link was expected to bring it: behind another app, it
looks at nothing until it comes forward. A Show System Settings whose link opened wakes it to look
again at once, which brings back a window minimized while System Settings stayed in front, and,
unless the helper already shows, takes the window up afresh, so a place refused or out of room is
offered once more. The helper window tells it whether it shows.

One `Mutex` holds the follow from the engine's `follow` until `retire`: its attempt, its
thread's sender once started, and whether its helper shows. Every hop checks the attempt there
first, from wherever it runs: the start NativeShell queues on the main thread, the main thread's
notices, the helper on the engine thread, Show on the worker, and a due read. `retire` clears it on
the engine at once, which disconnects the thread, and a start that runs after finds its attempt
gone and does nothing, so a retired follow never samples or waits. The notices' observers live and
drop on the main thread, the drop queued by `retire`.

## The pump

`shell/grants.rs` keeps the machine for the rows `Os::GATED` names whose feature is wired: Input
Monitoring's only while the build has keys, Screen Recording's only while the build captures
displays, and the other apps' row always, since the row is all there is of it. It owes each `Read`, `Ask`, `Show` and `Release` to the
root, which hands it to the backend, and the backend's `GrantReport` comes back as a native
event. A press comes from a section that draws rows, the shortcut editor, Privacy or Welcome's
Permissions page, as
`GrantPress`, only from a focused window, with the page that drew it: Settings' host and settings view, as Voice's presses carry them, or
Welcome's exact page, window and view. It carries what the row drew: the revision for Allow and Show System
Settings, the attempt for Not now, and a claim on the section's `Visit`, one per mount. The section
revokes its visit itself when it unmounts or its window loses focus, so a host that drops the
section's end, as the pop-out does once Settings isn't selected, can't leave a claim alive.
The pump takes a press only while its claim holds and its page is still shown and active, under
the same settings view and session, with the shell neither quitting nor erasing. An attempt keeps
its page and claim until its ask goes out, and its check read is admitted against both again just
before anything is asked: a revoked claim or a page that closed ends it `Invalid`. The
section's `Left`, when its host passes it on, ends the check at once.
Once the ask is out, the handoff outlives the page losing the keyboard, since System Settings or
macOS's alert takes the focus, but not the page itself: leaving Permissions or Shortcut by Continue,
Back or closing Welcome, or the pressing Settings host dismissed by Esc, Back to the dock, its
window's close or any change of its section, by the sidebar or a link such as Chat's Open
Connections (sent as `GrantPress::Dismissed`), ends it
`Dismissed`. A new or lost session, and an erase once it's asked, end it
`Invalid`. The quit ends the open attempt as it begins, before the link closes, and so does the
link's end, whose release goes straight to the root, so the backend stops serving it. The section draws Input Monitoring's row for keys
lost as `NotGranted`: **Allow Input Monitoring…** while a prompt is still possible or the row
hasn't been read, and **Open Settings** when only Settings is available or the check failed.
While an attempt checks or launches, Allow is disabled; once System Settings was opened, the
button is **Show System Settings**. **Not now** is available throughout the attempt. The keys'
own line says where the switch is and that Kumochi needs a
reopen. The root carries out `Follow` through the backend and `Helper` with the helper window.
The follow's `Anchor` reaches the root only for the open attempt, `Gone` ends the attempt as
`Gone`, which reads the row once more, and `Due` polls the attempt's own row while that attempt
is open: the machine's `due` reads it only when no read is in flight and queues none behind it.
The helper tile's native drag end sends `Dropped` for the attempt the helper was mounted for.
It makes a read immediately, or queues one read behind an in-flight read. In the latter case the
pre-drop reply is discarded, even if it says access is on. A cancelled drag, a drop on a different
target, and a drop on System Settings all mean the same thing: read again, never assume access.
A removed or replaced attempt ignores the report.

The tile is a Mac native component. The grants worker opens the main Dev bundle directory and
walks to its executable relative to that descriptor, comparing its device and inode to the
kernel's vnode for the loaded image. Foundation makes the file-reference URL from the same
open directory via `/dev/fd`, not from the bundle's launch path. The worker refuses symlinked
bundle or executable components, identity mismatches and unavailable or non-leaf references.
The UI takes no source path, URL or file data from the view and does no filesystem check while
starting a drag. AppKit writes the reference as a file URL, so moving the bundle and replacing
its old path does not redirect the drag.
The reference identifies the directory, not an immutable snapshot of its contents. The source
stays alive until AppKit ends its session; the helper never takes focus or tries to move System
Settings forward. The row is not a button.
The same result is available through the system pane's **+** control and the originating row
still offers **Ask macOS instead** when available. Showing or clicking the row does not start
a drag; the pointer going 4 points from where it pressed does, so a click that slips is no drop.

The native view draws the row itself: its fill, and on it the app's icon and the edition's name,
laid out as System Settings draws a row of its list. The helper passes the theme's colours as
props: `foreground` for the name, and for the fill `secondary` over the card's `background` as one
opaque colour, so the name reads the same over whatever pane the drag crosses.
While the drag lasts the helper's window ignores the pointer, so the drag is over System Settings
even where the helper lies: AppKit springs a window that isn't key forward, and its app with it,
when a drag rests over it, which would put Kumochi in front of the list.
So a row let go over the helper is let go over the pane under it. On macOS 26.5 the Accessibility
pane took a row let go below its list as a drop, and asked for Touch ID or the password; the other
panes weren't measured. **Esc** ends a drag in hand without a drop.
A drag takes a picture of the icon and the name on their fill, as wide as they are with their
padding and no wider, with the fill's round corners: on macOS 26.5 a picture as wide as the row
was shrunk to under half and faded at one end. AppKit gets it as the drag's picture where the icon
and the name lay, or centered under the pointer when the row was grabbed past them, so it is
always under the pointer. AppKit may start no session, as for a button already let go: then
nothing changes and the next drag starts afresh. As a session begins, the row hides its icon and
name and the window lets the pointer through, so the row lifts out from where it lay and its slot
stays empty. Both come back when AppKit ends the session, wherever the drag ended. The helper
adds no animation of its own: a drag nothing took slides home as AppKit animates it, and with
Reduce Motion it doesn't slide.

## The rows

`grants_view.rs` draws the rows a page names, of those the pump keeps: `SETTINGS` in
Settings › Privacy and `WELCOME` in Welcome › Permissions.
`WELCOME` leaves out the other apps' row, which nothing uses yet, and the pump enables the Welcome
page when the backend exposes at least one wired grant row that Welcome draws, not when a
particular grant is off. The Mac shows Microphone, Input Monitoring and Screen Recording, and Other apps in Settings only;
Windows gates neither, has no separate Permissions page and keeps microphone privacy in Voice. A read never asks and no grant blocks
Continue.

The pump puts them on the screen as `GrantsDisplay`: each row's `RowState`, and for Input
Monitoring whether the keys were lost for want of the grant. A row shows the grant's name, what
it's for, and a line and buttons for its state:

| The row | It says | Buttons |
| --- | --- | --- |
| No read yet | Name and purpose only | None |
| The read failed | Kumochi couldn't check this, and the path | **Open Settings**, **Check again** |
| Off, macOS can still ask | Off | **Allow** |
| Off, macOS won't ask | Off, and the path | **Open Settings** |
| Off, asked for this launch | Requested. It's still off in System Settings, and the path | **Open Settings** |
| Off, the link to System Settings didn't open, macOS can still ask | The off line it had, and the path | **Open Settings**, **Ask macOS instead** |
| Off, after it read granted this launch | Turned off while Kumochi was open, and the path | **Open Settings** |
| Limited | Limited to the apps you chose in System Settings, and the path | **Open Settings** |
| Checking or launching | Name and purpose | **Allow**, disabled, and **Not now** |
| macOS's own question is up | Answer macOS's question | **Not now** |
| System Settings was opened | Dashed: finish in System Settings, and the path | **Show System Settings**, **Ask macOS instead** while macOS can still ask, **Not now** |
| On | Allowed, with a decorative check | None |
| On, the keys lost for want of it | Allowed. Quit and reopen Kumochi to use it | None |
| On, after macOS refused a screenshot | macOS didn't allow the last screenshot, what to do about it, and the path | **Open Settings** |

Input Monitoring's read can lag a grant: keys lost for want of it come back only when Kumochi
reopens, and whether the read changes before then isn't measured. So while the keys are lost
that way, an off row that was asked for keeps the plain off rows above and never says it's still
off. A screen reader hears a limited ending as the limited line.

Permission rows put multiple actions in a wrapping strip below the description, so the pane
path and controls stay visible in a narrow Welcome window. One action stays beside the
description at the normal text size.

Every section that draws rows holds a `Visit` from `grants_view::visit`, the shortcut editor
too. Showing it, or its window taking focus again, sends `Check` with the rows it draws, and the
pump reads those with `refresh`. The message box's screen button waits on Screen Recording, so
while typed messages offer the screen the pump reads that one row as the box starts to show the
button, and again as the button's window takes focus (`compose::Input::Looked`). While the keys are
lost for want of Input Monitoring the button waits on that row too, so the same look reads it
next, after Screen Recording. The rule: a page reads only the rows it draws or whose control it
draws; nothing else reads, and a read never asks. Privacy mounts its rows only while
Settings shows, so leaving it ends the visit. Privacy's other parts each redraw from the screen
on their own, so a screen that changes something else leaves the rows mounted and reads
nothing. Their presses go out as the settings view's grant presses, which both Settings hosts
gate as they gate every preference press. While there's no settings view, as while the link
reconnects, the rows have no route and every button is disabled, as **Clear Kumo's chat** is.

The machine's `Say` stays in the pump: an attempt that ends allowed raises the display's count.
A rows view announces a rise it sees while its window is shown and not minimized, once across
Welcome and both Settings hosts: they share the last count announced, so the panel handing Settings to the
pop-out says it once. Each view spends every rise it sees, shown or not, so a view mounted
later, or a window shown again, doesn't repeat it.

## The helper's place

During a handoff, a small helper lies over the lower part of System Settings' window, under the
pane's list, so a drag from it is short. `grants::place` decides where, in desktop points (origin
at the primary display's top left, y growing down), as NativeShell's `displays()` and the
system's window list give them:

- the display is the one whose visible area holds the **most of the window's area**;
- the helper goes **inside the window's bottom right corner**, 8 points in from both edges. It is
  484 points wide, which covers the pane's column and not the sidebar, and lines its row up with
  the list's rows;
- the position is clamped on both axes into that display's visible area, inset by 8 points, so a
  window whose bottom hangs off the display keeps its helper on the display, higher over the pane;
- the helper shows only while at least **240 points of the window stay clear above it**: the
  pane's title, its description and the first rows of its list.

Kumochi knows the window's frame and nothing of what the pane draws, so the helper can't tell where
a list ends. In System Settings' usual window it covers what lies under the first list. A list
that reaches the window's bottom ends under the helper, scrolled to its end or just short enough
not to scroll: its last rows and its **+** and **−** are covered. The pane still takes the drop
there ("The pump" above), a taller window moves the helper down with it, and **Not now** takes the
helper away.

A window on no display, one too short or too narrow, an area smaller than the helper, or bounds
or a size that aren't numbers give no helper, and a display whose bounds aren't numbers is never
chosen. The row in Kumochi has every control, so no helper loses nothing. The follow keeps looking
at a window whose helper has no room, so the helper comes back when the window has room again.

## Following the window

`grants::follow::Follow` holds the rules for following that window, as pure code over samples a
platform takes. The platform reads only the process id, window id, layer, bounds and on-screen flag,
never a title, an owner name or pixels. Every look is one read of the window list, kept to System
Settings' own windows; on the reference Mac, with 118 windows listed, it took about 1 ms. Times
come in as `Instant`s, so the tests need no sleeps.

| Stage | Looks | Ends |
| --- | --- | --- |
| Finding, after the pane opens | A scan every 100 ms, at most 30 | The largest ordered-in normal-layer window, or nothing after the 30th scan |
| Tracking one window id | The process's windows, 30 a second while its frame changed in the last 300 ms, else 5 a second | Lost from the list |
| Covered: another ordered-in normal-layer window of the process lies over the tracked one, as a sheet does | The process's windows, 5 a second | The other window gone: the helper shows again once the frame has been still for 120 ms |
| Replacing a lost window | A scan every 500 ms, at most 3 | A replacement, tracked by its own id, or `Gone`, told once |
| Behind, minimized or another Space | One look at the followed window, then none, except a lost window's bounded scans; a window found then is kept, not shown | `front`, or Show System Settings, which look at once |
| Told, but the helper can't show there (no room, a refused open) | That window still, at the same rates | A frame that changes is told and placed again; `front` or Show System Settings offers a still window's place again |
| System Settings quit | None | `Gone`, told once, from any stage |

macOS puts its password sheet in the middle of System Settings' window, and in a window under 546
points tall the helper would lie over the sheet's buttons. So the helper hides while another
ordered-in normal-layer window of System Settings lies over the tracked one, and returns when it's
gone. The list tells where a window is, not what it is: a sheet, a file chooser and any other
window over the pane all hide the helper, and a window beside it doesn't. While it's hidden the
grant isn't read, so after a drop that macOS let through the helper shows once more for the read
that ends the handoff.

The helper first shows once the frame has been still for 120 ms, and again after every return to
the front. After that, each change of frame is told as it happens; with Reduce Motion the helper
hides at the first change and returns once the frame is still for 120 ms again. Only changes are told, because
the pump's channel is unbounded. A red-button close leaves System Settings running, so the follow
ends on the window, not the process. A window whose bounds aren't numbers is never picked and
counts as lost. A window never found stays quiet; Show System Settings starts a
new follow.
While the helper shows, the grant is due a read at most twice a second, so the row turns allowed
soon after the switch does. Showing is the helper's own word: an anchor with no room for it,
or a refused open, reads nothing.

## The helper

`grant_helper.rs` is the helper's window, kept by the root. The machine's `Helper` says which
attempt it's for and its guide; the follow's `Anchor` says where System Settings' window is.
While both are there and `place` finds room, the helper shows there. Every guide draws the same
card: an arrow up at the list, one line on what to do, with room for two in a longer language,
and **Not now**, a link and the quietest thing on the card, which ends the attempt the helper
shows for.

| Guide | The line | Under it |
| --- | --- | --- |
| `Tile` | Drag Kumochi to the list, or turn it on there | Kumochi's row: its icon and name, which a drag lifts ("The pump" above) |
| `List` | Turn Kumochi on in the list, or add it with + | Nothing |
| `Switch` | Turn Kumochi on in the list | Nothing |
| `Choose` | Press +, pick Kumochi, then choose which apps it may use | Nothing |

The card is 484 points wide and 64 tall, or 112 with the row; the Mac's NativeShell draws text at
one size, so its room is fixed. The microphone's pane takes no dragged app, so its helper never has a row. A screen
reader hears the line, the row by Kumochi's name, and the button; the arrow is decoration.
Without an anchor, or without room, it hides; when the handoff ends, it closes. The
displays changing places it again. It tells the backend it doesn't show at once when it hides, has
no room or its open is refused, and that it shows only once placed and the system reports its
window on screen (`WindowRef::state`: visible, not minimized), so a window still waiting for its
first frame, or one the system keeps hidden, reads nothing.

It's a NativeShell panel, titled with the name of the row that was pressed, and set explicitly to
never take the keyboard (`focusable` off; NativeShell's panels are focusable by default) or bring
Kumochi forward (`activate` off), at the floating level on the Space it opened on. It takes the
app's sixth window slot. A refused open means no helper: the row has every control.
