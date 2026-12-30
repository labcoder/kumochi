# Kumo

Kumo is the presence's character: a soft 3D cloud with eyes. What he shows and how he moves lives in
`crates/shell-core/src/presence/kumo/`: plain Rust, with no UI framework and no platform code, so it
runs the same on Windows and macOS. `frame.rs`'s `FrameState` is one frame's pose: the body's squash
and lift about its bottom centre, the two eyes, blush, and the mood's inner light and rim.
`FrameState::IDLE` is the still pose a resting Kumo shows. The app draws the pose with a shader
([The shader Kumo](#the-shader-kumo)).
## The pull

NativeShell's pull is built but off: `PULL_ENABLED` in `crates/shell-nsh/src/shell/pull.rs` is
`false`, so Kumo takes no press on the peek and the pump admits none.

- **One owner.** `KumoPull` holds the press's stamp, the perch it took Kumo from (`Origin`) and
  his pose. The pump decides it and the peek's view draws it, so a view that goes ends nothing
  and the next one draws him where he is. A pull from the dock holds the peek open and the dock
  in place; one from another app holds neither.
- **The press.** An input surface asks with the press's stamp (`PeekPointer::ask_kumo`), and takes
  the pointer and plain Esc only when the pump's grant (`Dock::grant_pull`) finds that press still
  waiting. A press that ends first is `Aborted`. A held one ends once: `Up`, `Escaped`, or `Lost`
  for anything else. A step with another stamp does nothing.
- **Shutdown.** `Dock::cancel_pull` gives back the pointer and Esc before the quit waits on
  anything, and the pump drops the picture at the next step it hears.
- **On Windows** the dock's proxy takes the bar drag's capture, watch on the button and plain Esc
  lease ([the bar's drag](shell-nsh.md#the-dock)). Only a mouse pulls: a touch or pen tap reaches
  what Kumo stands on. The peek's leave is held back while the pull has the pointer and told as it
  ends. A new opening of the peek, a panel over it, a moved dock and a display change each end the
  pull as `Lost` (`DockGeometry::keeps_pull`), and so does a link on its way out, even if the pump
  is stuck. An Esc still queued behind the release wins over it. `Up` can drop him, so it is told
  only once capture and Esc are both given back, and a give-back that fails is `Lost`.
- **On the Mac** `AppKit` sends the pressing panel the whole drag, so the grant takes only plain
  Esc, and with Esc refused there is no pull (the bar's drag goes on without it). An Esc the system
  keeps as he is let go makes that release `Lost`. The 100 ms watch on the button starts with the
  press, so a release no panel hears ends it. The input panel grows once to hold the whole perch,
  open or not, and paints only the rows of his body inside the work area: the menu bar hides him,
  and every clear pixel still passes its click through. With `ALPHA_PANEL` off he takes a press only
  where the peek does. The same changes to the peek and a link on its way out end the pull as
  `Lost`. A Space change does not: the panel is on every Space.
- **Esc.** `Hold::pull_escape` runs before the ending is told: it ends a hold under way, or revokes
  a released one's audio tail, and wants a fresh chord either way.
- **The body.** `Lift`, in `crates/shell-core/src/presence/kumo/lift.rs`, keeps the grabbed point
  under the pointer while his width springs to 48 points, then springs him home from the pose he
  had. A grab on the way home holds the point it took on the body as shown. A pose is worked out
  from the instant, so no frame rate changes it, and reduced motion goes straight to the end. While
  the body moves, every refresh draws, whatever Kumo's rate (`Presenter::set_carried`); a grip held
  still asks for no frame.
- **His own window** (`ui/kumo/away.rs`) is what shows him off the peek: small, transparent, never
  focused, and passing every click through, since the press's own surface keeps the pointer. The
  peek's mount opens it for a pull and shares its picture with it, so he has one face. It holds him
  at his widest and only moves after that, once a commit, through its marker (`Dock::place_kumo`) in
  physical pixels. The peek goes on drawing him until this window is on screen, has drawn a frame,
  and has made a move to where he is that the system took. Then, in one commit, the peek leaves his
  body out and this window shows it. The trail there fades as he goes, and then the peek's empty
  picture rests where he does at home and changes with nothing he does, so carrying him doesn't draw
  the dock again. Its box goes there 200 ms after it empties, since a box moves a frame or two
  before its last picture is off it. Once he has been 24 points away the trail stays hidden, because
  he swings past his place on the way home. It fades back in as he comes to rest, when he can no
  longer swing more than 2 points from it (`Off::trail`). He lands on the pixels the peek draws him
  at and goes back the same way: one commit gives him to the peek and empties the window, which
  closes two frames later. If it can't open, the peek draws him throughout, cut off at the dock's
  edge, and only the next pull asks again. The mount lasts while he is away, so his window outlives
  a peek that closes, and he then flies into the bar. The label for the window under him hangs below
  his floor in the same window.
- **Captures.** Sitting on another app's window he is left out of a capture: `Slot::Kumo` covers his
  window, hidden or shown, and a capture that can't find or cover it is refused. Windows drops a
  window's exclusion as it hides, so one hidden under a capture stays hidden until that is over
  (`stand_kumo`), and then stands where he belongs by then (`seat::uncovered`). The pump also
  refuses one while he is in the hand, settling or flying home, while the puffs' sheet is open, and
  while his window is open with nobody seated or he sits with none (`KumoPull::blocks_capture`). It
  refuses a pull while a capture may still take a frame or its windows aren't restored, so neither
  window opens under one. The handle on a seated Kumo (below) has no slot: it is off the screen
  before his window is covered, or the capture is refused, and it is back once that is over.
- **Another display.** His size in the hand is 48 points of the display the pointer is on, so it eases
  to more or fewer pixels as he crosses (`KumoPull::over`). The Mac has one unit for the whole
  desktop, so nothing changes there. The label is as big as text on the display of the window it
  names. His window is sized once, with room for both on the display of the largest scale: the label
  under him or over his head, and him at the widest his spring takes him. It works out how many
  pixels make its own point from its laid-out width. The window's reported state has the size Windows
  suggests for the new display until he has been still a moment. shortcut: a display of a larger
  scale plugged in while he is away can cut him off there until he has been home.

## The label

While he is over a title bar that has room for him, a label under him names the app: "Drop on
Notes". `Perch` (`crates/shell-nsh/src/shell/perch.rs`) decides which window, and `shell/seat.rs`
runs it over the real ones, both on the UI thread, where the pointer and the watches on other apps'
windows live. The pump hears what came of it.

```mermaid
sequenceDiagram
    participant P as Pointer
    participant S as Perch (UI thread)
    participant K as KumoPull (pump) and view
    P->>S: Move
    S->>S: read the window under it, at most every 50 ms, and watch it
    S->>K: Move, then the offer if it changed
    K->>S: the label is on screen
```

- **At rest.** The held button's own check reads again under a still pointer, for a move that came
  too soon after the last read. A watched window that moves or goes is read again at once.
- **One watch.** The last window's watch ends before the next one's begins, and a window that can't
  be watched isn't offered.
- **Always readable.** The label hangs under him, or goes over his head where the work area ends
  too soon below. It is centred under him wherever all of it fits in that work area, is moved in from
  a side only as far as it must, and is cut short if it's wider than the room there (`hung` and `row`
  in `ui/kumo/away.rs`). Its room grows with the person's text size (`label_room`), read as his
  window opens. So a window whose label was drawn is one the person could read. A title bar that
  reaches onto another display takes him only on the part on the window's own (`seat_target`).
- **Asked from inside.** A native call can deliver a watch's notice or a pointer message from
  within itself. Both only join a queue, which the call further up serves in order.
- The label is screen text: it is drawn, its `Debug` prints a length, and nothing logs it.

## The seat

Let go over the title bar the label names, Kumo sits on that window and stays with it. `Perch`
decides it and `shell/seat.rs` does it, still on the UI thread, where his own window lives too.

```mermaid
sequenceDiagram
    participant P as Pointer
    participant S as Perch (UI thread)
    participant K as KumoPull (pump) and view
    P->>S: Up, with the pointer and Esc given back
    S->>S: take only the window that label named
    S->>K: Landed, or Up and he goes home
    Note over S: that window moves
    S->>S: move his window and put it above the host's
    S->>K: Perched, with where he is
```

- **Only what was shown.** A release takes the one window whose label had been drawn. A window that
  went, changed hands or was never named sends him home, and so does one his window can't be put
  directly above as he lands.
- **One owner of his place.** Every change of the seat has a higher `Perched::revision`. The view's
  poses carry the revision they were worked out from, and one from an older revision is dropped, so
  a late frame never takes him back, even to the same pixels.
- **Covered.** `place_above` puts his window directly above the host's in the stacking order, so
  what covers the host covers him. On the Mac it only keeps his window the nearest of ours: another
  app's window that ends up between the two covers the host and not him, until the host is next
  raised (`platform/macos/above.rs`). A host that is off screen for now hides him and keeps the
  seat.
- **Refused.** The system can refuse to move his window or to put it above the host's. Either is
  looked at once more, since a host sliding off with its Space refuses too, and a second refusal
  sends him home: he is never said to be where his window isn't.
- **Picked up again.** His window passes every click through, so a second one, the handle, takes the
  press (`handle.rs` in `platform/windows/dock` and `platform/macos`). It is as big as his body, has
  pixels only where his body is, so a press beside him reaches the app, and sits between his window
  and the host's. It is there only while he sits still where he can be seen (`Hosts::grip`). If it
  can't be put there he keeps his seat, and the next change of the host tries again. It goes with his
  own window, and one the system won't hide can take no press either, so nothing he isn't on takes
  one. The press asks for a pull as one on the peek does, naming the seat's revision. The pull's
  first step takes the handle away and raises him above every window, before the puffs' sheet goes
  behind him.
- **The handle on Windows** only takes the press. Once granted, the dock's proxy holds the pointer
  for the rest of the drag.
- **The handle on the Mac** is a panel whose pixels are the faintest shade that takes a press. It
  gets them only once the screen's own list shows his window, then the handle, above the host's
  (`stands_above`), and loses them before the two are ordered again. A move changes no order, so it
  follows his host with them on, and is drawn again only for another shape. `AppKit` sends the
  whole drag to the panel that was pressed, so while he is pulled off his seat it stays, clear, and
  goes as the pull ends. NativeShell runs the view's poses inside a transaction of its own, and the
  system hears of no order made there until it ends. So the pose that has him at rest on his seat,
  which brings the handle up, is served in the main queue's next turn (`Dock::after_frame`).
  Whatever is asked of the seat meanwhile waits behind it, and no press takes him. While Kumochi is
  hidden there is no handle and nothing is ordered, and he
  keeps his seat; the host's watch tells as it is shown again, and he is put there. shortcut: macOS
  tests a press by whole points (seen on 26.5), so on a display of two pixels to a point up to one
  pixel along his outline can go to him or to the app.
- **Given back.** `Perch::lift` keeps the seat and its watch while he is in the hand. Esc, a lost
  press and a click (`PullInput::Clicked`, a press that never went past a tap) each give it back
  where the host is by then, unless that window is gone or the dock is open. Any other release that
  lands nowhere ends it, and he goes home.
- **The end.** The host closing or being minimized, a title bar too small for him, and the dock
  opening its peek or its panel each end the seat (`Perched(None)`). He flies home from where he
  is, above every window again.
- **A new task from there.** The first double tap after a drop opens New task instead of Kumo's
  chat, its box [linked](custody.md#a-new-tasks-link) to the app he sits on. Once he has landed,
  `seat::name_app` looks the app's name up on a thread of its own, and `KumoPull` takes it only for
  the seat that drop began. With no name by the double tap the box has no link. One drop starts one
  task, so the next double tap opens his chat, and so does one with him in the hand. A host that is
  covered or on another space still counts, since he keeps that seat.
- **Another scale.** His window keeps the dock's scale it opened at, which on the Mac is also the
  unit of every place on the desktop. When the dock's scale changes, the seat ends and he is on the
  dock at once, with no flight.

## The drag owner

`DragOwner`, in `crates/shell-core/src/presence/drag.rs`, turns a pointer's events, Esc and capture
losses into one ending per drag. The bar's drag runs on it (`drag/bar.rs`). Each press that starts a
drag gets a new generation. While a drag is live, another press starts nothing.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Live: press, a new generation
    Live --> Live: move with a button held
    Live --> Idle: the initiating button's release, Released
    Live --> Idle: Esc, Cancelled
    Live --> Idle: another button's release, a move with none held, capture taken, the window closed, or no release by the end of its own capture loss's dispatch, Lost
```

- **A capture loss** applies only to a drag whose press came before the loss was emitted. Both are stamped from one UI-thread input sequence where they're produced, never when they're drained, and no two stamps are equal, so one queued during an earlier drag can't end the next.
- **On Windows** the dock's proxy takes capture, and any `WM_CAPTURECHANGED` during a drag ends it as `Lost` at once. The button's own release ends the drag before the proxy gives capture back, so the change that follows finds no drag. The Mac takes no capture: AppKit sends the pressing panel the drag and its release.
- **A loss named as the initiating button's own release** is a rule neither dock uses: neither sends one or calls `reconcile`. The owner holds such a loss, because the release that follows in the same dispatch is the ending, and `reconcile` at the end of that dispatch ends the drag as `Lost` if none came.
- **After the ending,** every event is ignored until the next press: a late release after Esc, a second Esc, or a loss after a release.
- **Only `Released`** may have effects, and the caller still validates the drop. `Cancelled` and `Lost` never do.

## The carry

While Kumo is in the hand away from the dock, shell-core's `Candidates`
(`crates/shell-core/src/presence/carry.rs`) decides when to read the window under him and when to
change the watch or the label. `Perch` supplies the native reads, the watch and the queue drains.

- **The candidate** is read only when the watched window changed, or when the pointer has moved and
  `READ_INTERVAL` (50 ms) has passed since the last read. A move the interval holds back is read by
  the held button's own check, so the label settles under a resting pointer. Each read is `host_at`
  under the pointer (presence.md, "Perch hosts"), then `seat_target`, which accepts the point only
  inside the window's caption and clear of every caption button. The frame and the client area are
  no candidate.
- **One watch.** `perch::target::Targeting` says when that's a new candidate, and the old watch goes
  before the new one is armed. A watch that can't be armed ends that generation, and an event for
  any other generation changes nothing. A change of the watched window reads again under a still
  pointer, so one that moves away or closes clears or replaces the candidate.
- **The label** changes only when the watched window's title does. An empty or unreadable title shows
  the fixed "Drop on this app".
- **Endings.** Every end of the drag, and Quit, ends the carry: `Targeting` forgets the drag, the
  watch unhooks and the label clears.

## The seat's rules

A drop seats Kumo on the window: 32 points wide, no card. The rules are in shell-core
(`presence/perch/seat.rs`, `place.rs`'s `stand` and `carry.rs`'s `land`), and `Perch` runs them.

- **The offer.** `seat_target` is `drop_target` for a window he can stand on, so the label never
  names one that would refuse him.
- **The drop.** `land` takes the generation whose label was showing. It drains the queue, reads the
  release point once and drains again. Another window under the point, a label for another
  generation, a window that went, or an Esc or Quit in either drain ends in no seat. It never arms a
  window, so closing the named one can't drop him on what was behind it. That carry is over either
  way. Drag generations only grow, so a late read or drop of an earlier one changes nothing.
- **Cancelling.** `Event::Cancel` names no drag: it ends whatever carry is under way. The pull's
  owner checks a stamped Esc against the live drag when it delivers it, inside `land`'s drains too,
  and only then sends `Cancel`. A late Esc from an earlier drag must never reach the carry.
- **The watch.** The `Seat` keeps the carry's generation, and the caller keeps that watch running
  for as long as the seat lasts. A move the last drain found makes the first look read again.
- **Where he stands.** On the middle of the window's top edge. With no room above, as in a maximized
  window, he stands inside the title bar on its bottom edge. Beside the buttons, on whichever side
  they are, he keeps 4 points clear, and he stays inside the work area. With room in neither place
  the window isn't offered. Every size uses the DPI of the display the facts name.
- **A look.** After any number of changes, `look` reads the window at most once and gives one answer:

```mermaid
stateDiagram-v2
    [*] --> Shown: land
    Shown --> Shown: Stay, or Move to the new place
    Shown --> Hidden: Covered
    Hidden --> Shown: Move
    Shown --> [*]: Home
    Hidden --> [*]: Home
```

  - **Covered** hides him and keeps the seat: the window is on another space, other windows hide his
    place, or the screen cuts off the part of its title bar he needs.
  - **Home** is final: the window closed or minimized, can't be read or isn't the same window, went
    full screen, or its whole title bar is too small for him. `call_home`, for the dock opening, ends
    the same way.
- shortcut: a window without a caption that fills the work area reads as full screen, so a borderless
  app gets no Kumo while maximized. By their toolkits' source, on Windows that is a WPF window with
  `WindowStyle="None"` and a frameless Electron one with `transparent` or `thickFrame: false`. Chromium
  windows and Electron's ordinary frameless ones keep the caption style, so they aren't affected.

## The native bridge

`Input`, in `crates/shell-core/src/platform/input.rs`, holds the UI thread's one input sequence, with
no operating-system calls. Both systems' pointer code stamps each press on the bar or on Kumo with
its next value (`Input::stamp`), so no two presses share a stamp and each later step says which press
it belongs to.

## The puff trail

`Trail`, in `crates/shell-core/src/presence/kumo/trail.rs`, is the puffs a pulled Kumo leaves
behind him in NativeShell: at most three small clouds with no face, in place of a stretched
line. It owns the travel that earns them and their expiry, and nothing of the drag. NativeShell
draws them behind a pulled Kumo (`ui/kumo/puffs.rs`), with the pull's switch off.

- **Its owner** calls `accept` with where the pulled body shows, `end` when the pull ends, however
  it ends, and `sample` on each frame while `has_puffs`. A puff keeps its slot in what `sample`
  gives for life, because the box that draws a slot moves a frame or two before it is shaded.
  Lengths are logical points in one space that stays put for the whole pull, such as the desktop's,
  so a window that moves with Kumo can't be that space. `bounds` is the area a puff may start in.
- **Earning.** A puff takes 25 points of travel and at least 52 ms since the last one. A step under
  0.55 points is jitter, and a pause of 120 ms starts the travel again. A puff starts behind him,
  clear of his face, and isn't made within 9 points of the bounds' sides or 8 of their top or
  bottom.
- **Fading.** A puff drifts and fades over 305 ms. Turning back retires the earlier ones in 86 ms,
  and one the body comes back over goes at once. With three out, a new one takes the oldest's
  place only in its last 40 ms. Day's puffs start bigger, show sooner and keep further off than
  Dusk's.
- **Rest.** After `end`, what's out fades and nothing more is earned. Once `has_puffs` is false
  there's nothing to draw. With reduced motion there is no trail.

The numbers are the approved study's. The tests compare against what its own motion code gave.
`sample` returns a fixed array and allocates nothing.

### The puffs' sheet

His own window moves with him, so it can't hold what he leaves behind. The puffs show on a second
transparent window, the size of the display he is on, which passes every click through, never takes
focus and sits directly under his (`Dock::place_puffs`).

- **Its size.** It opens at the display's own bounds, so it is drawn whole once, and moving it under
  his window only sets its order. NativeShell fits an opening window to the work area, so the
  vendored Windows backend excepts a frameless one asked for over a whole display. shortcut: with
  displays of different scales its place in points can differ from NativeShell's, so it can open
  fitted to the work area, or on the wrong display, until that move; upgrade if a pull there drops
  a frame.
- **When it is there.** It opens the frame after his own window first shows him, so opening two
  windows isn't one frame's work, and the first puff is earned from then on. Taken again while the
  sheet is still up, he earns none until his new window has shown him for a frame, and what is out
  fades. It stays while he is held, since a window takes longer to show than a puff lives. Once he
  is let go it closes with the last puff, and at once as he lands on another app's window, since
  his own drops to that app's level, or as the dock's scale changes. While it is open no capture
  runs, because nothing leaves it out of one.
- **Its three puffs** come one a frame once the system took the sheet's first move, because opening
  it, that move and each puff's first draw are each a long part of a frame. The first can show
  while the others are still to come.
- **When it draws.** Nothing shows until the window is on screen and the system took the latest move, under his window once that shows.
  Each puff is a small box of its own with Kumo's shader and light, so the rest of the display
  costs no shading, and one with no puff in it isn't drawn again. With nothing left to fade, no
  frame is asked for and nothing redraws.
- **Taking turns.** Shading all three in one frame is about a fifth of an ordinary carried frame's
  work, so on a fast display they take turns to change, each still at least 48 times a second while
  frames keep up: over three frames at 144 Hz, over two at 120, and all in every frame at 60 or
  where the display doesn't tell its rate. Only a frame moves the turn on, not a step the pointer
  brings between two. Frames can come slower than the display's rate, late or beside a display of
  another one, so a puff that has waited too long changes whoever's turn it is. That is best effort:
  at a steady 130 Hz on a display that says 144 a puff can wait about 23 ms, and one missed frame
  can hold up a change. A puff's first and last pictures are drawn in the frame they are due.
- **A new puff in an old one's place.** Its box moves there a frame or two before the old picture is
  off it, so the box is hidden until then. The new puff's own picture takes as long to come.
  shortcut: a renderer that falls further behind than that can still show the old picture for a
  moment, here and as the peek's trail ends.
- **Another display.** The sheet moves there with a fresh trail, since what was out was left in the
  other display's points. Once he is let go the sheet stays where it is, so what is out fades there
  while he flies home.
- With reduced motion, or with no shader, no sheet opens. If it can't open, he is pulled with no
  trail.
- shortcut: the Mac names only its primary display, so a pull onto another has no trail.

## Expressions

`Presenter::present` takes what the surface was told (`Told`: the current facts, and what follows a
completion's hop or a reply's Done window, and when), monotonic time, motion preference and voice level. It returns a mood, its localized word, a renderer-independent `FrameState`, and either
a request for a paced frame, a single absolute wake deadline, or no wake until the facts change.
The deadline is the earliest of a blink, a still Done's end and what was told to follow, so a
change no event marks still lands without a frame loop.
Renderers can read the body, eyes, light (sRGB), opacity, saturation, mouth and rain directly;
they don't have to infer a state from a color or sample a rendered image.

Only a connected link can show activity. Confirmed listening wins over speaking; speaking wins
over the current run or notice (Thinking, Working, Done, Needs you, Something failed). Voice off
shows Quiet only when there's nothing else to show; otherwise the fallback is Ready. Done lasts
1.5 seconds from completion. Needs you and Something failed remain until cleared, but stop moving
after four and five seconds respectively. These intervals start with the event, not when the
surface first draws it, so a hold can't restart them. Reduced motion still wakes once to retire
Done. With full motion a Ready presenter sleeps between short blinks, every `IDLE_BLINK`; a
surface can stop that blink at rest with `set_idle_blink(None)`. NativeShell does while Kumo sits
in the panel's header (`HEADER_BLINKS` in `ui/kumo.rs`, off for now), so a header Kumo at rest
wakes nothing; the peek still blinks.

A presentation steps motion only across a gap the one before it asked a frame for. After a rest,
whether a deadline's wake or new facts after no wake at all, it steps nothing, so a state that
changes after any rest eases from the pose on screen instead of landing on its target at once.
A notice's age is still read from `now`. A gap that ends in a new state doesn't count toward its ease: the
face starts easing from the last pose drawn, however late the frame came, and an ease the
late frame cut short isn't finished unseen. An animator made in a voice mood starts that
mood's blink schedule, as one that changes to it does. Tests hold the rules: Listening after
three seconds of rest starts from Ready's eyes, which failed while the first frame stepped the
whole rest; Done arriving on a frame two seconds late starts from Working's eyes, or from
Ready's lids when Working had drawn only its first frame; a Working whose
pose has settled keeps bobbing; and a Kumo that starts in Listening blinks.

### The presenter's clock

`Presenter` runs on an absolute clock. What an instant shows is a function of the seconds since
the last change of state and of each state's own clock. It isn't a sum of the frames that
happened to be drawn, so Balanced's calmer ambient pace, which a 144 Hz display fits to 36
frames a second, shows the same pose at the same instant as every refresh would, and land at the same
time. The presenter owns the pacing too: `admits` says which display frames the pace for Kumo's
focus lets through ([frame-rate.md](frame-rate.md#kumos-rate)), and a presentation that asks
for a frame arms it. The face's delta-stepped `Animator` sits inside, out of reach, so the two
clocks can't mix: one pose table and one `FrameState` serve both.

- **What eases.** Besides the face, each state adds an accent: Ready's dark light, Listening's
  and Needs you's lift, Speaking's mouth, Thinking's lower right lid (half a lid further, so it
  sits two pixels lower at the peek's 64 px), Done's smile, Something failed's droop, Offline's
  grey half opacity and Quiet's 0.8. A state's own motion belongs to
  its accent too: Done's hop and fading light, Needs you's pulse, the rain and the failure's
  sag, Thinking's lean and Working's bob. A change eases the accent from what the state before
  showed at that instant, at the face's rate and landing rule, so no channel jumps, not even
  mid-motion, and each lands exactly. A state with no loop of its own (Offline, Quiet, a notice
  past its motion) still eases in, then asks for nothing. Under reduced motion a change shows
  its target at once.
- **When a change happens.** Its owner presents whenever what it's told changes, so a newly told
  change starts when it's told. A change that what it was told already scheduled (a hop running
  out, or what was told to follow it) starts at its deadline, whichever frame first shows it,
  and anything told after the deadline starts from what that change showed by then.
- **Clocks.** The motion clock runs only while a state moves on its own (the voice states,
  Thinking, Working, the hop, the pulse and the rain), and only inside that motion's window, so
  it stops exactly where a notice's motion ends and keeps a bob's or lean's phase through a
  change. `FrameState::time`, the surface drift, is that clock: it runs on through a task, never
  wraps per turn, and holds through rest. The rain falls by its own clock, `rain_secs`, the
  seconds since the failure, which is 0 while dry.
- **What still steps by frames.** The face's ease starts from the last pose drawn, so nothing
  jumps when a frame comes late (above). A change made while the face eases, such as work told
  just after a hop ran out, can therefore start its face from a pose that only some paces drew,
  until it lands; the accent and the clocks still match. Blinks and the voice level step by the
  gaps between frames.

Tests step the presenter by every third 144 Hz refresh, 48 a second (what a 60 cap draws there):
- Each accent and the face start from the pose on screen, are exactly one frame's ease along
  after a frame, and land exactly; a still state then draws nothing new.
- At Balanced's ambient 36 a second and at every refresh (Balanced in focus and Uncapped), every
  refresh all three runs present shows the same pose, and each run rests on the same pose:
  Thinking turning Working between the ambient pace's frames, a hop
  running out into Ready, a hop told what follows it, and a failure's motion ending, with the
  deadlines falling between refreshes. Work told just after a hop ran out shows the same accent
  and clocks at every pace.
- Done's light never comes back as Ready takes over, its smile eases from the deadline, and
  work told 20 ms after it starts from the lids on screen when it's told.
- The drift runs three seconds through Thinking. For a failure first shown a second late, the
  drift stops exactly where the motion ends, while the rain counts from the failure.

Each failed on the model before the presenter: accents snapped, the still states snapped in, a
change dropped the gap from the motion clock, and the drift wrapped every two seconds and fell
to 0 on settling.

`presence::kumo::task::Attention` follows the NativeShell reducer's link events. Settings
identify Kumo's main thread. The brain's latest live run shows Thinking while its phase is
Thinking, on Kumo's chat or a task; after that only a run on another thread contributes Working,
whether or not this shell sent the turn. On Kumo's chat Thinking also outlasts its phase until the
answer shows something (`Runs::wordless`): its first words, which a spoken reply holds back for the
voice, or a work row. An answer that ends, fails or is stopped first ends it too, in either phase
and without waiting for the brain's word (`Runs::moving_chat`). It stays from the moment Answering
arrives, before any text does, so the word never leaves and comes back.
After that Kumo's own streaming reply adds no run mood: foreground
cues and notices still win, otherwise its reply expression can sit on Ready or, with voice off,
Quiet. A matching thread row may supply its title.
Terminal marks come only from the current pair's committed attention snapshot, not from the
terminal run phase or a task list read. A live completion names its own task for the 1.5-second
hop, then the standing notice returns. A standing Done still has its title and status but doesn't
animate, including on reconnect. A late update or a reread doesn't restart the hop; newer work,
deletion, opening the exact Done task, or disconnect can retire it early. A notice more than five
days past real activity no longer projects. `Attention::project` returns the matching title and
`Facts` with the hop's deadline, leaving foreground feedback first. Opening a Done task offers
its exact thread and run for acknowledgement; browsing lists and automatic run focus don't offer
it. `Attention::counts` holds the current pair's Tasks tab counts as the brain sent them: none
before the first arrives, and none again after a new pair or a disconnect. `Attention::working_phase`
is the working task's latest phase: Thinking until its answer streams, then Answering.

The face's `Animator` holds the pose table and the frame math the presenter shares.
Each mood is a target pose, a set of eye, lid, gaze and inner-light numbers, and a mood change
eases every number toward it, so any mood can follow any other. Listening opens both eyes
further with the voice and keeps their centres on one baseline.

`presence::kumo::voice_level` picks the level of the mood on show: the pending hold's while listening,
the speaker's (`OutputOwner::spoken_level`) while speaking, and 0 otherwise.

## The shader Kumo

The app ([shell-nsh.md](shell-nsh.md)) draws Kumo on the open peek with one WGSL
program in NativeShell's shader view. It reads no clock, so the view redraws when a uniform
changes and never on its own. `Presenter::present` projects the ten states onto the pose table
and frame math. `crates/shell-nsh/src/ui/kumo.rs` combines the presenter's pose and next wake
with the smoke, turn, fleece and Skylight motion.

Settings → Appearance → Kumo selects the program. `ui/kumo/shared.wgsl` provides its common
words, distances, colours and light. **Current** (the default) adds `ui/kumo.wgsl`, the original
19-word drawing. The five turning styles share `ui/kumo/volume.wgsl` for the camera and
ellipsoid intersections. Four add `ui/kumo/cloud.wgsl`: **Relief** turns the face and
light within the original silhouette. **Solid** also turns the silhouette: a ray meets the
crown, two shoulders and foot as ellipsoids, and their depths blend the surface normals.
**Cotton** disturbs that surface with moving fibres. At small sizes it drops the finest grain.
**Cotton with outline** follows the fibres partway back toward the smooth shape, tints the
inside edge according to the light and turn, and adds a narrow highlight before drawing the face.
At index 9 in `w`, Current reads the reach of its halo. These four read `TURN`
(sines of yaw and pitch, fleece phase and compression).

**Skylight** adds `ui/kumo/skylight.wgsl` instead. The shoulders and crown drift independently,
at 65% strength over 17.5 seconds. A puff grows out of the right shoulder on entering Thinking
and folds into the crown by 3.84 seconds. `Presentation::face_since` dates that change, not
a reply, a redraw or the choice of style. If he's already Thinking at mount, the mount
dates that first puff. `skylight::Skylight` keeps the last sample: changing
state eases from what's on screen, folding an interrupted puff away over 620 ms. The presenter
still owns blinks, reply expressions, voice levels, lift, rain and task deadlines. Skylight
keeps `Sample` beside its shader because the eye proportions, lobe weights and light describe
this material alone. The eyes stay on the face as the lobes change; only the pointer turns
the head. After a still pose, including the first peek frame, drift starts at rest and the
light eases back into the event at its actual age. A finished puff doesn't play again.

The two eyes share size and gaze. The spare right-eye and lid words carry six lobe weights,
the lid bend and Day's header share (−1 for Dusk). The trail reads its usual rim strength.
`TURN` ends in mist phase and the blend toward Overcast. The
stretch lanes carry mist movement. Only lit pixels inside the silhouette sample the ten
depths, reusing one quadratic per lobe along the ray. No light reaches the shadow or rain.
The immutable Skylight program is compiled once on first use; NativeShell still owns device
pipelines. All six send the same 304 bytes. A closed dock waits to compile the selected
source until a warm-up or opening, and keeps it for the next one. The dock,
carried body and puff sheet share that selection. A change doesn't restart the presenter;
it gives a new drawing a chance even if the device refused the last one.

In Relief, Solid and both Cottons, the pose's glance and lift turn the head. A pointer inside the
window leads with the eyes, then turns the body. The two exponential eases (45 and 105 ms)
stop when they reach the target. A fixed face measures its position on pointer movement,
including any scroll since the last point. [Window attention](shell-nsh.md) closes both eyes
at once when a key field gains focus, even under reduced motion or on the plain fallback.
In motion the head eases back to the front. Current
doesn't take these inputs. Reduced motion keeps changes of meaning but no turn, fleece or drift.

The presenter's resting Quiet accent bows each closed lid down at its center. An Excited reply
over Quiet reverses the bend into a closed upward arch: the eyes respond without opening into
Ready or losing Quiet's dimness. Other replies use their usual eyes, and Offline and ordinary
blinks target an unbent pill. The existing accent ease carries the signed bend and, separately,
the endpoint bend magnitudes into and out of the reply. Near a reversal, the peek's shader
packing adds just the missing eye half-height up to half the eased magnitude's stroke
contribution. This keeps the eyes near their usual weight as the curve passes through flat,
without changing their lateral shape or the shader. Packing scales the support by
`travel × (1 − header)` from the current placement. In full motion, `travel` is the published
visibility and `header` is the panel's share of that visibility (zero before travel starts).
A retarget continues from the last published picture, not the requested destination. The bar, either
settled header, direct bar-to-panel travel and the plain fallback get no support. The blend
does not step the presenter, and support does not drive settling. Reduced motion takes the
same held expression without a hop.

```mermaid
flowchart LR
    P["the pump: Told<br/>facts, and what follows a hop"] --> S["Stage<br/>Presenter"]
    R["reduced motion,<br/>shaders available"] --> S
    S -->|"Shown: state, Words, Wake"| V["the view"]
    V -->|"uniforms"| G["selected shader"]
    V -->|"the state's word"| T["text"]
    V -->|"Frame: a paced frame<br/>At: one timer<br/>None: nothing"| S
```

- **Words.** `words` turns a `FrameState` into the program's uniforms. A place is its rest in
  the drawing plus the pose's offset from `FrameState::IDLE`, scaled by the two bodies' widths
  (1.82 drawn units to the presenter's 1.6), and a size is its rest times the pose's ratio to it.
  So the idle pose is exactly the approved rest face. Skylight replaces the face and light
  words as above, not the choice of state. The
  rain's clock is 0 while dry, so a settled dry pose's words are equal from step to step and a
  settled Kumo writes no uniform unless the smoke, fleece or lobes are moving. Blush and sparkle have no word: the presenter
  never sets them. The light's strength passes 1 in Needs you's pulse and with a voice; the
  program keeps it whole and clamps only what it covers. The five colours are the theme's
  `kumo-top`, `kumo-mid`, `kumo-floor`, `kumo-eye` and `kumo-shadow`, each look resolving its own.
  At header size in Day, the material mixes a little of the white top into the lavender for the
  crown, and a little of the shadow into the lavender mid. This separates the crown from the
  card while keeping the dome lighter than the body, without drawing an edge. The sky floor,
  eye, shadow and all of Dusk keep their theme tones. Both header routes use this same material.
  The same binding mixes toward it in Oklab using `header` from that placement, not the
  complement of the eye support factor. The peek keeps its theme tones. The inner light's colour
  is the presenter's for the state, the same in both looks.
  After them comes the ground, the theme's background, which a dimmed state fades toward.
- **One uniform.** Every word goes to the program in one uniform, `w`, an array of 19: the
  pose's eight in `Words::packed`'s order, placement, projection and three puffs, the
  palette's five and the ground. Each bound uniform is a binding the core resolves again when it changes. Since
  0.9 (nsh #4372) a changed uniform replaces its own entry and copies none of the others, but
  each binding still costs requests, so one binding is cheaper than eleven: before 0.9 a warmed
  Working step in the headless test went from 202 to 65 requests for memory with it, and at 0.9
  it measures 61.
- **Placement.** `DockPlacement` stands Kumo on the dock's square for it (`Shapes::kumo`,
  [presence.md](presence.md#dock-shapes)): as wide as the square, on its middle, with its floor
  6 points under the square's foot, in the card, and three small puffs from its crown,
  or from the card's side nearest the bar, to where the bar was. One shader box covers the
  pill, peek and header journey and the trail, clipped to the overlay window. The body and
  puffs move inside that box without resizing it: the renderer may still have the previous
  bitmap when the next pose is due. The drawings without a halo reserve 1.38 units on either
  side, 1.79 above and 0.78 below the journey, plus the space the trail needs. Current keeps
  2.1, 2.4 and 1.1. The overlay keeps 78 points above the card for Kumo
  ([shell-nsh.md](shell-nsh.md#the-dock)). Where the work area leaves less (a top dock, or a side
  dock at its upper end), Kumo sits deeper in the card and its light fades before the window's
  edge, so nothing is cut. A window too small to hold the body at its widest and lowest pose
  shows the word alone, still.
- **Dock smoke.** The three positions are stops on a path toward the bar. `ui/kumo/smoke.rs`
  moves the puffs one stop in 840 ms, swaying through the middle stop. Halfway through a
  step, the outer puff fades to zero and starts again by the card. The two visible puffs
  keep their positions, sizes and opacity across the handoff. The peek keeps drifting.
  The panel drifts during travel, while the pointer is inside that opening, or while Kumo
  listens, thinks, works or speaks. Otherwise it eases to the next stops and sleeps.
  Reduced motion keeps the original three still puffs. The separate window has no trail.
- **The stage and its clock.** `Stage` holds the mounted Kumo's `Presenter`, which paces its frames.
  The view steps it when its input changes and when the wake it last asked for comes:
  `Wake::Frame` awaits NativeShell's `next_frame` and steps on the frames the rate admits,
  `Wake::At` awaits one timer, and `Wake::None` awaits nothing. One task holds the pending wake.
  It ends when the input changes and when the peek closes. Smoke shares the pose's frames
  and uniform. When only smoke moves, Balanced asks for 24 updates a second or an earlier
  pose deadline (such as a blink); Uncapped follows the display. Both Cottons' 14-second
  breeze and Skylight's drift ask for a wake in 1/15 second unless another motion wakes
  them sooner. Even a settled, visible Chat pays for those wakes. Skylight also drifts
  while dimmed in Quiet and Offline. The closed dock does not.
- **Voice levels.** `voice_level` gives the stage the heard level while Listening and the spoken
  level while Speaking. The spoken one is the link speaker's (`OutputOwner::spoken_level`), which
  the peek's Kumo takes once at mount. The heard one is the gate owner's: the pump hands the root
  `Next::Heard` with a clone of `Hold::level` once as a hold becomes pending, or of Welcome's
  microphone check's level as it opens, and a fresh silent level once neither holds the gate, so
  one that ended leaves the light at 0 even before its own level clears. Welcome's Voice page
  mounts an 80-by-64-point Kumo (`listening_face`) on the same stage and cloud as the peek, with
  its own shader compile: Ready once settled, or Listening while the check listens.
  Its page-arrival cue waits for the first shaded frame or the existing plain fallback, without
  adding a timer or replaying when the fallback is replaced.
  Reduced motion holds the still pose for each state. See [Welcome's page motion](onboarding.md#welcome-motion).
  Each mounted view copies the root's level into its stage when
  it changes, and a frame reads it with one atomic load.
- **Panel.** The same overlay carries Kumo from the peek's 64-point perch to the
  40-point header pose. `Reveal` seats Kumo before the panel copy can show, so he travels
  through empty space rather than across a visible tab label. Copy fades in near the end
  of the reveal and withdraws before Kumo leaves the header. A direct open and dismissal
  each give the body about 100 ms of the 150 ms reveal to travel. On dismissal he reaches
  the pill while the overlay is still visible, then fades out and leaves only the resting pill.
  This sets the body's position
  without changing how its size, material, or three puffs follow the glass. A direct open
  travels from the bar without displaying the peek copy.
  Reversals use the current reveal picture, and reduced motion still only fades the art.
- **Rate.** Kumo steps on every refresh in focus; Balanced steps it every second refresh or
  fewer, near 30 a second, ambient (including the docked panel), and Uncapped on every refresh
  ([frame-rate.md](frame-rate.md#kumos-rate)).
- **A hop's end.** A completion's hop ends with no event. The pump tells the hop's facts together
  with the facts that follow it and when (`Told`), and the presenter reads the facts for the
  instant it presents, starting what follows at the hop's end. The pump arms no wake for Kumo. The bar and tray keep the same deadline while
  the peek is closed; the word never passes through Ready on its way to a standing notice.
- **Plain Greeting.** The first Welcome cloud uses the same four rounded pieces. Each samples
  the same upper-left to lower-right material, keeping the lavender crown distinct from the
  Day ground and shading the sky foot toward Kumo's shadow tone. The shared material stays
  fixed. One soft radial paint sits entirely inside the crown, behind the eyes. Its opacity
  follows the same expression as the two strokes per eye: the scale, arch and light share
  the 240 ms settle. After settling, both eyes hold a glance down toward the name field.
  The responsive slot reserves room for the figure and its float without increasing the
  row height at minimum size or with large text.
- **Small plain Welcome art.** The four existing rounded pieces share Greeting's fixed
  upper-left to lower-right body paint in a wider slot, without the radial light.
  In Dusk only, the guide keeps the sky tone at the foot so the rim stays clearer.
  The eyes glance toward the next action after settling. Greeting and the small guide share a
  visibility-scoped timer and native transform drivers for idle floats, blinks and repeat glances.
  Hiding, minimizing or enabling reduced motion cancels the work; restoring restarts only
  the idle wait. Voice, [About](#abouts-kumo) and the other Kumo fallback art do not use this motion or paint.
  See [Welcome motion](onboarding.md#welcome-motion) for sizes and timing.
- **Without the shader.** Reduced motion shows each state's still pose, and only Done's end
  wakes it. When `shaders_available()` is false, the program doesn't compile (the shell logs
  `Kumo's shader didn't compile; using the still drawing`), or the device refuses its pipeline
  (`on_error`), the same deadline applies to a still drawing. Skylight's first such mount
  parses the paths in `fallback/native.json` once. Its canvas selects a recipe for mood,
  reply, private-field focus and theme. `native-gradients.json` supplies the two body fills;
  without them it uses solid layers. Missing base art, and all other styles, use plain views:
  a single-tone silhouette and the pose's eyes. The word and accessibility stay with the view.
  Availability is read after mount too: Windows learns it has no GPU when the first shader mounts.
- **Dimmed states.** Offline and Quiet fade the body and eyes toward the ground, not their
  coverage, so the card's edge never shows through them. The shader's body stays opaque inside
  the antialiased edge. Both paths mix cool grey into the body using the pose's grey word, then
  mix body and eye RGB toward the theme's background by 1 − opacity (the shader's `GROUND` word)
  instead of fading the group. On Day that reads lighter, as a fade does, rather than darker.
  The shader takes its grey coefficients from the same values as the plain view.
  shortcut: the theme's background is a proxy for the ground. Most of Kumo (about 37 of its 43
  body points at the peek) sits above the card, over the desktop, which can be any colour, and
  over Blurred glass only the tint matches the background, not the tint over blurred content.
  #997's opaque contract decides it: a fade that showed the real ground would show the card's
  edge through Kumo too.
- **Warm-up on the chord.** An ordinary dock launch compiles no Kumo shader and opens no
  shader device. The shortcut's key-down (`HoldKey::Warm`, told to the root as
  `Next::ChordDown`, never by an erasing shell or on the welcome, which refuse the chord's hold
  and typing panel) mounts one transparent one-point shader for a second; a peek mounted after a
  chord acts only on later ones. That key-down comes
  about 300 ms before a hold's recognition or a double tap opens the peek, and the point opens
  the device on the pin's `nsh-shader-device` thread and builds Kumo's pipeline on
  `nsh-shader-pipelines`, off the UI thread: 176 to 185 ms from the first ask to the first
  shaded frame (release Gate build on the reference machine, five trials, 9 December 2026),
  measured while wgpu took DXC there. Under the FXC pin ([shell-nsh.md](shell-nsh.md)) a peek
  mounted on a cold device took 331 to 392 ms from the cloud's mount to its first shaded frame
  (release Gate builds of 132455a4 and 44339d1e, eleven launches held open on Working, 15
  December 2026), so the chord's head start no longer covers it all. A pointer opening has no
  head start at all. Once no view has held or taken the Windows device across two of the
  surface's 60-second checks, it is released, so the next peek opens it again.
- **The first peek frame.** Plain Kumo mounts with the live shader, sharing its `Place` and
  mood lift. Skylight uses the still drawing's Day or Dusk body colour without loading its
  paths. Ready means submitted, not visible: the shaded picture can trail the card.
  Keep him plain through travel and two display callbacks at the final peek or Chat position.
  Once both that wait and Ready have passed, fade in the shading over 120 ms. A request for
  Chat can leave the peek still while the controls mount. Keep an active fade going until
  the card actually moves. If it moves mid-fade, return him to plain and restart the wait.
  Reduced motion takes full shading at rest.
  Keep the plain body beneath it for at least two callbacks after Ready. A pull never waits.
  Refusal leaves him plain. Direct Chat and fixed faces keep their 500 ms wait for plain art.
- **Mounted tests.** `ui/kumo/mounted_tests.rs` mounts the peek on NativeShell's `Core` with
  no window and no GPU, on a clock that moves a display frame at a time. It shows one new layer
  for the renderer a step while Kumo moves (in focus, one on every 144 Hz refresh at either rate;
  ambient, frame asks that follow a live rate change), nothing mounted beside the peek once it settles, the
  plain body present from the first layout, a late frame shading it without moving it,
  a refusal keeping it plain, the body seated while panel copy is
  visible even after interruption, and visible travel
  to the header or pill,
  the chord's warm-up point for one second, a
  still Done turning Ready on its timer, no frame and no timer left once the panel settles or the
  peek closes, the placement's words at the offsets in the uploaded buffer, and a listening
  Kumo's light following the level the root holds. The test build's
  counting allocator (`platform/counting.rs`) checks that a moving step of the core stays
  within its allocation budget and a settled Kumo allocates nothing.
- **Presets.** A Gate build takes `--kumo-preset=<state>[:<option>]...`, which holds the peek
  open on that state in place of the live facts. The states are `ready`, `listening`,
  `speaking`, `thinking`, `working`, `done`, `needs-you`, `failed`, `offline` and `quiet`;
  the options are `32` and `48` (the width, 64 without), `day` and `dusk`, `ambient`,
  `still` (as reduced motion), `plain` (as a machine whose shaders don't draw) and
  `solid` (as a person who chose the Solid backdrop, [shell-nsh.md](shell-nsh.md#the-backdrop));
  the last of a repeated kind wins. A preset normally holds its peek open. Add `bar` to show the
  same state without holding the peek; its hover behavior then stays live.
  Any other build refuses the flag as unknown. It exists for captures and measurements of states,
  sizes that nothing in this shell reaches yet. Kumo's rate always comes from the last
  confirmed Settings view, including while a Gate preset supplies the pose.

Under **General → Kumo’s frame rate**, both choices step Kumo on every refresh in focus.
Balanced keeps it calmer when ambient, every second refresh or fewer, near 30 a second;
Uncapped steps on every display callback while an animation wants frames. Changing it
updates the mounted stage's pacing policy without replacing or stepping its presenter. The
Balanced interval starts at the last admitted callback, even if that callback ran uncapped.
The smoke-only pace above does not change the next Ready blink.

Measured with the former caps, which fit 144 Hz as 48 and 28.8, on the reference machine (a Gate
release build of 7c53d2a0, 2,560 by 1,440 at 144 Hz and 100%, on a quiet machine, 2026-12-03; two
38-second launches a case, the last 30 seconds counted):

| Kumo on the peek | Presents a second | Longest gap | GPU 3D engine, this process |
| --- | --- | --- | --- |
| Working, in focus (60 cap) | 48.0 | 22.4 ms | 0.32 to 0.34% |
| Working, ambient (30 cap) | 28.8 | 35.7 ms | 0.19 to 0.20% |
| Working, uncapped | 144.0 | 7.4 ms | 1.01 to 1.02% |
| Ready | 2.5, around its blinks | 3.4 s | 0.02% |
| Quiet, and the plain Kumo | none after the first 5 s | | 0.00% |

Private memory is 138 to 140 MB with the shader Kumo on the peek, 135 to 136 MB with the plain
one and 131 MB with the peek closed. The UI thread stopped answering for 72 to 88 ms when the
first shader view mounted, in each of 13 launches. Uncapped, the process used 0.96 to 1.38 ms of
CPU a step; at the capped rates Windows' process times, sampled on a tick the frames nearly
keep step with, can't count so short a burst, so CPU there is not measured. Nor are the time to
the first shader pixels or the first paint after a reopen. Allocations are counted by a test,
below.

Known limits:

- Live, the brain's run phase sets Thinking, the pending hold's status Listening and the voice
  setting Quiet.
- The 72 to 88 ms stall above was the pin's Windows backend opening the GPU device on the UI
  thread. It now opens it with `Renderer::open`, off that thread, so a peek that opens before
  the device waits for it without blocking.
- The mounted test holds a warmed Working step of NativeShell's core to at most 63 requests for
  memory (it measures 61) and a settled Quiet step to zero. It counts the frame, the view's
  packing and tasks, and the commit on the thread that steps the core. What the platform does
  with a commit, including the renderer's copy of the uniforms, is outside this count.
  So are opening steps, including the handoff from plain to shaded.
- Round 3's lean, Working's sweep, its variable halo and its moving puffs have no channel in the
  presenter, so the shader doesn't draw them; they wait for the presenter, not a second table.

Tests, with no window: the idle pose against the rest face, each channel's word in the drawing's
units, each of the ten states' word and channels, a settled state holding equal words and asking
no frame, an ease over frames and a loop that keeps moving, reduced motion and the plain Kumo
keeping only Done's deadline (shaders lost mid-hop included), a hop giving way to what follows it
at its own end, a peek reopened after Done ended, 96, 58 and 288 steps in two seconds of a 144 Hz
display, the preset's grammar, Kumo and its trail inside the window at every saved place, at
1.0, 1.25 and 1.5 scale and 32, 48 and 64 points, the square's width and middle without a preset,
and the smallest windows that hold the body, 66 points across and 46 down, where one point
less shows the word alone. On Windows one more compiles the program and checks that it reads no
clock and declares the one array of 19 words the view sends. Its first shader pixels and its
presents are native rows.

## Reply expression facts

The shared run reducer can project a reply's [expression](reply-mood.md) alongside Kumo's
connection, voice and run facts. It is not a status or audio signal: the state and its word stay
what they were. Listening, failures and other operational states still have their own
presentation, because the reducer projects an expression only over Ready, Quiet or Kumo speaking
that same reply.

The presenter draws it as one more layer of the state's accent, so it eases in and out at the
face's rate and lands exactly, like a change of state:

| Mood | Eyes | Move |
|---|---|---|
| Happy | Upturned arcs (full smile) | Lifts |
| Sad | Lids nearly half down, slanted down at the outer corners | Sinks |
| Excited | 30% wider and 35% taller | Two quick hops in 0.7 s, then holds a lift |

Neutral adds nothing. When the facts drop the expression (the reply's Done window ends, Stop, a
newer run or any fence the reducer applies), the eyes ease back to the plain state's. Ready keeps
blinking under a mood. The hops are the only motion a mood adds, and they run the motion clock
only inside their window; with reduced motion each mood shows its still pose at once. Nothing on
this path allocates per frame, and the NativeShell view needs no new words: smile, lid, droop and
the eye sizes already reach `kumo.wgsl`.

NativeShell's Chat model feeds the main chat's runs and their mood hints into the same `Runs`,
and the pump passes Kumo's facts through `Runs::kumo_reply_expression` before telling them
([shell-nsh.md](shell-nsh.md#kumo-on-the-peek)). While the output presents a reply, the pump
passes that run as playing and tells Speaking until a read finds the lease gone.
`Runs::reply_expression_ends` gives the Done window's end, which no event marks; the pump tells
it as `Told.then`.

## Out of sight

NativeShell drives all of a Mac app's windows from one display link, which runs while any of them
shows, so the dock's bar alone would keep a covered Chat drawing. `ui::kumo::view::out_of_sight`
therefore asks about the mount's own window: hidden, minimized or, on the Mac, wholly covered
(`WindowState::covered`). Chat's, Welcome's and About's Kumo hold the still pose of the current
state then and ask for no frame. A change of state is still drawn once, so he is right as soon as
his window shows, and he moves on from that pose without a jump: a hop, glow or rain already under
way keeps its own time and he eases into it, and a voice is followed from quiet. Loading spinners
rest by the same rule. The peek's Kumo doesn't: the dock's window stays above ordinary ones, so it
is almost never covered.

macOS says that a window shows only after it is ordered in, and of some windows never, so one counts
as covered only once it has been seen since. Windows doesn't say when a window is covered, so there
he still draws under other windows.

## About's Kumo

About's Kumo (`ui::kumo::view::about_face`) is the same presenter and shader, 127 points wide where
the peek's is 64. He follows no live facts. `happy_moves` gives him a Happy reply's smile, and every
four seconds one of two moves takes a turn: an Excited reply's two hops, then a finished task's hop
with its light. Ready's blink fits in the four seconds. Between moves the Cotton looks
and Skylight keep their usual drift.

`Place` gives the shader a box that reaches past the 160-point square he is laid out in, because a
hop's light would otherwise end in a straight edge at the square.

He is mounted only while About shows in a window that is neither hidden nor minimized, and NativeShell's
`lifecycle()` isn't `Background`: Windows still calls a window visible while the display is off.
Otherwise he has no shader, frame or timer. Reduced motion shows the smile, still. If shaders
are unavailable or his own is refused, he keeps the smile's still drawing without a timer.
About draws its page again only when the documents it found change, so nothing else on the
screen restarts him.
