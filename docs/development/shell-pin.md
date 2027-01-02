# NativeShell version and local patches

[NativeShell shell guide](shell-nsh.md#shell-guide)

## The NativeShell pin

The framework is consumed from upstream, `github.com/longbridge/nsh`, at one pinned revision:
NativeShell v0.12.0, `7b4d3a743925613d6b709ed111032741c7f49383`. Four of its packages are carried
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
`webview` or `media` features: its URL-loading, web view and media code is always compiled. A
remote image or web view is refused only by the capabilities the root declares, which grant no
network host, so keep them that way. It's carried under `vendor/` too (below). Its patch
runs the backend's four SVG image tests only with the `svg` feature, as the Windows backend's are.

The backend enables `dx12-shader-recovery` for Kumo. It implies `shader` and requires the
removal-safe wgpu-core used by the drawing renderer (see [render.md](render.md#the-carried-wgpu-core)).
An ordinary build with `shader` alone does not opt into replacement.
A device the Direct3D 12 watcher doesn't follow, such as one on Vulkan, isn't replaced either. Its
loss sets NativeShell's generic flag (`track_device_loss`); at the next batch, frame or paint the
surface lets go of it, drops it on a thread of its own and tells the app that shaders are
unavailable, so Kumo shows his plain picture until the app restarts. This spends nothing of the
Direct3D 12 replacement's one attempt. On any backend, the poll that reports a loss has already
destroyed the buffers of the frames it brought back, so a view asks for the loss right after it
polls, and reads and submits nothing more.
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

The shader renderer keeps NativeShell's choice of Direct3D 12 compiler, which is wgpu's default,
`Auto`: DXC when a `dxcompiler.dll` is on the DLL search path (a Windows SDK's folder on PATH holds
one), otherwise Windows' FXC (`d3dcompiler_47.dll`). With DXC the saved FXC output below isn't used.
If that `dxcompiler.dll` loads but then fails, Direct3D 12 doesn't start for shaders, and
NativeShell's next back end gets its turn. The shell doesn't take PATH out of its DLL search with
`SetDefaultDllDirectories`: the file dialogs run other apps' shell extensions in the shell's
process, and one registered by file name alone would stop loading. The drawing renderer asks for FXC
itself ([render.md](render.md#drawing-with-the-gpu)).

The engine's patch also makes the shader device's request smaller on Direct3D 12
(`Renderer::request_device`). The reference machine's driver charges every Direct3D 12 heap to the
process's private bytes in full, however little the heap holds, so two of the request's sizes cost
more than the data behind them:

- **Memory blocks.** wgpu places small buffers and textures in shared blocks. Upstream asks for
  `MemoryHints::MemoryUsage`, whose device-memory blocks start at 8 MiB, and the device's first
  512 KiB buffer took one. The shader device asks for `MemoryHints::Manual` with a 1 to 2 MiB
  range, below the 4 MiB minimum. The [carried Direct3D 12 backend](render.md#the-carried-wgpu-hal)
  then commits each resource separately. Vulkan keeps 4 MiB blocks without growing them.
- **Descriptor heap.** `max_non_sampler_bindings` is 4,096 where upstream asks for 65,536.
  Direct3D 12 makes a shader-visible heap that deep when the device opens. A shader view holds one
  bind group, which takes at most 7 of its entries (two uniform buffers, four pictures and the
  sampler's index buffer; Kumo's shader has no pictures and takes 2), and Kumochi mounts fewer
  than ten shader views at a time. wgpu treats a full heap as out of memory and the device is
  lost, so a change that mounts shader views by the hundred raises this first.

With the earlier 4 MiB blocks and smaller descriptor heap, the shaded release Gate shell's
private bytes on the reference machine went from 155.5 to 147.2–148.3 MB with the peek open
and from 165.3 to 158.8 MB with Chat open (27 December 2026, 40 s, three runs per state with the patch and
one or two without). The brain and both workers add 10 MB, so the whole tree read 157 to 158 MB
and 169 MB. When the computer is busy the shader can miss its wait and the cloud stays plain,
which reads about 6 MB lower. On NativeShell 0.12 the two 4 MiB blocks still cost much more than
the 512 KiB buffer and 64 KiB of staging they held. In one comparison, committing resources
individually brought the four-process peaks from 160.19 to 151.97 MB with the peek and 173.28
to 164.51 MB with Chat (31 December 2026, 40 seconds per state on the second launch). The
limits for the shaded cloud remain 160 MB with the peek and 170 MB with Chat (OSC-2098).

On Windows the shader renderer asks Direct3D 12 alone first (`backend_order`), so a computer whose
first adapter runs it never loads Vulkan. When that adapter is software (WARP: Haswell's integrated
GPUs, many virtual machines) or opens no device, NativeShell asks once more for Direct3D 12, Vulkan
and OpenGL together. That second request picks one adapter, a hardware one ahead of WARP. Nothing
retries another adapter after it, and a device it refuses leaves shaders unavailable, with Kumo's
plain pose.

On the Direct3D 12 path the pipeline worker can [reuse FXC output](render.md#the-carried-wgpu-hal)
from an earlier device or run. It opens a cache job only on that worker, never on the inline
fallback. The shell admits the profile on an ordinary settings snapshot and revokes it before
asking for an erase. A scoped Gate run uses its own launch folder and skips this cache.

The Windows backend reports the system's color scheme in the environment while the app
forces Day or Dusk, as the field's contract says, and resolves the app's appearance only for what it
draws itself (`system::dark`: the title bar, menus, the root's background, web views). NativeShell
does this itself since 0.12.0. Earlier versions reported the forced scheme, so the core and
`colorScheme()`, which resolve the app's over it, took it for the system's. Returning to
Match system then committed in the old look until the backend's next report, a round trip through the
engine thread that a `WM_PAINT` can beat (OSC-924).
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

The Windows compositor supplies ticks via `DwmFlush`. When everything that needs a frame asks
for a frame rate, NativeShell's ticker posts ticks at the highest requested rate
(`Surface::frame_rate`, `window::Cadence`). The Windows patch lets it take a slot up to 3 ms
early, or half a period if that is shorter (`Cadence::paced`), so dispatch jitter does not turn
a 24 Hz float on a 144 Hz display into alternating short and long gaps. A slot taken early keeps
the phase, and late ticks do not trigger catch-up frames. Uncapped drivers, frame clients that
ask for no rate, explicit frame requests and FPS diagnostics still take every tick. The macOS
display link can also honor rate requests from keyframe frame callbacks and treats queued batches
as uncapped.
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

`nsh-core`, `nsh-engine`, `nsh-platform-windows` and `nsh-platform-macos` are carried under
`vendor/`. Their published 0.12.0 packages name the pinned revision as their source. Each
`patch.diff` records the changes from that package, including restoring its NativeShell sibling dependencies to the
same git revision. The root patches the existing `longbridge/nsh` source rather than adding
a fork. `cargo xtask check-vendor` checks the resolved paths and patch records. On an
upgrade, re-vendor the packages and their Apache licence, then reapply or retire the patches.

The Windows UI dispatcher keeps work in an owned FIFO for each dispatcher window. Its messages
carry only a wake, and callbacks run after the queue lock is released.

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
initial focus and both buttons stay outside the scroll. On Windows, scroll keys
move the scroll view around the focus while it can move that way, then the one under the pointer;
native text fields keep their keys.
The scroll window still clips painting and hit testing, and hidden or disabled controls still
take no Tab stop. The setting applies to one viewport: an outer culling walk doesn't enter
a newly mounted retained scroll, and retaining an outer form doesn't keep an ordinary inner list.
Chat history, Tasks and the model picker list keep their existing culling or virtualization.
Upstream `58f2f641` still culls these
views before building the native Tab order; the opt-out is recorded in the `nsh-core` patch.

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
NativeShell's Windows backend does this itself, by the control's own window. For a button or a
link in a window that isn't active it records the focus and leaves the keyboard where it is until
that window has it again (`keyboard::restore_stop`).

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
tests and the engine's integration target only for changes under `vendor/`, in a disposable
NativeShell source tree at the pin.
It verifies that the recorded patches reproduce the vendored source and unit ledgers.
Two of NativeShell 0.12.0's own core tests take Unix paths for granted and fail on Windows
(`bytes_in_memory_decode_at_another_size_without_a_download_slot` and
`an_asset_program_resolves_within_the_asset_directories`); CI skips them by name until the next
upgrade. It also leaves out the engine's `websocket::` tests, which need NativeShell's `websocket`
feature; Kumochi builds without it.
The source tree supplies the gallery and compatibility fonts, engine example apps, and the
Android `Native.java` event table. This checks the real Java codes against every Rust kind
without building Android. To run both by hand, the WebSocket tests included, use the commands below.
Keep the source-tree manifests and licence: the recorded manifest and licence changes are
against the published packages, not the source tree. With `nsh_src` set to the absolute path
of the clean pinned tree, run from Kumochi's root:

```sh
for crate in nsh-core nsh-engine nsh-platform-macos nsh-platform-windows; do
    git -C "$nsh_src" apply --directory="crates/$crate" \
        --exclude='*/Cargo.toml' --exclude='*/LICENSE-APACHE' "$PWD/vendor/$crate/patch.diff" || exit 1
done
cargo test --locked --manifest-path "$nsh_src/Cargo.toml" -p nsh-core -p nsh-engine \
    --features nsh-core/shader --lib
cargo test --locked --manifest-path "$nsh_src/Cargo.toml" -p nsh-engine \
    --features websocket --test engine
```

The macOS backend activates the app before one of its windows comes front, unless the app is
already in front: `focus()` takes the keyboard, and `show()` asks macOS for it. `NSApp.isActive`
is also true while a panel that does not activate the app (the dock card) has the keyboard and
another app is in front, so NativeShell asks the workspace too (`in_front`), and a window shown in
that state takes the activation as `focus()` does (`keyboard_in_inactive_panel`). So Open as window
from the card comes front with the keyboard (OSC-1868). This is NativeShell's own rule since 0.12;
the copy changes nothing here.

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
clamps and zoom. A reader move on a viewport with a `reader_scope` sends the viewport as it left
it and how far it moved (`scroll::reader_sample`). The frames show a trackpad's movement about
one event late, so when the fingers lift the list still has some points to go, and from then on
the backend reports where they left it. The lift sends the sample for that last stretch
(`scroll::lift`) and the frames that get there send none, so a swipe that stops dead saves the
place it comes to rest at (OSC-2164). What the frames have still to show is dropped only after
the move that shows it (`scroll::caught_up`): a snap, a pull past an edge, or momentum that
begins while the list is still short sends that stretch once. A counted scroll command drops trackpad input not yet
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

On the Mac a held Return also submits once, and never in a field the focus moves to under it
(`text_input::on_return`, which asks `navigation::current_repeat`). The macOS workflow runs
`text_input::held_return`. Android's `Native.java` stops at `READY`, so
`androids_event_codes_follow_the_kinds` leaves out the appended `InputWrite`; upstreaming it needs
one line there.

The inline row shows a refusal even before `ReadyToSubmit`. If the link drops before
Commit, the row says it can't accept a key while offline. Once entry is usable again
on that visit, it says “Couldn’t verify this key. Try again.” once, without resending.
After Commit the saved state decides: an unknown save isn't a refusal, but the same
attempt can still report one after the saved key is read back. Replaying a request
doesn't restore a refusal that editing dismissed.

On Windows, a field with `autoFocus` takes the focus only once something shows it: its views aren't
hidden and its window is open and not minimized. Upstream takes the focus as soon as the field is
attached, so a field in a hidden window took the typing meant for a visible one. It waits up to 30
frames. An explicit focus elsewhere, a blur or its removal ends the wait. A held Return submits
once, and never in a field the focus moves to under it. CI runs `text_input::focus_tests` and
focused ordinary RichEdit checks with the pinned gallery fonts.

On Windows, deleting the last text marked with a language can leave its colour at RichEdit's
insertion point. Changing the host's default colour then misses the next letter. When the text
colour changes in an empty field, the Windows patch sets just that colour on the collapsed
selection too, without adding an undo step or changing the keyboard layout.

On Windows, changing text size need not change display scale. RichEdit keeps explicit formats
on existing runs and paragraphs even when its defaults change. The field compares the resolved
font size, letter spacing and line pitch as well as display scale, and reapplies changed metrics
to the draft after any composition ends. A one-line draft then fits again when text shrinks.
After reflow, the field restores the scroll offset, no farther than the text's end. If the
insertion point was in view, the field scrolls just enough to reveal its line. This uses the
character's position because RichEdit can ignore a request to reveal the caret while Windows
Settings has focus.
It reveals the line again when the layout changes the box's size, which comes after the new text
size. Typing scrolls as RichEdit does, by whole lines, so a box that doesn't hold a whole number of
them can show part of an empty line under the draft.
On Windows, Tab and Shift+Tab select all the text of a field they reach, as Windows' dialogs do.
Letters typed over a draft in the message box replace it, and one Ctrl+Z brings it back.
The Windows `a_draft_` tests type into a focused field and check existing text after a theme
switch, the typing position in a scrolled draft as text grows or shrinks, and the final metrics
after a simulated composition.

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
handshake"). Plain values and
JS carry stamp 0. The Debug of
both types prints the length, the stamp and an edit's range, never the text, as does that of
`EventPayload::Text`, the event that carries an edit. `EventPayload::Text` and `StampedEdit` also carry
`splice`, the `InputSplice` an edit replaced in the text before it, for the box's clear
(custody.md, "What an edit replaced"). It is `None` wherever a field can't say. `InputSplice::then` joins two edits into the one range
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
not in a later selection command (`InputSplice::selection`): a caret where joined words only go
in ends past them, one in front of words they replace stays in front, and a selection that ends
there stays as it is. A join is one undoable edit; an ordinary replacement still resets history
so Undo cannot reach another draft. Unstaged fields do not request results.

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
value's `Drop` run as they are freed finds no hold. The same abort makes the component-failure
display test-only in release: any other panic in a component still ends the shell, and so would
one inside NativeShell's SVG guards. Only SVGs shipped with the app may reach those guards
(OSC-1731); the Mac tray icon is the only caller. Markdown images show as text links even while
streaming, and answer diagrams go through the checked picture worker and return as RGBA pixels,
never as SVG image sources.

NativeShell's `ListLayout::follow_end` is a bound setting that `None` turns off, so Chat keeps one
list as the reader arrives at the end or leaves it, with the tasks that list's scope owns, such as
Page Up's measurement (OSC-1735). The core's patch makes following start from the end a laid-out
list has when it is turned on, so a row growing in that commit is followed; upstream anchors at the
grown end and stays a line short. A followed list also stays at its end when rows above the
viewport shrink while rows in view grow by as much, and goes back to the end when its last row
shrinks below its estimate. The first comparison allows `PIN_SLACK`, because the new end and the
old one moved by the kept shift round separately: without it a reader resting a little short of
the end was pulled there when only a row above shrank. And a reported offset at either end of the range is taken as it is:
within its 2 pt rounding slack (`PIN_SLACK`) upstream keeps the core's own offset, so a reader's
last 2 pt to the end left the list 2 pt short of it, and a 1 pt threshold unmet.

The copy also carries NativeShell's own nsh#9397, merged after 0.12.0: the row a scroll to an
index goes to is rendered until it is measured, wherever it is, and the list follows it until
then. Chat returns to a place with one such scroll, to a row and a depth in it. Without those
lines a new list placed the row by its 82-point estimate and counted a depth past that in the rows
under it, so Chat reopened some rows down when it was closed deep in a tall message with enough
rows after it. They leave with the upgrade that has them.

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
samples (`scroll::tests::reader`, below), its file requests, the focus a closing dialog gives back
(`a_dialog_the_app_closes`, `keyboard::tests::a_modal_`), its backdrop placement reuse
(`render::tests::backdrop_placements_reuse`, which skips without Windows 11 and Direct3D), and when
a fill counts as settled (`shader::host::tests`). The rest run with
`cargo test -p nsh-platform-windows --lib`, with NativeShell's `examples/gallery` fonts and animations copied to `examples/gallery` at the
repository root.

A window with a DirectComposition tree draws only what changed unless its last frame placed a
composed item (a web view or a component's visual). Upstream draws such a window whole for as
long as the composition lives, and a transparent window's composition lives as long as the window.
The frame that first places an item may be partial, so it asks for a whole frame after it: what it
left outside the damage is in the base, under the item. The layers' swap chains, two
window-sized buffers each, go with the last composed item instead of staying until the window
hides. An item inside a subtree drawn with perspective is not shown, since a visual takes no
perspective, and starts no layer: upstream still started one, which the release would drop in the
frame that drew it. Shader views on their own visual (OSC-1683) build on this.

Each shader view reuses upload buffers instead of asking wgpu to stage its built-ins and
uniforms on every frame. The frame copies only changed blocks before its draw. Its upload
buffer starts mapped and is free again when the GPU has finished and wgpu maps it for writing.
If an upload fails, the view skips the draw without reporting it as ready. It tries again on
the next visible frame unless the device is lost. A new renderer starts with an empty pool.
Kumo reads size and scale but not the clock; `animated()` detects
direct reads of `nsh.time`, so don't read it through an alias. With Kumo working at 144 Hz
on Windows, this saved 0.068 ms of UI thread work per present (11% across four pairs).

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
id, viewport, offset and displacement. The backends name no row. When the engine installs the
offset into a list with no scroll of its own still on the way, it adds the row that list starts
in at the reported offset and how far into it (`ListScrollPosition`), provided one of the list's
cells shows that row now; a receipt whose offset isn't installed carries none. A thumb can jump
to rows no cell shows, which the list places only by its estimate or by a size it kept from a
cell since reused, at another width or text size perhaps: that receipt names no row, Chat keeps
the place it last verified, and the next row layout measures the place (`Viewport::Unseen`).
The engine rejects an obsolete visit before
changing the viewport. The handler may measure the offset only when the engine installed it and
no newer command superseded it. If the current list's offset was installed but its geometry
was unavailable, or the sample's mapping or viewport size is stale, Chat pauses and measures the
viewport afresh instead of trusting the sample. A receipt of the mounted host whose offset
wasn't installed says which way the reader went, not where the list is: a scroll of the list's
own or a command still on its way decides that, and Chat resumes following on no such receipt.
While following the newest page, Chat checks where the list actually went before detaching.
A Mac trackpad can finish a held move with the new host id just before the jump takes effect:
the jump still puts the viewport at the end. A fresh swipe during a growing answer moves it
away from the end even with the list's relative adjustment pending. If a row lands first or
the end can't be measured, Chat pauses and measures again with the new rows.
After either kind Chat looks at the list one frame later, when the rows that came into view are
bound, if nothing has moved it meanwhile; a swipe that stops there sends no later sample.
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

The `nsh-core` patch lets `native_id` take a reactive value. Chat binds the viewport's
ID to the mapping instead of rebuilding its contents when the mapping changes.
This keeps focus on an older answer's controls when a later answer finishes, while a
scroll sample from the previous mapping still carries its old ID, and the engine refuses it.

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
