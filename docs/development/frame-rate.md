# Frame rate

Drawings animate no faster than the user's **Max frame rate** (Settings → General). The choices
are Automatic (the default), 30, 60, 72, 120 and 144. Kumo has [a rate of his own](#kumos-rate).
The code is `shell-core/src/presence/frame_rate.rs`; all of it is cross-platform.

## The effective rate

A frame should wait the same whole number of refreshes every time, or the motion judders
between short and long frames. So the rate drawn is the refresh divided by the smallest whole
number that brings it to the cap or under. Automatic takes whichever of 60 and 72 comes out
higher, which is the one the refresh divides more evenly. Settings shows this rate. Between
73 and 119 Hz neither divides well, so Automatic draws at half the refresh or less (37.5 fps
at 75 Hz); pick a higher cap there.

| Refresh | Automatic | 30 | 60 | 72 | 120 | 144 |
|---|---|---|---|---|---|---|
| 60 Hz | 60 | 30 | 60 | 60 | 60 | 60 |
| 120 Hz | 60 | 30 | 60 | 60 | 120 | 120 |
| 144 Hz | 72 | 28.8 | 48 | 72 | 72 | 144 |
| 165 Hz | 55 | 27.5 | 55 | 55 | 82.5 | 82.5 |

Windows reports whole hertz, so a 59.94 Hz display reads as 59 or 60. A callback that reports
no refresh keeps the last one known. With none known at all, the cap itself is the rate (60
for Automatic) and the whole interval is the gap, so callbacks at any rate never beat the cap.

## Pacing

A drawing's frames come from the renderer's stage thread, one tick at the compositor's next
refresh ([render.md](render.md#the-stage-thread)), so pacing stays on the refresh. A tick that comes
sooner than the effective interval less half a refresh after the last drawn one only asks for the
next: it samples and paints nothing.

```mermaid
flowchart LR
    V["the stage thread's tick"] --> G{"since the last drawn frame<br/>≥ interval − refresh/2?"}
    G -- no --> S["ask for the next frame"]
    G -- yes --> D["step the animation, repaint if a pixel changed"]
    D --> S
```

Half a refresh of slack keeps vsync jitter from adding or dropping a refresh at every
divisor. A fixed share such as 0.8 of the interval fails at five: at 144 Hz with a 30 cap,
0.8 × 34.7 ms lands exactly on the fourth refresh.

The cap and the refresh are read on every frame (a field read and a map lookup), so a new
setting or a move to another display applies on the next frame, with no window recreated.
The cap paces the drawings alone. Its **Max frame rate** row says so, and
reads the window's display as it draws the line, so a move or a new refresh redraws it.

`Pacer` in `frame_rate.rs` owns this clock. Starting the loop starts it, so the first callback
always draws and steps only the time since the start, never a whole interval that hasn't passed.

A frame steps at most two effective intervals, so every cap moves in real time and a stall
(a debugger, a hung compositor) can't fling what it draws.

## Kumo's rate

Kumo ([kumo.md](kumo.md#the-shader-kumo)) has a rate of its own,
`KumoRate`. Where Kumo is what the person looks at (`Focus::Main`: the peek, onboarding
and About) it admits every display callback while the pose animates, at either rate.
When only the dock smoke moves, Balanced asks for 24 draws a second and Uncapped
draws on every display callback.
Kumo drifts at rest, even in a settled, visible Chat header. When no other movement needs a
frame, `Stage` asks for a timer in 1/15 second, or sooner if a blink or change of state is due.
Reduced motion and the still drawing don't run that timer. The pointer starts a paced turn;
holding the point still doesn't keep it running. Backgrounding the app suspends the turns
and continuous motion. A face in a normal window also suspends them while hidden or minimized. The
dock follows its native placement, including withdrawal for a full-screen app.
Where it's small beside other content (`Focus::Ambient`), Balanced keeps it slower by design:
`kumo_pace` gives the `Pacer` a `Pace::Calm(30)`, which divides the reported refresh by the
largest whole number, at least two, that still reaches 30 where the display allows, so every
frame waits the same whole number of refreshes and never fewer than two. Uncapped admits every
callback ambient too, and so does Kumo off his perch while his body moves
(`Presenter::set_carried`), so he never trails the pointer. With no known valid refresh rate, ambient Kumo admits every callback,
since waiting a calm pace's whole interval between callbacks that can't be placed could fall
far below it; a callback that reports none keeps the last valid one.

The table is the nominal policy at a fixed reported refresh: the frames a second Kumo admits
when callbacks come once per refresh. It isn't displayed FPS. What shows depends on callbacks
actually delivered and on presentation, which only a measurement such as PresentMon's
displayed frames shows (OSC-1762).

| Reported refresh (Hz) | 50 | 59 | 60 | 75 | 90 | 120 | 144 | 165 | 180 | 240 |
|---|---|---|---|---|---|---|---|---|---|---|
| In focus, either rate | 50 | 59 | 60 | 75 | 90 | 120 | 144 | 165 | 180 | 240 |
| Ambient, Balanced | 25 | 29.5 | 30 | 37.5 | 30 | 30 | 36 | 33 | 30 | 30 |

Windows reports a mode's refresh in whole hertz (`dmDisplayFrequency`), so a 59.94 Hz mode may
report 59 or 60. Either gives ambient every second refresh. The stride changes at 90, 120 and
150 Hz, so just under 90 ambient admits almost 45 a second.

The brain's confirmed settings
choose the rate; an uncapped callback still records when it drew and the last valid reported
refresh. A switch back to Balanced starts from that frame and uses the current display's
last known interval even if its next callback has no refresh report. At rest Kumo asks for no frame.

Kumo's `Presenter` holds that pacer
and eases on an absolute clock, so a capped pace shows the same pose at the same instant as
every refresh would, apart from a face still easing from a pose only some paces drew
([kumo.md](kumo.md#the-presenters-clock)).

The open peek's steady Working and Thinking loops need no engine callback. After Working's
first second or Thinking's 3.84-second gather, a native animated shader uniform follows
every display refresh at either setting. Movement depends on elapsed time, not the number of
frames. A turn or a change of state [hands control back to `Stage`](kumo.md#the-shader-kumo).
The ambient header still uses the pacer, even uncapped.

A paced Kumo asks for its next callback at `Pacer::request_at`, a refresh and a half before the
one the pace draws, so only that refresh and the one before it, which the pace drops, wake
NativeShell's frame ticker and the engine: two callbacks a drawn frame, where asking on every
refresh took four at 36 fps on 144 Hz. The margin covers a frame stamped after
its refresh and a timer that wakes late. Before the first frame, uncapped, with no known
refresh, in focus, or when the pace draws every second refresh (ambient at 50 to 75 Hz), where
waiting would skip none, it asks at once and the pace drops what comes early. Windows wakes timers on
its 15.6 ms tick, which would land that ask a refresh or more late, so the wait holds a 1 ms
timer period (`Timers::fine`, `timeBeginPeriod`) for its own length only, never while Kumo rests;
macOS timers are taken to need nothing (unmeasured).

## The drawing overlay

A drawing's `FrameLoop` is paced by the cap and its ticks come from the stage thread, so it
depends on no panel or dock window being shown. While the drawing's host reads hidden its tick is
held, and it is due again once the host reads visible.

A screen hold's line is the one thing here that isn't paced by the cap. While the keys are down
every tick samples the pointer ([shell-nsh.md](shell-nsh.md#the-drawing-owners-port)), and the ticks
go on until the line ends.

Each accepted drawing frame samples scene views at their own absolute clocks; the pacer's
capped delta never becomes a drawing's lifetime clock. Only changed samples are painted. The loop
idles when nothing moves.

A drawing's entrance starts at the overlay's first paint of its step, so a slow first paint,
such as a cold drawing host's, doesn't spend the entrance off screen. Until then the step's
first sample with something to paint is kept and drawing frames leave it as it is. When the
step's objects appear only later, after a delay, a word offset or a delayed parent, that sample
is taken at the first one's appearance even if its wake runs late, so it shows the object's
initial pose. Observing the paint begins the entrance and rearms the drawing's loop, which may
have rested meanwhile (scene.md, "Serialized activation and first-paint acknowledgement").
The exception is a step activated before its predecessor's first paint: the predecessor keeps
its staged clock, so it can first appear part-way through its entrance, and the paint begins
only the newer step's entrance. A first paint that never comes has no timeout; the 60-second
motion deadline bounds motion, not this wait.

Advance, retained-frame sampling, scene motion demand and future-wake selection use one
sampled Instant per owner update.
The final pose is sampled before the loop rests.

A future scene start or delayed entrance at rest uses the scene watchdog, armed to the earliest preparation/recovery deadline or scene wake. While views animate,
the drawing's ticks advance them instead of adding a second timer loop. Every
change recomputes demand; Stop, clear, disconnect and stale worker answers cannot restart
halted motion. A resting static drawing asks for no more frames.

Scene wakes are checked absolute additions to the adoption origin, not a fresh `now` plus
a rounded remaining duration. Fractional-millisecond samples therefore preserve the same
deadline and timer while Kumo moves. Overflow supplies no representable deadline and never
marks pending work complete; connection and deadline identities fence stale callbacks.

## The present budget

A frame in one of Kumochi's transparent top-level windows shows at the next refresh only if Windows' compositor picks it up in time. Measured with
an earlier version of the shell, on a 144 Hz display, where a refresh is 6.94 ms:

- **The pickup point.** A frame shows at the next refresh only when its GPU work has finished
  about 6.3 to 6.5 ms after the vblank, about half a millisecond before the next one.
- **A miss costs a whole refresh.** Every frame is still presented, but one that lands past the
  point is shown a refresh later or replaced by the next. While frames land around the point,
  the shown rate falls far below the present rate.
- **GPU load is shared.** A window's GPU work costs the other windows frames through the
  compositor: with a long hold line up in the drawing's window, a second window lost frames too
  (down to 76 shown a second). A CPU delay of up to 5 ms before the drawing's Present cost that
  window nothing.

| Delay before the overlay's Present | GPU done, after the vblank | Shown a second |
|---|---|---|
| 0 to 2 ms | 3.5 to 5.6 ms | 141 to 144 |
| 3 ms | about 6.4 ms | 133 to 140 |
| 4 ms | past the next vblank | 69 to 136 |
| 5 ms | a refresh later, steadily | 135 to 141 |

**Method.** A local probe, not in the repository, read each window's swap chain's own frame
statistics (`GetFrameStatistics`, which the overlay's composition swap chain reports) after
every Present, and timed each Present from the vsync tick and from the vblank
(`DwmGetCompositionTimingInfo`), with PresentMon on the shell beside it; for the overlay's swap
chain PresentMon lists only the presents that were shown. For the pickup point it held a spin
delay before the overlay's Present, 0 to 6 ms in 1 ms steps, each over a 5-second stroke whose
GPU work stayed under 0.5 ms.

**Limits.** One machine: Windows 11 build 26200, an NVIDIA RTX 3090, one 2,560 by 1,440 display
at 144 Hz and 100% scale. One run of each step. The try builds' profile: release with debug
assertions, without them in the window backend. Nothing was measured at 60 Hz, on another GPU
or with a second display, so the point there is unknown.
