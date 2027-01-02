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

On Windows it runs with any identity. On the Mac a Dev or Release build starts ([The Mac](shell-lifecycle.md#the-mac));
everywhere else, and for a Mac Gate build, it exits with code 69 (unsupported) before it does
anything.

## Shell guide

- **On this page:** [the app](#the-app), [platform contract](#platform-contract),
  [theme and tokens](#theme-and-tokens), [voice settings](#voice-settings),
  [updater and network](#the-updater-and-network), [shortcut editor](#shared-shortcut-section)
- **[Start-up, quit and erase](shell-lifecycle.md)**
  - <a name="staging-it-beside-a-brain"></a>[Staging it beside a brain](shell-lifecycle.md#staging-it-beside-a-brain)
  - <a name="start-up"></a>[Start-up](shell-lifecycle.md#start-up)
    - <a name="the-mac"></a>[The Mac](shell-lifecycle.md#the-mac)
    - <a name="the-draw-timing-flag"></a>[The draw-timing flag](shell-lifecycle.md#the-draw-timing-flag)
  - <a name="quit"></a>[Quit](shell-lifecycle.md#quit)
  - <a name="delete-everything"></a>[Delete everything](shell-lifecycle.md#delete-everything)
  - <a name="the-backstop"></a>[The backstop](shell-lifecycle.md#the-backstop)
  - <a name="what-isnt-covered"></a>[What isn't covered](shell-lifecycle.md#what-isnt-covered)
- **[Link, pump and drawing host](shell-link.md)**
  - <a name="the-link-and-the-pump"></a>[The link and the pump](shell-link.md#the-link-and-the-pump)
    - <a name="the-drawing-owners-port"></a>[The drawing owner's port](shell-link.md#the-drawing-owners-port)
    - <a name="a-stored-drawing-from-history"></a>[A stored drawing from history](shell-link.md#a-stored-drawing-from-history)
  - <a name="the-hidden-windows-binding"></a>[The hidden window's binding](shell-link.md#the-hidden-windows-binding)
- **[Dock, tray and hold controls](shell-dock.md)**
  - <a name="the-dock"></a>[The dock](shell-dock.md#the-dock)
    - <a name="kumo-on-the-peek"></a>[Kumo on the peek](shell-dock.md#kumo-on-the-peek)
    - <a name="what-a-screen-reader-hears"></a>[What a screen reader hears](shell-dock.md#what-a-screen-reader-hears)
    - <a name="the-tray"></a>[The tray](shell-dock.md#the-tray)
    - <a name="fullscreen-on-the-primary-display"></a>[Fullscreen on the primary display](shell-dock.md#fullscreen-on-the-primary-display)
  - <a name="the-docks-keys"></a>[The dock's keys](shell-dock.md#the-docks-keys)
  - <a name="the-hold-owner"></a>[The hold owner](shell-dock.md#the-hold-owner)
- **[Typing panel and window](shell-typing.md)**
  - <a name="the-typing-panel"></a>[The typing panel](shell-typing.md#the-typing-panel)
    - <a name="open-as-window"></a>[Open as window](shell-typing.md#open-as-window)
  - <a name="connections"></a>[Connections](shell-typing.md#connections)
  - <a name="keyboard-and-accessibility"></a>[Keyboard and accessibility](shell-typing.md#keyboard-and-accessibility)
- **[Chat transcript and videos](shell-chat.md)**
  - <a name="chat"></a>[Chat](shell-chat.md#chat)
    - <a name="answers-as-rich-text"></a>[Answers as rich text](shell-chat.md#answers-as-rich-text)
    - <a name="diagram-pictures"></a>[Diagram pictures](shell-chat.md#diagram-pictures)
    - <a name="issue-cards"></a>[Issue cards](shell-chat.md#issue-cards)
  - <a name="videos"></a>[Videos](shell-chat.md#videos)
- **[Composing a message](shell-composer.md)**
  - <a name="the-message-box"></a>[The message box](shell-composer.md#the-message-box)
    - <a name="the-boxs-images"></a>[The box's images](shell-composer.md#the-boxs-images)
    - <a name="the-boxs-screen"></a>[The box's screen](shell-composer.md#the-boxs-screen)
- **[Task list and open tasks](shell-tasks.md)**
  - <a name="tasks"></a>[Tasks](shell-tasks.md#tasks)
    - <a name="answering-in-place"></a>[Answering in place](shell-tasks.md#answering-in-place)
    - <a name="tasks-in-a-wide-window"></a>[Tasks in a wide window](shell-tasks.md#tasks-in-a-wide-window)
    - <a name="a-task-open"></a>[A task open](shell-tasks.md#a-task-open)
    - <a name="one-task-at-a-time"></a>[One task at a time](shell-tasks.md#one-task-at-a-time)
    - <a name="kumos-line-when-its-turn-stopped-a-task"></a>[Kumo's line when its turn stopped a task](shell-tasks.md#kumos-line-when-its-turn-stopped-a-task)
    - <a name="rename-and-delete"></a>[Rename and delete](shell-tasks.md#rename-and-delete)
- **[Screen capture and marks](shell-capture.md)**
  - <a name="capture-exclusion"></a>[Capture exclusion](shell-capture.md#capture-exclusion)
    - <a name="screen-marks"></a>[Screen marks](shell-capture.md#screen-marks)
    - <a name="dismiss-one-drawing-or-mark"></a>[Dismiss one drawing or mark](shell-capture.md#dismiss-one-drawing-or-mark)
    - <a name="a-typed-sends-screen"></a>[A typed send's screen](shell-capture.md#a-typed-sends-screen)
- **[NativeShell version and local patches](shell-pin.md)**
  - <a name="the-nativeshell-pin"></a>[The NativeShell pin](shell-pin.md#the-nativeshell-pin)

## The app

**Icons.** `build.rs` packs `assets/icon`'s PNGs into the Windows executable's icon resources,
with nothing but the standard library: resource 1 is the app icon (16 to 256 px), which
NativeShell's window class loads, so every window, the taskbar and Alt+Tab show it; 2 and 3 are
the tray's white and dark outlines (16 to 32 px, see [the tray](shell-dock.md#the-tray)). New art is new PNGs
under the same names. The Mac's app icon comes from its bundle (`CFBundleIconFile`,
[mac-dev-bundle.md](mac-dev-bundle.md)), and its menu bar image is the tray's
([the tray](shell-dock.md#the-tray)).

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

**Version resource.** `build.rs` shares `crates/windows_resource.rs` with the brain. The shell's
`FileDescription` and `ProductName` are the edition's display name from the protocol's
`ProductIdentity` (Kumochi, Kumochi Dev or Kumochi Gate), and its versions are the crate's.
Explorer names the taskbar button and Task Manager the process by `FileDescription`; without it
they show the file name. A test reads the resource back from its own executable.

**Windows heap.** The shell embeds `shell.manifest` as application manifest 1 in the same
resource file. From Windows 10 version 2004, `SegmentHeap` lets Windows reclaim more of the
shell's free heap pages after the panel hides and the shader device retires. This is a
process-wide choice at launch, not a trim on the UI thread. It doesn't change the brain or
workers. The timing and amount the heap gives back are up to Windows. The shell test
executable reads back manifest 1 to check that the heap request reached the linker.

The Rust app root owns the link and quit tasks. NativeShell's host stays hidden; the root declares
a separate `window()` with id `main` for the [dock](shell-dock.md#the-dock)'s invisible marker and line.
The root grants NativeShell app lifecycle and five windows, including the overlay capability
required for the dock's click-through. The other windows are the typing panel,
the [pop-out](shell-typing.md#open-as-window), the setup and maintenance host
([Delete everything](shell-lifecycle.md#delete-everything)), and the working-task quit question, a dialog.
The dock starts hidden, with no taskbar entry,
under the app id `SHELL_APP_ID` (`ai.kumochi.dev.shell`, `ai.kumochi.gate.shell`) and the title
`DISPLAY_NAME`. The Release edition's is `ai.kumochi.shell`. NativeShell
keeps its own storage (window placement and web storage) in `WINDOW_STATE_DIR` inside the product
folder in the local application data root, so a throwaway profile isolates it and
[Delete everything](shell-lifecycle.md#delete-everything) removes it. NativeShell's image cache is off. The root
runs on NativeShell's engine thread and runs its own tasks there, and hands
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

`platform/mod.rs` names the Windows-only parts of four shared modules: `capture` handles
destruction of an excluded window, `keys` checks the default route's lease, `panel` tracks
foreground and shape, and `shell` receives backend-specific events. Both Windows and macOS
use the shortcut listener and microphone list.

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
| `Panels` | the pop-out's, the typing panel's and the quit question's asks ([Open as window](shell-typing.md#open-as-window), [The typing panel](shell-typing.md#the-typing-panel)) | UI |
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
([Fullscreen](shell-dock.md#fullscreen-on-the-primary-display)), and its microphone list has its own read (`macos/aids.rs`). `Surfaces`, `Dock` and `Panels` have their own markers, `DormantSurfaces`, `DormantDock` and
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
its binding retired` (see [the binding](shell-link.md#the-hidden-windows-binding)).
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
  on `selection`: at least 4.5:1 in both looks. It is one step under opaque, because NativeShell
  draws a fully opaque selection as a 30% tint. Unset, RichEdit tints the system
  highlight for a light window, and Dusk's light ink fades on it. A Windows contrast
  theme doesn't change it, as it doesn't the app's surfaces. The Mac keeps AppKit's selection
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
that opens the message box's picker ([the model chip](shell-composer.md#the-message-box)) below it. Chat is the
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
names (Control + Command on a Mac; see [the message box](shell-composer.md#the-message-box)). It shows the live
chord, a saved custom one or the default (`Binding::named`), and only while the keys are `Armed`: a build whose
`Report` wires no `Keys` shows no hint, and a lost one shows the shortcut failure. The second line
is the glance row: the voice word, with a `primary` dot while voice is on, then the default model by
the name Chat's button gives it (`Settings::default_model_name`), each its own reader stop; a long model
name truncates. A hint too wide for the card wraps, as "Hold Control + Command to speak, double tap to
write" does on a Mac, and the card is taller by the lines it adds, so the glance row under it is whole.
`ui::card::measured_hint` lays the hint out unseen before the peek opens and tells the dock the extra
height ([the dock](shell-dock.md#the-dock)). The card keeps that height while other words show, so it doesn't jump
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
the swap chain presents. NativeShell reuses the placement list: the surface keeps one for all its windows,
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
`loader` or `websocket`, or `nsh-engine`'s `net`, `updater` or `js-core` is turned on. With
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
no features to turn the loading code off; see [the pin](shell-pin.md#the-nativeshell-pin)), so a change that grants a host turns
that test red.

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
