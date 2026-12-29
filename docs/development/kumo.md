# Kumo

Kumo is the presence's character: a soft 3D cloud with eyes, shaded live on the CPU and drawn by
GPUI as straight-alpha images. It lives in `crates/shell-core/src/presence/kumo/`: plain Rust,
with no GPUI, no platform code and no dependencies, so it runs the same on Windows and macOS.
The NativeShell shell draws the same presenter's pose with a shader instead
([The shader Kumo](#the-shader-kumo)).

```mermaid
flowchart LR
    S["Silhouette<br/>implicit surface"] -->|"bake, once per size"| G["GBuffer<br/>coverage, normal,<br/>thickness, occlusion"]
    G -->|"light with a Look"| R["Renderer"]
    F["FrameState<br/>squash, eyes, glow"] --> R
    R -->|"render, per expression change"| I["straight-alpha BGRA"]
    I -->|"row hulls, device spans"| M["conservative hit mask"]
```

## The shape and the bake

`shape.rs` describes the body as a signed distance field in cloud units: a rounded base slab
smooth-unioned (`smin`) with five lobes, two of them soft bellies underneath, cut by a softly flat
floor, with a little noise on the front face only so the silhouette at z = 0 stays exact.

`GBuffer::bake` ray-marches that field once per covered pixel of a square (up to 96 steps
each) and keeps, per pixel, the antialiased coverage, the surface normal, the depth as a
thickness, and ambient occlusion. A `Framing` places the cloud in the square; `CARD` leaves
room for the shadow and gives the edge a soft vapour band about a pixel wide. The bake's cost
grows with the size squared, so it runs when the size or display scale changes, never per frame
and never inside GPUI's paint. `kumo_view::still` bakes once and shades the still pose for a window
that shows Kumo without animating it, such as GPUI's onboarding welcome.

Tests cover the field's sign inside and outside, the framing's centre and corner, the bake's
empty corners and covered middle, the soft band against a crisp one, determinism, and the empty
and single-pixel sizes.

## Shading

`raster.rs`'s `Renderer::new` bakes the body at one square size and lights each covered texel
once with a `Look` (`look.rs`: the approved `Material::SOFT` and `Theme::LAVENDER`, and a
contact shadow). Lighting is a wrapped key light with sky fill, crease occlusion toward a
saturated shade colour, a silver lining where thin vapour scatters the key light, and a static
accent glow from one side.

`Renderer::render` shades one frame from a `FrameState` (`frame.rs`): the body's squash and
lift about its bottom centre, the two eyes, blush, and the mood's inner light and rim.
`FrameState::IDLE` is the still pose a resting Kumo shows. It writes straight-alpha BGRA into
a buffer the caller owns, allocates nothing, and returns a typed error for a buffer of the wrong
size. The soft edge drifts with the frame's time, so it reads as vapour; at time 0 a frame is
the same bytes every time.

GPUI filters straight-alpha colour when it scales an image, so a black clear pixel beside the
body would darken the edge. `bleed_clear` gives every clear pixel the colour of a covered
4-neighbour, keeping its alpha at 0. Every image Kumo hands GPUI goes through it.

Measured on the reference machine (release, best of 5 bakes and 20 frames, 2026-11-03):

| Square, px | Bake, ms | One frame, µs |
|---|---|---|
| 48 | 2.1 | 81 |
| 72 | 4.7 | 175 |
| 84 | 6.3 | 239 |
| 96 | 8.2 | 304 |
| 126 | 14.1 | 512 |
| 168 | 25.0 | 897 |

So a bake is too slow for GPUI's paint at high display scales: it runs before the image is
first shown, or on a background executor. A frame is shaded only when the expression changes.

`measure_kumo_tick_and_shade`, an ignored test in the shell (`presence/kumo_measure_tests.rs`),
times the animator's tick and one animated frame at the peek's and the carry's size, called from
the shell.

A squashed, lifted or stretched frame samples the bake between texels. So at bake time, each empty texel beside the body takes the lit surface of its most covered neighbour, with coverage kept at 0. Its colour and rim then carry into the soft edge instead of black. A test squashes a frame and compares every soft-edge pixel against the matching still pixel, asserting that more than 50 of each kind were compared. Where the still pixel is covered, the black pulled in used to put them 108/255 apart, and now they're at most 8 apart. Where it's clear, it carries a covered neighbour's colour from `bleed_clear`. That's the outermost fringe, where empty texels weigh most: those pixels used to be up to 251 apart, and now they're at most 12. A 4 × 4 fixture checks the rule itself: an empty texel takes its most covered neighbour's surface with coverage kept at 0, a texel with no covered neighbour is left alone, and a sample halfway between a covered texel and a bled one keeps the covered colour at half coverage.

## Hit mask

`coverage.rs` decides which device pixels of a drawn image take the pointer. It's conservative:
it never lets a click through a visible pixel. GPUI samples a scaled image bilinearly, so a
device pixel reads the texels within one texel of its centre. `row_hulls` takes each source
row's hull of texels at or above 75/255 alpha, and `device_spans` maps those through the
image's snapped `Placement`, reaching half a texel further on each side plus one device pixel
for the snap, clipped to the drawn quad. The cutoff is 75 because two layers each under 75
composite to under 128, so a pixel visible after compositing body and neck is owned by one of
them. One hull per row owns the gaps between lobes; that errs toward owning.

Tests check the renderer's wrong-size error, determinism, clear corners and an opaque middle,
the eye ink, the bleed rule, and a rendered edge with no dark fringe. The mask tests
compare against an independent reference compositor: it snaps each edge of a logical square
the way GPUI's `snap_bounds` does (half toward zero), so a fractional origin can draw a quad a
pixel wider than tall, samples each layer bilinearly and composites them source-over. Every
pixel at 128 or more after compositing must be owned: the rendered body at 48, 84 and a 168 px
high-DPI bake, drawn at 1.0 to 2.0 scale from four origins, at 66 px while growing, two bodies a
frame apart, and two flat layers at the 74 + 74 and 75 + 75 boundary and at 40% each.

Over-ownership is bounded per axis. A span's end lies within `(d + 1) × scale + 3` device
pixels, in rows and columns, of a visible pixel, where `d` is the material's soft edge: the
source distance from the alpha-75 to the alpha-128 crossing, 0.29 texels at 48 px, 0.34 at 84
and 0.46 at 168. The extra texel is the bilinear footprint and the 3 pixels are rounding, the
next pixel centre and the snap pixel. Pixels between a span's ends are hull gaps, allowed and
not measured. The tests also cover the inclusive cutoff, a zero-size source, empty images and
placements, and a single texel.

The reference compositor takes each source's width and height on their own, so the neck's
rectangles are checked the same way: a neck pulled 60 and 140 px straight down, one curved
mid-swing, and a short sideways pull whose region is wider than tall. Each is drawn at 1.0 to 2.0
display scale and shaded at half that scale and at `MAX_SCALE`, 1.0, which is full resolution only
at 1.0. Each runs with and without a fractional window offset, alone and over the body, with the
body drawn from the same frame as the goo, so it's drawn out as the neck stretches. Every visible pixel is owned. For the neck, `d` is the furthest any texel at 75
or more lies from one at 128 or more, as a chessboard distance in whole texels; it's at most 6.
Each span end lies within the band of that `d`, and over the body within the larger of the
neck's and the body's bands.

## Neck

`neck.rs` shades the goo that joins a pulled Kumo to the dock line. `Neck` is the pull's state, in logical pixels of the pull surface, y down.
- **The curve.** It runs from the dock to a point just under the crown, as a quadratic curve. Its control point follows the curve's middle on a damped spring, so a sideways drag bends it. The spring takes 24 fixed substeps per update, a step longer than 0.1 s counts as 0.1 s, and a negative or non-finite step counts as none.
- **Its shape.** The neck is ten tapered capsules: narrow under the line, swelling into the cloud, and thinning as it stretches. A soft fillet grows it out of the line. While attached, the body is drawn out toward the dock by up to 7% in width and 14% in height.
- **The break.** Once the dock-to-attachment distance passes `SNAP_LEN` (144), the neck breaks: still attached at exactly 144, broken past it. The curve is frozen as it was at the break. However far that one step jumped, the frozen end is pulled back along its direction onto the 144 circle, so no later move can stretch what's left.
- **The recoil.** For 0.32 s after the break, two pieces are drawn, and nothing between them:
  - **The drip** is the frozen curve from the dock to 0.16 along it. It hangs from the line, ends in a bulb, and retracts into the line. Its root fillet shrinks with it. It stays where it broke, whatever the body does, and doesn't join the body.
  - **The stub** is the frozen curve from 0.21 to the attachment. It travels with the live body, keeps its frozen shape, and melts up into the cloud within 0.12 s.
  - The body springs back to round with a damped wobble. After the recoil, nothing of the neck is drawn.
- **Reduced motion.** The neck still breaks at the same point, so the snap and drop decisions don't change, but no goo is drawn, the body stays round, and there's no recoil. Turning it on mid-recoil ends the recoil.
- **Pieces.** `Piece::Neck`, `Drip` and `Stub` are shaded separately, each into the image of its own `bounds`. A region covers the piece's capsule ends, padded, and its root fillet's ellipse, 2.2 times as wide as it is tall. The drip never meets the body and pads by a tenth of it. The shader blends the body in wherever the piece's field is within 1.5 fillets (0.135 of the body). The stub's field is its capsules, so it pads by that. The neck's is the capsules' smooth union with the root ellipse, which is never more than a quarter of the blend (0.05 of the body) below the nearer of the two. So the neck pads its capsules and its root ellipse, in the ellipse's own wide metric, by 0.1475 of the body, and the root's part is cut to the disc around the body's centre where the shader joins at all. For an 84 px body at 1.0, against capsule-only bounds at 1.5 fillets, the neck grows from 61 × 61 to 92 × 63 at the dock, 61 × 81 to 90 × 83 at 30 px down, 61 × 91 to 80 × 93 at 40, and by 2–3 px each way from 50 px down (61 × 189 to 63 × 191 at 140). A test shades every piece, over pull lengths, sideways offsets, the breaking step and recoil frames, into a region 40 px wider and finds nothing outside its own.
- **Caps.** Each piece's curve lies in the hull of its own control points, so its region has a fixed cap for a body size:
  - the neck within 144 of the dock;
  - the drip within (2u − u²) × 144 = 42.39 of the dock at u = 0.16. With the control and the end perpendicular, the point at 0.16 is (38.7072, 3.6864), and 42.3936 is the collinear bound;
  - the stub within (1 − 0.21²) × 288 = 275.3 of the attachment.

  Its widest capsule, fillet and pad go around that, rounded outward. Tests put each piece inside its cap after a 3,000 px jump on the crossing step, with extremal controls, and after far moves on the first recoil frame and mid-recoil. They also check that a short sideways pull, and every piece over the sweep above, loses nothing outside its region.

`GooShader` shades a piece into a straight-alpha BGRA image of its region at a caller-chosen scale, half the display's for D1, up to `MAX_SCALE`, 1.0.
- **Scratch.** `GooShader::neck` serves the attached neck and the drip, which never coexist. `GooShader::stub` serves the stub. Each one's tile table and distance rows are sized once, from its pieces' caps at `MAX_SCALE` (352 and 613 pixels a side for an 84 px body), and reused, so shading allocates nothing. Tests check the exact limit and one pixel over on each axis.
- **Skipping work.** Tiles that no capsule, fillet or body can reach take the clear colour without shading. Every pixel is written once.
- **Colour.** Near the body the neck and the stub melt into the crown through a smooth minimum. They're lit with the body's surface and finish functions, so they're the same material. Clear pixels carry the theme's top colour, or the blended surface colour where they're shaded, and none is black.
- **Errors.** A wrong buffer, or a region or scale past the scratch, returns `GooMismatch`.

`coverage::device_spans` takes a source width plus one row hull per source row, so the goo's rectangles map to device spans as the body's square does.

Measured on the reference machine, release build, no other heavy work running (04:20:50–04:21:33Z), at this head. Each frame is timed on its own, 140 frames per case, two runs, with the output black-boxed and checksummed and the shape built outside the loop. The goo belongs to an 84 px body:

| Piece, scale | Region, px | Median, µs | Slowest frame, µs |
|---|---|---|---|
| neck, attachment at the dock, 0.5 | 46 × 32 | 231 | 273 |
| neck, 30 px down, 0.5 | 45 × 42 | 293 | 407 |
| neck, 40 px down, 0.5 | 40 × 47 | 294 | 343 |
| neck, 60 px down, 0.5 | 32 × 57 | 302 | 394 |
| neck, 140 px down, 0.5 | 32 × 96 | 375 | 473 |
| neck, at the dock, 1.0 | 92 × 63 | 855 | 1,085 |
| neck, 40 px down, 1.0 | 80 × 93 | 1,050 | 1,373 |
| neck, 60 px down, 1.0 | 63 × 113 | 1,064 | 1,400 |
| neck, 140 px down, 1.0 | 63 × 191 | 1,317 | 1,441 |
| drip at the break, 0.5 | 22 × 29 | 83 | 130 |
| stub at the break, 0.5 | 31 × 79 | 305 | 340 |

The cost per pixel is about 110 to 160 ns, highest in the smallest regions, likely mostly the body's signed distance near the crown. The z = 0 slice no longer evaluates the surface noise it multiplies by zero, and every pixel is written once. Together that cut the neck's median by 16–20%, with matching aggregate byte sums before and after (a consistency check, not a proof of identical images). The join padding then gave back up to about 7%. At half scale the medians are under C2a's 400 µs goo gate, but single frames reach 473 µs here and 775 µs in an earlier session. The gate is a maximum, so C2a tunes the goo before claiming it.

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

The following sections describe the GPUI adapter.

`pull.rs`'s `Pull` is what a drag does to Kumo, frame by frame. `DragOwner`, in `crates/shell-core/src/presence/drag.rs`, decides when the drag ends. Both are pure, and C2a wires them to the peek and the dock overlay.

- **The body.** It follows the pointer on a critically damped spring (28 per second, 24 substeps an update), keeping the offset at which it was pressed, so it doesn't jump to the pointer. It's integrated relative to home, so near home its small steps aren't rounded away against screen coordinates. A negative or non-finite step counts as none, and one longer than 0.1 s as 0.1 s, as the neck's does.
- **Its width** goes from the peek's 64 px at home to the 84 px carry width at `SNAP_LEN` away, smoothly with distance, so it shrinks back the same way.
- **The neck** is a `Neck` for the 84 px body, stepped after the body each update, so the snap is the neck's own decision. Once the neck breaks, the free body stays inside the dock overlay, including on the step that breaks it. The snap is decided on the body's unclamped path, and then the neck takes the clamped body without another step, so the stub stays on the body it's drawn against. An overlay narrower or shorter than the body can't hold it: on that axis the body's corner sits at the overlay's origin and it overhangs the far edge.
- **The end.** `release` sends the body home, whatever ended the drag. Before the snap, that's the spring back into the peek. After it, that's the invalid drop until C2b has drop targets. Once the released body is within 0.05 px of home and slower than 0.05 px a second, it lands exactly home with no velocity, and `settled` says so, so the pull can go idle.
- **Reduced motion.** The body is wherever the pointer puts it, with no spring, and goes home in one step. The neck still breaks, so the snap and the cancellation behave the same.

The drag owner turns GPUI's mouse events, Esc and the native bridge's capture losses into one ending per drag. Each press that starts a drag gets a new generation. While a drag is live, another press starts nothing.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Live: press, a new generation
    Live --> Live: move with a button held
    Live --> Idle: the initiating button's release, Released
    Live --> Idle: Esc, Cancelled
    Live --> Idle: another button's release, a move with none held, capture taken, the window closed, or no release by the end of its own capture loss's dispatch, Lost
```

- **A capture loss** applies only to a drag whose press came before the loss was emitted. Both are stamped from one UI-thread input sequence where they're produced, never when they're drained, and no two stamps are equal, so one queued during an earlier drag can't end the next. A loss caused by the initiating button's own release is held, because the release that follows in the same dispatch is the ending. The caller calls `reconcile` at the end of the dispatch that delivered a loss: if that release never came, the drag ends there as `Lost`, so the next press starts a new generation instead of finding a drag still live.
- **After the ending,** every event is ignored until the next press: a late release after Esc, a second Esc, or a loss after a release.
- **Only `Released`** may have effects, and the caller still validates the drop. `Cancelled` and `Lost` never do.

Tests cover releasing outside the peek, Esc followed by a late release, a second button's press and release, the voluntary capture change with and without its release, losses from outside and by another button, a loss emitted during the current drag, between two drags, and during an earlier drag but drained in a later one, a missed release, the window closing, and events with no drag. For the pull, they cover following from the press point, springing home before and after the snap, landing exactly home at screen coordinates near 1280 and 2400 at 72 and 144 frames a second (down, sideways, and past the snap), the stub staying on the clamped body from the breaking step, staying inside the overlay, the exact widths at home, halfway and past the snap, reduced motion, bad and long steps, and the same motion at 72 and 144 frames a second. Coming to rest is tested at exactly 0.05 px and 0.05 px a second and at the next f32 above each, for a vector whose parts are under but whose length is over, for a fast pass through home, which keeps moving, and for a held pull, which never rests.

`crates/shell-core/src/presence/pulling.rs`'s `Pulling` holds the drag owner and the pull together, and its `Phase` is what the presence keys on:

- **`Live`** is the drag: Esc cancels it, and the peek stays open. **`Returning`** is the body going home after the ending. **`Idle`** comes only from `rested`, which the caller calls once the picture showing the body at rest is accepted, so physics settling alone never gives the peek its body back or shrinks the overlay, and a failed upload keeps the return going.
- **Pull space** is logical pixels from the work area's origin, at the work area and scale fixed at the grab. GPUI's peek points are converted at the boundary through the peek's physical client origin, so the overlay's own origin never enters, and growing or moving it can't shift the grip. Any change to the scale or to the work area's rectangle mid-drag, an edge alone included, ends the drag as `Lost`.
- **The grab** pulls toward the centre of the line as drawn, and the free body stays inside the pull area: the dock's slot grown on every side by `SNAP_LEN` plus the carry width, cut to the work area.
- **The start point** is just off the line, half the carry width from the dock toward the peek's side of it, so the neck begins well inside `SNAP_LEN` wherever the peek rests. The body starts there and holds there until the pointer moves, keeping the pointer's offset from that point, and home stays Kumo's place in the peek, so the return lands there.
- **A press** while any pull exists, returning included, starts nothing.

Its tests cover the three orders of a release and its capture loss (the release first, the loss first, and the loss with no release), a duplicate loss, holding still where the body was pressed, the exact mapping on a work area at (−1280, 0) at 125%, the grab's dock and pull area there, the return ending only at `rested`, a press during the return, a new scale, work area origin or work area edge mid-drag, and a grab from the default peek layout, whose body holds at the start point until the pointer moves. Kumo's tests cover a release in the grab's space, a release after the work area or scale changed with no move between, a release whose work area can't be read, and quit losing a live drag once and refusing a grab once the return has settled.

The peek's Kumo owns the `Pulling` (`presence/kumo_view/pull.rs`), since its window takes the drag's input:

- **The press** is a left press on Kumo, read while the native bridge forwards it, so it carries that forward's stamp. A press nothing stamped starts nothing. The line and the slot come from the placement Windows last accepted.
- **Moves and releases** are window listeners, not Kumo's own: capture keeps them in the peek for the whole drag, but GPUI's element listeners hear only the pointer over their hitbox. Each move and the release while the drag is live re-read the work area, since Windows posts nothing the peek follows when it changes, so a release after a change with no move in between is lost too, as is one whose work area can't be read. Hiding the peek loses the drag.
- **The presence follows.** Kumo emits `PullChanged` as a drag is grabbed and as it ends. While it's live, Esc is held system-wide and cancels the pull before it stops work, clears a drawing or dismisses a panel (a press that takes a running answer's screen marks stops that answer too, after the cancel), and the peek's owner is `Owner::Pull`, which keeps it open wherever the pointer goes. The 80 ms grace reads the owner when it fires, so one already queued at the grab keeps the peek open too. Quit ends a live drag as lost and gives back its Esc before any shutdown work waits, and no grab starts after it.

## The pulled picture

While a pull exists, the dock draws Kumo and the peek's slot is empty (`presence/pull_picture.rs`, `presence/pull_dock.rs`, `presence/kumo_view/picture.rs`).

- **The art** is made once per bake, off the UI thread, beside the peek's bake: the body rendered at the carry width (84 px at the display's scale) in its still pose, its row hulls, and the goo's scratch.
- **Each frame** of the dock's own frame loop, paced by the frame-rate setting, steps the pull and makes the next picture, so the pull keeps its frames while the peek is hidden: the goo pieces the neck has now, shaded at half the display's scale, and the body's image stretched by the neck's `body_scale` about its bottom centre. Each image's device quad is snapped as GPUI snaps it, and the pixels it can show come from its row hulls through `device_spans`.
- **The mask** owns the line's band, the next picture's pixels and the shown picture's pixels, since the shown picture stays on screen until the next one is drawn. Each row holds at most four spans; spans that touch merge, and a fifth is refused, never truncated, so that frame isn't shown. The hit mask is allocated once at the largest pull area, the slot grown on every side by `SNAP_LEN` plus the carry width.
- **The overlay** grows to the pull area at the first picture and moves with it, so the line keeps its place in it. Once the dock has given the pull's mask to Windows, failing closed empties the whole pull area, not only the line's band.
- **Allocation.** The pull's own scratch doesn't grow in a frame: the mask, the next picture's rows and the goo's scratch are sized at the bake for the largest pull area, and the dock's retired images have room for a whole picture (drip, stub and body). What it does allocate per frame is each goo piece's pixels and image wrapper, two per piece. While the dock draws the body, the peek shades nothing, so a blink or Listening allocates no image for an empty slot. GPUI's own per-frame work (the boxed frame callback, rendering and its atlas) is outside these counts.
- **Accepted pictures only.** The dock draws a picture only once Windows has accepted its mask; a failed upload keeps the picture it shows, and the peek's slot empties only once the dock has drawn the body. While an accepted picture isn't drawn yet, no new mask is uploaded, so the mask never stops owning pixels that are still on screen. Who shows the body is kept apart from whether the pull has settled. The images a picture no longer draws leave GPUI's atlas a frame later; the body's, the same in every frame of a pull, stays.
- **Rest.** Once the released body is home and still, Kumo wants no more frames. The dock first stops drawing the body and the peek gets it back; only once the dock has drawn a frame without it does the line ask for the dock back, its mask and overlay alone, so the line's band never replaces the mask under a body still on screen. Once that's accepted, `rested` ends the pull. A failed upload keeps it returning, the overlay grown, until a retry is accepted; a dock that fails closed then ends it too.
- **The line waits.** From the accepted grab until that hand-back, the pull uses the line's coordinates and the line takes no attempt, so a position chosen during a pull is placed once the pull lets go, and the line can't fail closed under a pull still going.
- shortcut: the observer records a pull's commits without their geometry, and a pull area taller than its 512 rows, as a full-height pull area is from 110% scale up, would overflow it. The measurement layer gives it the line, the body and their owned spans.

Tests cover four disjoint spans in order and a fifth refused, spans that bridge a gap merging, spans outside the rows dropped, the largest area, a reduced-motion frame whose body is inside the pull area with every owned pixel within its quad and a snap pixel, a full-motion frame drawing the neck under the body without growing its scratch, a return that settles on the dock's frames while the peek is hidden, an accepted picture holding back the next mask until it's drawn, a failed reclaim emptying the pull's area when the proxy won't hide, a body whose first upload failed staying in the peek, a resting body that stays out of the peek until the dock lets go of it and then rests once, a resting pull that gives the line the dock only after a frame without the body, a position chosen after a grab and before any pull frame that touches no surface and can't close the dock until then, one chosen once the pull holds the mask that changes nothing until then and, with its overlay shrink refused, leaves the band under the line on screen, a shown peek that shades nothing while the dock draws the body, and letting go of a three-image picture without growing the retired list.

## The carry

Past the snap the pull is a carry: the body follows the pointer within the pull area. Shell-core
decides when to read the candidate, when to change a watch or label, and whether to publish a drop
(`crates/shell-core/src/presence/carry.rs`). Presence supplies the native reads, watch, trailing
timer, localized label and queue drains. It maps watched host changes and queued Esc or Quit to
the carry without changing the usual handlers for other presence events.

- **The candidate** is read on a pull frame only when the watched host changed, or when the pointer has moved and `READ_INTERVAL` (50 ms) has passed since the last read. A move the interval holds back sets a deadline at the interval's end, and if no frame reads by then, one trailing read runs at it, so the label settles on the window under a resting pointer within one interval. Each read is `host_at` under the pointer (shell-core's `platform::host`; presence.md, "Perch hosts"), then `perch::caption::drop_target`, which accepts the point only inside the host's half-open caption, so left of every caption button. A frame or client-area hit is no candidate. The release reads at once, whatever the interval, and its checks read through the same function. `perch::target::Targeting` says when that's a new candidate, and Presence then drops the old watch before arming `watch_host` on the new one, so at most one is live. A watch that can't be armed ends that generation. `HostChanged` from the channel goes to `Targeting`, and a stale generation changes nothing. Presence keeps a watch only for the generation `Targeting` still watches. A `HostChanged` for that generation makes the next frame read again under a still pointer, so a host that moves away or closes clears or replaces the candidate; a stale generation's event, or a late one for a candidate the pointer has left, reads nothing.
- **The drop label** sits under the carried body while a candidate is watched: "Drop on" and the app's window title, from `locales/en/`. It's rebuilt only when the watched window's title changes, on the same watch and generation, and an empty or unreadable title shows the fixed "Drop on this app". The title is screen text: it's drawn, never logged and never sent to the brain, and `Carry` has no `Debug`. It clears at every ending.
- **The drop.** On `Released` after the snap, `decide` runs §10.4's sequence once: the first check against a fresh read under the release point, a drain of the presence channel, the second check, which places the perch, a second drain, and `publish`. Each drain handles every queued event through its usual handler, and an Esc or a Quit in it ends the drop. shortcut: a published placement still returns Kumo to the line until C2b-3's perch takes it, so every ending creates nothing.
- **Endings.** Every end of the drag, and Quit, ends the carry: `Targeting` forgets the drag, the watch unhooks and the label clears.

GPUI's core tests drive `decide` with a host gone in the first drain and in the final one, a stale generation in the final drain, and cancellation in either drain. The shell tests that Esc and Quit both map to cancellation and that named and untitled hosts get their localized labels. Each mutation fails one: skipping either drain, publishing before the final drain, and ignoring the Esc or the Quit. `drop_target` is tested at 150% on a monitor at negative coordinates: the caption's interior, corner and last pixel are drops, and the client area, the right and bottom edges, a caption button and a point left of the frame aren't. The candidate reads are tested with a title going from one to another to empty on one watch, and with a still pointer whose host moves away, closes with another window beneath, or gets a stale generation's event. The interval is tested with a move inside it and then rest, which reads exactly once, at the deadline, and with a release-style stale read inside it, which reads at once.

## The seat

A NativeShell drop seats Kumo on the window: 32 points wide, no card. The rules are in shell-core
(`presence/perch/seat.rs`, `place.rs`'s `stand` and `carry.rs`'s `land`). Nothing calls them yet.
GPUI keeps `decide`, `place` and its own sizes.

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

A pull needs to tell its own button's release from capture being taken away, and GPUI reports only the release. So the presence windows' subclass (`platform/windows/presence/window.rs`) adds what Windows knows, through `Input` in `crates/shell-core/src/platform/input.rs`, which is plain state with no operating-system calls, so macOS's event handling can make the same calls later.

- **One sequence.** Each forwarded button press is stamped with the next value of one UI-thread sequence, and so is each capture loss, where it's produced and never when it's drained. The press handler reads the press's stamp with `pressed` while the press is being forwarded. A press forwarded inside another gets its own stamp and gives the outer one back when it returns.
- **Releases have a scope.** Each `WM_*BUTTONUP` is forwarded inside `release`, which names its button for that forward only, as a depth so nesting is safe. A `WM_CAPTURECHANGED` during it is `CaptureLost { released: Some(button) }`; at any other time it's `None`. `WM_CANCELMODE` is always `None`, so always involuntary, and it's still forwarded to the default handling.
- **Reconcile after the release returns.** The presence drains a loss into the peek's `Pulling`, then asks `reconcile_after_release`. With no release being forwarded, it defers one reconcile at once. Otherwise the loss waits, and the outermost release, as it returns, sends one `PresenceEvent::Reconcile`. Nothing reschedules itself, so a nested forward can't spin GPUI's effect loop, and an inner release never reconciles early.

Tests cover stamps that never repeat across presses, losses and cancel modes, a nested press giving the outer stamp back, a capture change naming the button only during its release, a cancel mode naming none, a loss with no release running, and a loss drained inside nested releases, which is due exactly once, when the outermost returns. Through the real subclass, on a hidden window with a stub beneath it, they cover a loss drained inside a nested release: each loss names the release it came in, the outer button is restored after the inner release, and one `Reconcile` follows, including when the window is destroyed during the release, which frees the subclass's data. A `WM_CANCELMODE` carries no button, even during a release. Through the presence channel and `bridge`, the adapter the presence drains with, a loss is drained inside a forward nested in the left button's release: nothing ends before the outer forward returns, the outer button is restored after the inner one, and one `Reconcile` follows. With the release reaching GPUI first the drag ends once, `Released`; without it, it ends `Lost` only at the reconcile.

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

GPUI feeds only its existing confirmed-listening edge into the same mood selection. It keeps its
existing engagement and frame pacing: no periodic idle blink, new notice or change to its shading.
Its `Animator::tick` and the presenter share the pose table and frame math.
Each mood is a target pose, a set of eye, lid, gaze and inner-light numbers, and a mood change
eases every number toward it, so any mood can follow any other. Listening opens both eyes
further with the voice and keeps their centres on one baseline.

In GPUI, Kumo is still unless something engages it. `engage` (hover, listening or speaking beginning)
starts one blink, and `disengage` cuts a blink under way. Listening and speaking move
continuously while they last: the body breathes and squashes with the voice level, the light
orbits, and blinks recur on a seeded schedule. The level is `presence::kumo::voice_level` of the
mood `set_mood` last gave: the pending hold's `VoiceLevel` while listening, the speaker's
(`OutputOwner::spoken_level`) while speaking, and 0 otherwise. Presence picks the mood from
`Facts` whenever the hold's status or its speech lease changes: Speaking while the output
presents a reply, and Listening over it when a hold collects during one. Each shaded frame
reads the level once, so the level asks for no frame of its own. Idle and thinking hold their
pose. There's no
idle timer: the owner asks GPUI for a frame only while `is_animating` is true, and draws every
frame it asks for. A change that the next frame must show (a cut blink, a reduced-motion switch,
a mood change) keeps it true for exactly that frame, and an ease snaps to its target pose on its
last frame, so once it's false every later frame is the same and a settled Kumo costs nothing.
Blinks count their own age and countdown, and motion phases wrap per turn on an f64 clock, so
a long run or a huge step can't stall a blink; a negative or non-finite step counts as none. `set_motion(Motion::Reduced)`
follows the operating system's reduced-motion setting: each mood shows its static pose, a blink
under way stops at once, and nothing moves.

Tests drive the animator the way its owner will, drawing only while `is_animating` is true.
They cover each mood's still pose against the spike's numbers, a minute of idle asking for no
frame, exactly one 13-frame blink per engagement, disengaging and re-engaging, reduced motion
switched on mid-blink and during a mood change, a voice mood's squash, orbit and blinks, a late
switch between voice moods waiting a whole gap, an ease's halfway value and exact landing, a
mood change mid-blink, and a huge, zero, negative and non-finite step.

## The shader Kumo

The NativeShell shell ([shell-nsh.md](shell-nsh.md)) draws Kumo on the open peek with one WGSL
program in NativeShell's shader view. The program is only
the drawing. It reads no clock, so the view redraws when a uniform changes and never on its own.
Kumo's state, its word, its pose and when it next moves all come from `Presenter::present`, which
projects the ten states onto the pose table and frame math the GPUI shell drives through
`Animator::tick`; `ui/kumo.rs` holds what sits between the presenter and the program.

Settings → Appearance → Kumo selects the program. `ui/kumo/shared.wgsl` provides its common
words, distances, colours and light. **Current** (the default) adds `ui/kumo.wgsl`, the original
19-word drawing. The other four add `ui/kumo/cloud.wgsl` instead. **Relief** turns the face and
light within the original silhouette. **Solid** also turns the silhouette: a ray meets the
crown, two shoulders and foot as ellipsoids, and their depths blend the surface normals.
**Cotton** disturbs that surface with moving fibres. At small sizes it drops the finest grain.
**Cotton with outline** follows the fibres partway back toward the smooth shape, tints the
inside edge according to the light and turn, and adds a narrow highlight before drawing the face.
Each program defines its own word at index 9 in `w`: Current needs the reach of its halo; the others
have no halo and use a `TURN` word (sines of yaw and pitch, fleece phase and compression).
All five therefore send the same 304 bytes. Only the selected source is compiled. The dock,
carried body and puff sheet share that selection. A change doesn't restart the presenter;
it gives a new drawing a chance even if the device refused the last one.

In the four new drawings, the pose's glance and lift turn the head. A pointer inside the
window leads with the eyes, then turns the body. The two exponential eases (45 and 105 ms)
stop when they reach the target. [Window attention](shell-nsh.md) also closes both eyes
while a key field has focus, even under reduced motion or on the plain fallback. Current
doesn't take these inputs. Reduced motion keeps changes of meaning but no turn or fleece clock.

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
  So the idle pose is exactly the approved rest face, and no second table of states exists. The
  rain's clock is 0 while dry, so a settled dry pose's words are equal from step to step and a
  settled Kumo writes no uniform unless the smoke or fleece is moving. Blush and sparkle have no word: the presenter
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
  pose's eight in `Words::packed`'s order, the placement's five in `Place::packed`'s, the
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
  pose deadline (such as a blink); Uncapped follows the display. The closed dock and a
  settled panel with no other motion have no Kumo clock.
- **Voice levels.** `voice_level` gives the stage the heard level while Listening and the spoken
  level while Speaking. The spoken one is the link speaker's (`OutputOwner::spoken_level`), which
  the peek's Kumo takes once at mount. The heard one is the gate owner's: the pump hands the root
  `Next::Heard` with a clone of `Hold::level` once as a hold becomes pending, or of Welcome's
  microphone check's level as it opens, and a fresh silent level once neither holds the gate, so
  one that ended leaves the light at 0 even before its own level clears. Welcome's Voice page
  mounts an 80-by-64-point Kumo (`listening_face`) on the same stage and cloud as the peek, with
  its own shader compile: still at Ready once settled, or Listening while the check listens.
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
  `Kumo's shader didn't compile; drawing the plain Kumo`), or the device refuses its pipeline
  (`on_error`, for the rest of that mount), Kumo is plain views: the silhouette in
  one tone, the pose's eyes and the word, still, with the same one deadline. Availability is read
  after the mount too, since Windows learns it has no GPU when its first shader mounts.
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
- **Warm-up on the chord.** A closed peek holds no shader view, so a shell at rest opens no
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
  mood lift. Ready means submitted, not visible: the shaded picture can trail the card.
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

## About's Kumo

About's Kumo (`ui::kumo::view::about_face`) is the same presenter and shader, 127 points wide where
the peek's is 64. He follows no live facts. `happy_moves` gives him a Happy reply's smile, and every
four seconds one of two moves takes a turn: an Excited reply's two hops, then a finished task's hop
with its light. Ready's blink fits in the four seconds. Between them he asks for no frame.

`Place` gives the shader a box that reaches past the 160-point square he is laid out in, because a
hop's light would otherwise end in a straight edge at the square.

He is mounted only while About shows in a window that is neither hidden nor minimized, and NativeShell's
`lifecycle()` isn't `Background`: Windows still calls a window visible while the display is off.
Otherwise he has no shader, frame or timer. Reduced motion shows the smile, still. Where shaders
don't draw he keeps the smile's still plain views: with no timer once NativeShell reports no shaders
at all, and with the moves' timer still running if only his own is refused. About draws its page again only when the documents it
found change, so nothing else on the screen restarts him.
