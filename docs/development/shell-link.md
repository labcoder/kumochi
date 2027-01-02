# Link, pump and drawing host

[NativeShell shell guide](shell-nsh.md#shell-guide)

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
  Retry or Quit pick ([the tray](shell-dock.md#the-tray)). A link that can't retry and names a recovery (78, 79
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
does ([the flag](shell-lifecycle.md#the-draw-timing-flag)), and `serve` puts it in place of the refuser. A build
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
  to goes to the pump's speaker stops ([the hold owner](shell-dock.md#the-hold-owner)). Credit is granted only when it's more than zero.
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
  ([capture exclusion](shell-capture.md#capture-exclusion)): the lease puts that cover back when it ends, even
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
the binding below, [the dock's keys](shell-dock.md#the-docks-keys) and [the screen watch](shell-capture.md#capture-exclusion)
as their backends, `Escape` has the dock keys' plain-Esc lease (Held Esc in [the message box](shell-composer.md#the-message-box)), and
`Drawing` has [the drawing owner](#the-drawing-owners-port). `Dock` and `Tray` report `Unavailable(NoBackend)`. Windows' `Host::run` registers the marker
components on `AppOptions::components` (the dock's, the panel's, the app window's and the quit
question's). The root mounts the dock's at 0x0: a disabled, untitled window of its own class that
NativeShell initially adopts under its hidden host if the dock window doesn't exist yet.
The bind resolves the marker element's window after the mount batch and reparents the marker
from that host to the dock if needed, without waiting for paint. It refuses the host as a dock.
The marker's view has no visible rectangle, so the marker is never shown, takes no input and
covers no pixel. Only [the dock's placements](shell-dock.md#the-dock) move, show and hide the dock window.

When the pump starts, the reducer asks the bind (`presence::surface::Binding` for the dock's
slot) with `ANSWER` (1 s) to answer, and the root runs it on the UI thread with
`run_on_main_thread`. That runs after the mount's batch, so the framework has tried to adopt the
marker by then.

The marker keeps the parent it was adopted under. The root mounts it with one prop, so the pin
hands it its props in the mount's own batch on the UI thread, straight after the adoption's
`SetParent` (the pin's `native::component`, then `native::component_props`), before any closure
from `run_on_main_thread` can run. Closures don't always run one after another, though: the pin's
`WM_SIZE` waits up to 16 ms for the engine's layout and runs every closure that arrives meanwhile,
so one can run inside another's window call. The dock guards for that ([The dock](shell-dock.md#the-dock)). Its first `set_prop` records its immediate parent then, once a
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
outside ([The dock](shell-dock.md#the-dock)), so either window's end settles the binding and stops the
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
