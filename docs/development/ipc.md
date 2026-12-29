# The pipes and the handshake

The shell link resolves the sibling brain executable at preparation. On its background thread,
`platform::connect` picks the route; on Windows the detached route (`connect_brain`) tries the
control pipe before starting the detached brain.
A missing pipe can start the brain once, and a build mismatch lets it try starting again after
that server exits. A busy pipe is retried and a foreign server is refused. The connector checks
the server image before sending a greeting on either leg, opens the data leg only after Welcome,
and writes the drawing-font startup frame before returning both pipes with their ordinary I/O
timeouts restored. Those writes are not an acknowledgement that the brain accepted the data leg.
`platform/connect.rs` holds what every route shares: the two-leg handshake, the greetings, the
error taxonomy and the table that turns a brain's exit code into a refusal. Each launch route has
its own module beside it: `connect/detached.rs` (the named pipes above), `connect/gate.rs` (the
Windows scoped gate) and `connect/pair.rs` (the macOS child over its socket pairs).
The link retains parked Quit, reconnect state, and the decision to publish Connected. On Linux,
link preparation still reports Unsupported without opening a transport or starting a process.

## Greeting authorization

The existing pipe transport checks the capability in constant time before comparing the build,
on both control and data. A correct capability with a wrong control build still gets
`BuildMismatch`; any data greeting that fails either check is refused as a wrong capability.

`Hello::session` keeps the same field and tag layout but fills the capability field with 32
zero bytes. The local transport selects the authorization method; a session-bound greeting must
come from the authenticated pair's own reader, match the build, and carry only that zero
placeholder on either leg. A nonzero placeholder is refused without capability fallback.
Only the macOS pair's greeting reads construct a bound greeting, from a frame they opened
themselves; on other platforms the type has no values. Neither shell startup nor brain
admission selects session authorization yet.

## Queued-required session mode

Both Windows shells select queued-required and send QueuedHello on both pipes. Their output is
Conducted, except in a NativeShell that doesn't draw, which asks for Plain. The brain still accepts Legacy: control Hello, Welcome, then data
Hello, with their existing bytes. Both modes follow their data Hello with one drawing-font
startup frame.
The queued data Hello echoes this Welcome's incarnation and issue epoch. The brain
checks the executable, matching build and capability on both legs and the existing same-process
pairing. It refuses a mixed mode or a data Hello from another session. In either mode, one
absolute deadline covers startup through ShellTuning acceptance; refusal renews both pipe
instances.

After a deliberate Talk-back switch, the replacement's control greeting names the previous
pair in `QueuedAudioReconnect`. Its data greeting still echoes the new Welcome. Only a match
with the last authenticated queued pair makes the replacement replay ChatGPT account state
without reloading the vault or retrying the catalog; an old pair, a restarted brain, or a genuine
loss uses normal connection behavior. Pipe authentication and output registration are unchanged.

This negotiates a requirement, not an installed audio output. An authenticated queued pair
installs the exact reserved issue session. Both pipes return to regular I/O after their bounded
handshake. There is no queued-to-Legacy fallback.
The Brain starts each queued pair closed to turns. It sends
`QueuedAudioRegistered(output)` once, only after a valid `QueuedAudioOutput` installs the
exact logical output in Queued mode. It opens admission only if that receipt queues.
Early turn frames (typed, repeat or ask) and new hold intent end the pair without buffering for
later; settings, recovery, and cleanup keep their existing paths. A duplicate registration,
Legacy announcement, current-output withdrawal, or failed receipt enqueue ends the pair.
A Legacy session that sends `QueuedAudioOutput` ends too, before anything is installed.
The receipt isn't proof of playback, silence, or the shell having received it.

The queued shell link registers its logical output after the first Settings, even with Talk-back
off. It accepts the exact registration receipt once, by the original startup deadline, and then
tells the UI the pair admits turns (`LinkEvent::TextReady`). The link refuses a turn sent before
that, so the composer holds an Enter pressed in that window and sends the draft at that pair's
`TextReady` if the draft and its conversation are unchanged; otherwise the draft waits for another
Enter. Closing the composer, Quit or the pair ending drops it, and a pair that misses its startup
deadline ends. A change
to Talk-back ends the pair rather than changing its audio contract in place; output failure
doesn't turn an audio-required pair into a text-only pair. Its data reader can wait on one charged Plain
announcement or PCM frame until the control reader names that run. Control stays available while
the data head waits, and the session owner wakes that head on binding, returned capacity, revocation
or close. The registration declares the pair's narration: `Conducted` only when a narration
bridge owns the pair, otherwise `Plain`. The brain sets its narration and its pump's first-PCM
timing from that accepted declaration, never from how its pump was created. In Plain mode,
Speech-start announcements and scene speech promises end the pair without credit, so the brain
sends a speech-start step's `say` there as a Plain segment with no promise. The changed
registration needs no version field: Hello already requires the exact same build on both sides,
so an older shell is refused before it can register.
Talk-back-off typed turns bind the same run identity but start no speaker worker. They owe
no audio receipts. Unexpected speech ends a silent pair without credit, before waiting for a
run to be named or draining a stopped or ended run.
Speaking runs use the existing per-run worker. A Stop fences that run's late PCM, and a replacement
cannot use closing a pipe or freeing a device permit as proof of quiet.
Esc fences the scene before offering Stop or StopScenes to its exact session's control mailbox.
A SceneFailed caused by host refusal follows in that same mailbox; neither offer takes the
outbox mutex. If the scene stream is broken or the mailbox or queued speaker refuses Stop,
admission closes on that session before background teardown aborts either pipe. A new pair
refused for unproved quiet waits for explicit Retry. A refused speech retirement aborts the
original pair immediately and seals wire reporting. The old worker has one bounded drain to
prove its callback quiet locally; only then does the link offer Retry. If it can't prove quiet,
the connection remains unavailable until restart. No old receipt goes to a replacement pair.

The queued shell checks fresh typed intent before changing the composer or its recovery state.
Enter while admission is closed does not submit; it keeps the draft and does not replay it when
the pair becomes ready. It checks the same owner again while offering the turn to the outbox.
A refused enqueue reserves no turn and does not discard older recovery. One accepted offer can
name one run, or be refused by its own turn number. Typed admission checks the outbox and output
under their short state locks, so contention alone doesn't drop Enter. The native eligibility probe
never waits for those locks: it refuses the press if it can't check eligibility. The owner checks saved
consent again before offering the Hold. The Plain path admits a Hold only once that registered pair knows
Show Screen, either way, and with Talk-back unchanged since the pair
opened: its first change in either direction ends the pair's Hold admission. A pending
change to either preference closes Hold admission; this includes settings and installer writes that can
change an inherited value. The brain cancels an in-flight Hold when it takes such a change
before submit. The shell keeps the recognized gesture and its release in the same ordered
outbox. Revocation closes capture and enqueue for that gesture. Before writing a queued PCM
frame the data writer rechecks its authority, so a normal release can send its tail. The
check and write are separate: a frame already captured can still cross the local pipe.
When cancellation wins before decode admission, the brain drops audio it has already received
and rejects late PCM for that gesture. If decode has already been admitted, cancellation
that wins before the Brain handles its result discards the words instead.
The mic Stop receipt clears microphone debt, not the reservation. Only the
matching Hold run after release consumes that reservation, or a matching terminal Hold status
clears it. A silent Hold starts no speaker. With Show Screen on, a queued Hold is a screen hold
exactly as [Screen release](#screen-release) and [Notice revision](#notice-revision) describe:
the outbox admits `ScreenHoldRecognized` under the voice recognition's rule, and `ScreenRelease`
only while that gesture is listening, ahead of its `KeyUp`. The picture is taken by the brain's
worker, so no frame crosses the pipe, and a cancel or consent change before submit discards it.
AskAbout is a turn on a registered queued pair like `TextSubmit`; conducted Speech is still
unsupported on Plain queued pairs.

A queued pair prepared as `Conducted` selects a separate internal adapter on the same authenticated
pair. Each attendance owns a fresh bridge; neither a reconnect nor a new run inherits the
old speaker's wake. The bridge matches the scene's durable speech promise to the ordered
announcement on that registered session before passing either authority or PCM to the queued
worker. It sends the existing decision only when the worker has applied the exact local
binding. The brain's decision-taken frame settles decision consumption; it never
authorizes local staging. A durable absent promise permits authored timing for that
step; a promised step stays unresolved until its announcement matches. The v1
drawing reducer chooses the presentation boundary. A replacement uses only
`ScenesReplaced`: it keeps the victim's last paint until the successor takes over.
A clear, scene failure, discarded replacement, or deletion uses `ScenesRemoved`,
even when no narration is queued. These markers precede any retained narration
metadata that hasn't entered the writer. A removed segment still owes its empty
retirement and an unbound live assignment sends an exact Discard. A replacement
fences the victim assignment at the data reader; a busy output owner defers the
Discard without lifting that fence. Stop alone revokes run output, not the scene
boundary. A durable `SceneCutApplied` to zero is terminal and stays after the
commits it names; a cut that keeps paint is not terminal.
A run can promise several speech steps, and several commit and announcement pairs can precede
the first PCM. The Shell records each commit and announcement as it arrives, in segment order,
so later metadata never waits on an earlier step's audio. Only the lowest announced step that
hasn't settled goes to the worker and answers the presenter's lookup; a later promised step
stays unresolved. Decisions leave in segment order, each once, with at most one unacknowledged
per pair across runs, so a removed step's Discard waits for the earlier receipt. Nonempty PCM
for an announced speech step ends the pair unless the Shell has already enqueued that step's
local Allow; empty finals, Plain PCM and a stopped run's drain pass. An exact `RunEnd` or the
worker's exit settles every step whose decision hasn't gone out, without sending one. Such a
step that nobody bound and nothing stopped or removed keeps its authored timing. A step reserves
that fallback's slot when it's promised and frees it once it sends a decision, settles or
retires, so a promise waits for the presenter to consume a scene retirement rather than lose the
fallback, and the fallback outlasts the next run's first promise until its scene retires. The
data reader keeps the scenes it has seen begin, through `SceneBegin` or a recovered snapshot's
chunk zero, and not yet seen removed, replaced or cut to zero, at most `MAX_VISIBLE_SCENES` of
them. A promise
for a scene outside that set, including one whose begin the brain dropped unwritten, is retired:
it never falls back and never paints, and a commit without a promise there reserves nothing.
A run stopped
by Esc or by the brain's revoke releases its narration at its exact `RunEnd` without waiting
for a UI pass. Its steps have no sentence left to wait for, so the stop wakes the presenter and
each takes its authored timing at once, unless its drawing was stopped too or the data reader saw
its scene go.
An explicitly stopped run's commit, after Esc or the brain's revoke alike, can still reach the
reader after the next run has been named or stopped. The commit goes to the stopped scene mirror; a matching
announcement returns credit once without binding or sending a speech decision. The
pair keeps at most one stopped predecessor until the data reader sees that run's
`RunEnd` or the pair closes. A commit can arrive on its own if Stop revoked the
announcement before the writer started it. The next typed intent keeps its draft
while both slots are occupied; neither quiet nor a different run's marker releases
the predecessor. For a natural end, the exact data `RunEnd` and settled drawing binding
release the run's narration for the next reply. That releases the audio binding, not an
already installed frame or its outstanding paint receipt. Decision receipts remain on the
control pipe. Link preparation takes the narration mode explicitly; both Windows shells
prepare `Conducted` on their queued-required session when they draw, which selects the narrated
adapter.

## Voice-only hold messages

`VoiceHoldRecognized` carries a connection-local gesture, exact thread/New target and
selection revision without screen authority. `VoiceHoldStatus::Admitted` grants input
preparation, not Listening: collection also needs the matching running/UI receipt.
`VoiceHoldStopped` means that source generation physically stopped and joined; KeyUp,
cancel, EOF and deadlines are not substitutes. These appended messages preserve old tags
and remain payload-redacted in the pipe tap. Existing `MicPcm` and KeyUp shapes stay unchanged.
The appended `VoiceHoldStopAccepted` acknowledges a processed receipt. The Shell retains
one reserved/completed receipt until acceptance of its gesture on the connection that last carried it,
replaying only completed metadata on reconnect, never audio or input. Brain device debt
keeps its authenticated process handle: a matching same-live-process receipt or confirmed
old-process exit can release it, not a timeout or connection replacement. A receipt whose
process can't be checked stays unanswered, and the connection's existing 500 ms tick checks it
again until it can answer, even with no run; it sends no ping and ends nothing while idle.
The default 10-second startup and 2-second final-PCM drain bounds can be shortened by the
connection's tuning. Expiry is terminal but never releases an unconfirmed device owner.

`EventsChanged { thread }` (data tag 24) says a thread's stored events changed with no run frame,
such as a held turn's picture marked sent, a stored turn that set a task to the local default it
followed, an issue draft whose run is already over, or Kumo's note that a task was stopped or deleted.
The brain sends a picture's only on the hold's own connection, after queuing the write, so any page
read that follows it waits for that write attempt to finish, which doesn't prove it succeeded. It sends
such a task's, a draft's and a note's once it is stored. A draft whose run goes on is read when that run
ends, so its card never shows above live text that came before it. The shell gives it to both the panel
and the chat; each rereads
its newest page only if that thread is open, replacing
its cached rows so older ones reload through pagination, or, where a window holds rows already read,
updating them page by page and dropping any the store took away, and the frame's credit comes back once.

The appended data frames `HoldWords { gesture, words }` (tag 22) and
`HoldStored { gesture }` (tag 23) carry a held recognition's words, at most
`MAX_TRANSCRIPT_BYTES`, and the receipt that its turn is stored. Both travel on the data pipe so
the receipt follows the words in one FIFO. The shell takes them straight from the link, not
through the run-keyed buffer, and on the live session returns their credit whether it keeps
them or not; frames from an earlier connection are dropped without credit. Words
over the bound are refused without being echoed. `words` is `Content`, which prints only
its length, and the tap records the op name only. See
[Voice](voice.md#held-words-after-a-lost-brain).

## Screen holds

The appended `ScreenHolds` tells the shell whether a hold also sends the model a picture of the
screen ([screen release](#screen-release)): `On { model, connection, slug, revision }` with the model's display
name, the route and model a hold's picture goes to and the offer's
[revision](#notice-revision), or `Off` with `ModelCantSee`,
`NotReady` (the catalog isn't read, or no model is chosen), `Unsupported` (no display capture on
this platform, or the worker found at the session's first screen hold that this system can't
capture) or the appended `TurnedOff` (the user's switch, `show_screen`). The appended
`TypedOnly { model, connection, slug, revision }` is that switch off while the model could take a
picture: a hold reads it as `TurnedOff` (`ScreenHolds::for_hold`), and a typed message that asks for
the screen reads it as `On` (`for_typed`), for that message only. The appended `TypedOff` is that
switch off while no picture could go: a hold reads it as `TurnedOff` too, and a typed message as the
`ModelCantSee` or `NotReady` it carries. The brain sends either only while
`TYPED_SCREEN` is on, as it is, and the switch is known to be saved off, and
`Off(TurnedOff)` otherwise. A switch that only reads as off, because the file can't be read, its
value isn't a boolean or a save wasn't confirmed, offers nothing, and neither does one whose save is
still out: that save withdraws every picture as it commits. `ScreenHolds` is for the standing
notice and for which hold message the shell sends: `ScreenHoldRecognized` only while it's `On`,
otherwise `VoiceHoldRecognized`. It spoke for `screen_holds` and the window under the pointer
until the shell began sending screen holds. Both changed in one commit, so the notice never spoke
for one setting while a hold sent what the other governs. `HoldRecognized` is that earlier hold,
which the shell no longer sends, and the brain takes it as a voice hold: it answers
`CaptureFailed`, which ends the lease, and starts no capture. It carries the gesture, the thread, the selection revision,
the pointer sampled once at recognition, the exclusion lease, the recognition time and the
appended `notice` ([notice revision](#notice-revision)). Its
fields changed in place, not by appending: `pointer_display`, the display that held the pointer,
was replaced by `selection` and a physical `pointer`, and its smallest encoding went from 9 bytes
to 8, then back to 9 with the appended `notice` (one byte when none). That was safe because nothing sent it then and the build-id handshake refuses mixed
binaries.

The appended `HoldScreen { gesture, outcome }` says what a screen hold, or a voice hold whose model
can't be sent images, carried into its turn, once: `Attached` for the window's image when a send carrying it settles after attempting a
write, or, when its
run's first request starts, `NotIncluded` with one of nine fixed classes. The last three are appended: `ModelCantSee` for a hold whose
thread is pinned to a model that can't be sent images, `Mirrored` for a display under the pointer
that is mirrored, and `NotPermitted` for a system that hasn't allowed Kumochi to record the screen,
which only the Mac's worker answers. Nothing in it names a window. A history
page carries the same value on the turn's user event as the appended
`PageEventKind::HeldTurn { screen }` (tag 6), read from the run's stored `screen`
([store](store.md#tables)). The value is stored with the turn, before any request exists. A
picture is stored pending: a page reads it as no picture while its run is active and as sent once
the run has ended. A send that may have written it marks it sent, and the brain clears it when its
run ends before any write of a request carrying it was attempted
([engines](engines.md#the-bound)). The shell shows a `HeldTurn`
as a user turn with one thing under it. A turn whose picture is recorded (`Attached`, `Screen`)
gets an icon whose tooltip and accessible label say which picture may have been sent and that the
app doesn't save the image in chat history. The icon can appear only after history refreshes:
while a run is active a loaded turn stays plain until history is read again, so a missing icon
doesn't prove no picture was sent. It over-reports where the store does: a write that was
attempted but may not have been
accepted, Kumochi exiting before the send outcome is recorded, and a failed write of the mark or
of its clear. A late unsent settlement after the run ended leaves a loaded row saying sent until
a re-read. Any other turn gets one line saying why no
picture was included. Neither names a model, because nothing records which model a held turn
ran on. `HeldScreen::Withdrawn` (tag 2) is
appended for history only: a turn whose image the user withdrew by turning screen holds off
before any send carrying it attempted a write. No `HoldScreen` ever carries it, because that run fails
first.

`SettingsOp::SetScreenHolds` is appended, and `SettingsView` gains `screen_holds` (on when a
settings file has no key, off when it can't be read). A new struct field isn't append-only in
postcard, whose fields are positional; it's safe only because the build-id handshake refuses
mixed binaries.

The brain sends `ScreenHolds` for the default model once a connection opens, after `Welcome` and
the voice view, and again only when a saved settings change, a catalog read or an account
operation the shell sent (a sign-out clears the catalog at once) moves it, or when the route's
sign-in or Claude Code's generation changes under it. In the running phase
the shell keeps a connection's last `ScreenHolds` until that connection ends, and a
`HoldScreen` that refuses the current hold's picture sets that hold's line, once; either one
from another connection is dropped. Before `Welcome` the shell rejects either one and ends the connection.
All three are payload-redacted in the pipe tap.

The appended `ScreenOfferFor(Option<ScreenRecipient>)` (control tag 45, shell to brain) asks the
brain to make `ScreenHolds` speak for one model, the shown chat's own committed choice, by route
and slug at any effort; `None` asks for the default again. The brain keeps one offer per
connection, for the model last asked about, else the default, and forgets the ask when a
connection opens. Every ask is answered by one `ScreenOfferAnswered(ScreenHolds)` (control tag 49,
brain to shell), even when nothing changed. Plain `ScreenHolds` never answers an ask;
after that the offer follows that model's route: its sign-in, its catalog or Claude Code's
generation. The ask authorizes nothing: a picture goes only to the offered model when the hold's
own thread reads as that model ([notice revision](#notice-revision)). It fits the shell's 64-byte
control slot, and the tap records its op and length only. The GPUI shell never sends it, so it
gets the default's offer as before; a scoped Gate admits only `ScreenOfferFor(None)`, so a
shell on one never asks about an own model. The answer's payload is also redacted.

The authenticated control stream has one writer in each direction. Each queued ask is read
once and answered synchronously in order, or the pair ends, including on failure to encode or
queue the answer. An answer crosses the shell link as one event with the pair's generation.
There is no replay, coalescing or retransmission. This lets [the shell](runs.md#screen-offers)
keep at most one outstanding ask without an echoed request id. Even after a timeout its slot
can't be reused until its answer drains or the connection ends.

A debug brain using the fixture engine sends the fieldless `FixtureEngineActive` control frame
once after the pair opens. It doesn't change the handshake. A debug shell shows the Chat marker
only for the current connection and clears it when the link changes.

`ScreenHolds` speaks for the default model unless a shell asks about another: NativeShell asks
about the shown chat's own model, while the GPUI shell never asks and keeps the default's offer.
A turn's image goes to its run's model, which is the thread's own when it has one. So
the shell sends `ScreenHoldRecognized` only when three
things hold at recognition, and a hold's line and the conversation's screen note
([presence](presence.md#the-line-and-hit-testing)) read the same check
(`Runs::screen_notice` for `Runs::screen_target`), so neither names a model the image won't
reach:

1. the stored state is `On { connection, slug, model }`;
2. the offer answers the target: under the standing `ScreenHolds` it runs on the default
   (`ScreenTarget::Model` with `own: false`) by the brain's committed answer about its choice,
   read by id (`Runs::model_choice`): a New chat, a chat that inherits, or one whose saved
   choice is the default's route and slug at any effort, Kumo's main chat included. A
   different choice is `OwnModel`, listed or not, unless an answered request named it, which
   makes it `Model` with `own: true`. A chat with no answer on this connection, an unanswered
   write, a missing chat or no default yet is `Unsettled`. An `OwnModel` or `Unsettled` target
   is voice only. The thread list's rows are never read for them;
3. the `On`'s connection and slug are the shell's own newest default, queued before saved -
   or, under an answered request, the model it named; the notice names the brain's `model`,
   and display names are never compared. Between a default
   change the shell sent and the brain's next `ScreenHolds`, the stored `On` still names the old
   model and counts as not ready.

The frozen GPUI shell builds its target from the thread list's row instead
(`ScreenTarget::from_list_row`), so a row not read on this connection counts as the default
there; the brain proves the recipient before any capture ([notice revision](#notice-revision)).

The positive conversation note describes the offer at that point in the conversation,
not the next hold. It can stay after the default model changes or screen sharing is turned
off. A `ModelCantSee` refusal carries no model identity, so its note names no model even
when the shell already has a newer default.

Under that check the shell sends `ScreenHoldRecognized` and takes nothing of the screen. It asks
the same check once more for that gesture: when the keys come up, or as soon as the check stops
holding while they are down. Only a yes at release takes the
[exclusion lease](screen.md#local-shell-exclusion) and sends the release, and a no is final for
that gesture. The brain checks its own gate at admission and again at release, so an
out-of-date `On` costs at most the lease.

## Notice revision

`NoticeRevision` names one `On` or `TypedOnly`. The brain counts it up on each connection, from 1, whenever what
the gate authorizes changes: a different route or model, the gate closing, the user's switch, a new sign-in on the
route, or, for a Claude Code offer only, a move of Claude Code's generation. A new display name
alone keeps it, and a new connection starts again from 1. A 0 doesn't decode.

`ScreenHoldRecognized` and `ScreenRelease` carry, as `notice`, the offer the hold's first input
was seen under. The user's show-screen setting is the choice; `notice` binds a gesture to the
offer that choice was under, not to anything drawn. The shell publishes its current offer for the
native callback whenever a link event, a target change or the show-screen box changes it: the
stored `On`'s revision, only while it names exactly the target model's route and slug, the box
is on, and the target runs on that model by its committed answer (`Model`, the standing default
or an answered own-model request; [screen holds](#screen-holds)). No answer on this connection,
a row read on an earlier one or the thread list's row is no proof either way. Turning the box
off ends the published offer at once, before the save is sent, so a save that can't be queued
or is refused never gives a press seen under the old offer the screen. The offer is bound to the
connection, the choice revision and the target, and a local epoch counts every change, so an
offer that went and came back is another one. The native callback freezes the published offer at
the gesture's key-down, before any delivery is deferred, and keeps it only for that key-down's
connection, choice and target. Recognition sends it only while it is still the published offer,
else the hold is voice-only; release sends it only while it still is, else the hold goes on
without the picture. A later offer never upgrades a gesture seen under none.

A target with no committed answer on this connection is `Unsettled`, so NativeShell publishes no
offer for it. Only the frozen GPUI shell offers a conditional candidate, for a thread whose row it
didn't read (`ScreenTarget::from_list_row`): not shell proof of the recipient or its
capability. The brain arms a screen hold only for the revision it last sent while that offer
still says what it would send now (route, slug and sign-in), and keeps that revision and that
offer's route and slug as the hold's recipient, whichever model the offer was asked about. When
the hold's thread is read, a different choice whose gate is open closes an armed part `NotReady`.
A release starts a capture only when its `notice` is the revision the hold was armed under, that offer
still names the armed recipient, the gate is open for it, and the hold's own read recipient is
exactly the armed route and slug; the hand-over checks the read recipient once more. None, an
older or a newer revision, a new sign-in, an ask that moved the offer, an unread recipient or a
different pin captures nothing. A moved offer cannot report the new recipient's capabilities on
the old turn. An ask that leaves and comes back (A, B, A) gets a new revision
each time, so a gesture under the first never releases.

## Screen release

A hold shows the model one picture of the screen, taken when the keys are released
([presence](presence.md#a-screen-holds-pointer-line) has the shell's side).

The appended `ScreenHoldRecognized { gesture, thread, selection, t_qpc, notice }` (tag 29) is a
recognized hold of that kind. It carries no lease and no pointer, because nothing of the screen
is taken while the keys are down. The appended
`ScreenRelease { gesture, lease, t_qpc, excluded_qpc, pointer, path, notice }` (tag 30) is its release:
the exclusion lease the shell took at release, the release time, the time the lease's last window
was excluded from capture (a frame drawn before it may still show the shell), the pointer, which
picks the display, the pointer's path over the hold, and the recognition's `notice`.

- `PointerPath` holds at most 2,048 `PhysicalPoint`s (`MAX_PATH_POINTS`), oldest first, and is
  empty when the pointer never moved. `PointerPath::check` refuses a longer one, and whoever
  receives a path calls it before using the points.
- A point is two varints of up to five bytes each, so the largest `ScreenRelease` is 20,534
  payload bytes, inside the 64 KiB control cap.
- Where the user pointed is theirs. `PointerPath`'s `Debug` prints only its count and
  `ReleasePointer`'s prints no numbers. Neither message is on the tap's content-free list, so a
  recording holds only their op and length.
- The brain admits a `ScreenHoldRecognized` as it would a voice hold and arms its screen part;
  `ScreenReleaseVisible` from NativeShell and the legacy `ScreenRelease` use the same capture
  admission ([screen](screen.md)). A release that starts nothing is
  answered `CaptureFailed` with `Unavailable`, which ends its lease. One for
  a screen hold whose capture is running is dropped unanswered instead, because that answer
  would end the running capture's lease.

`ScreenReleaseVisible` (tag 48) appends the same release with a display and a visible path
instead of the opaque `PointerPath`. Each retained point has one nonzero opacity byte. The path
is empty for no ink or contains 2–2,048 points, with a maximum control payload of 22,613 bytes.
`display`, after the pointer, is an optional `DisplayId`: an opaque nonzero 64-bit name for the
display the pointer was on. The Mac sends Quartz's display ID, read with the pointer while the
arrangement stayed the same, and Windows a hash of the monitor's device and path, or none when they
can't be read ([screen](screen.md#display-under-a-point)). The trail's display is only a rectangle, which another
display can take over. The release pointer and its visible samples must be inside that rectangle.
All lease, model,
notice and deadline checks are shared. Neither release records its ink; the new variant does
not change tag 30 or the cross-build bootstrap. NativeShell uses the visible variant even if
it drew the budget fallback stroke: that receipt records full opacity for every point. A nonempty
visible path keeps its trail frozen and its exclusion lease outstanding until sealing, failure
or expiry. Empty paths and legacy `ScreenRelease` still end their lease when the worker holds the frame.
The renderer's `TrailSample` (display-local offset and birth time) is in-process scratch,
not part of either release payload.

`HeldScreen::Screen` (tag 3) is appended for a turn that carried the screen's picture. The store
writes it as `screen` ([store](store.md#tables)), so a turn stored as `attached` still reads as
the window.

`HeldScreen::Unsent` (tag 4) is appended for history only: a held turn whose picture never left,
since no request carrying it was written. It replaces the cleared mark, so a page reads it as a
held turn with no picture icon and no line, and a Try again repeat of it says Try again without
the screenshot. No `HoldScreen` carries it, and an older reader can't decode the nested tag; the
build-id handshake keeps those binaries apart.

`SettingsOp::SetShowScreen` (tag 15) is appended and `SettingsView` gains `show_screen`, under
the same handshake rule as `screen_holds`. It's a separate choice: `DEFAULT_SHOW_SCREEN` is on,
a settings file without the key reads as that default unless it stores a refusal of
`screen_holds`, and it reads as off when the file can't be read ([settings](settings.md)). The
Privacy tab's checkbox sends the op, and nothing sends `SetScreenHolds` any more. The brain reads
the field to gate a screen hold's picture and to say `ScreenHolds`.

## Anthropic paste metadata

The build-id handshake rejects mixed binaries before decoding connection work.
`AnthropicKeyStaged` retains its variant index with a new plan-id field;
`BeginAnthropicKeyStage { request, len }` is appended. The brain alone mints
the write-once generation using the validated trimmed byte length (16–2048).
`AnthropicKeyStage { request, result }` and `AnthropicKeyStageDone { plan,
result }` are appended control replies. They carry metadata and closed errors,
never a key, target supplied by the shell or provider text. The tap keeps only
the staging operation's name: it drops the payload and its wire length, since
the encoded size can reveal the length's encoding width. Debug also omits the
trimmed length and plan identity. Authority layouts hide byte and chunk counts
in Debug, and a failed staged cleanup logs once without counting failed chunks.

The Connections snapshot pairs the Anthropic key's status with its non-secret
authority revision. Remove names that exact revision; the worker compares it
inside the removal transaction even on retry. A mismatch changes neither the
active key nor its pending plan, and the brain reloads the current key state.
The separate removal reply names the request on the same authenticated link.
A combined Connections snapshot is never a removal receipt, even if it says
Unconfirmed or Missing. A refused commit leaves the exact revision retryable.

After an unknown save, a recovery Check uses its own request number. The
credential worker reads the current key after already admitted adoptions. The
brain sends the local result (no key, the stored revision, or an unreadable
store) after the snapshot on the same link. Only a matching, successful local
read unlocks paste or removal. The catalog reports its own outcome separately.
At 30 seconds an outstanding local read answers as unreadable (`read: None`),
once, on the requesting link. A retry has a new request number; the worker's late
answer can't settle it.

The runtime binds Begin replies/admission to the authenticated shell epoch,
clears admission on disconnect and refuses staging controls in offline drain.
A current Begin whose plan races removal of its base gets Unavailable, not a
permit or a silent timeout.
The credential worker has no link epoch: its FIFO and one-use ids govern
durable work. A committed adoption updates the brain-wide key by generation
even after disconnect, while its paste reply cannot cross to a new shell.
Admission and failure preserve the working key and catalog; only a committed
replacement starts its catalog check. The shell link emits both replies as
generation-tagged KeyStage events for the separate Accounts paste consumer.

### Private submission layout

`protocol::key_submission` defines a fixed, 2,096-byte body, which is not a pipe message,
tap record or encryption scheme. The first 48
bytes are `ANTHSUB` and version byte 1, the negotiated `IssueSession` incarnation
and epoch, request number (three little-endian `u64`s), target byte and little-endian
`u64` revision (0/zero for missing, 1/nonzero for present), little-endian `u16` key
length and five zero bytes. The remaining 2,048 bytes hold the canonical 16–2,048
key bytes followed by zero padding. A receiver must supply the independently expected
binding, not its local session counter. The check compares the entire 41-byte binding
first. A short or different prefix returns `WrongBinding`; after a match, even a wrong
body size is a malformed submission for that slot. The check lends the key without trimming
or copying it. Endpoint owners must protect and wipe their buffers; a layout match proves
neither peer identity nor provider acceptance.

The same module defines the private frame on the wire, `FRAME_LEN` (2,100 bytes): the
control pipe's 4-byte little-endian length (2,096) followed by the body, so a shell can
keep the whole frame in one guarded buffer and write it once. `draft_region` is where a
typed draft goes, and `Binding::pack_draft` turns it into a frame in place: it trims the
draft as `validate_anthropic_key` does (the only trimming anywhere on this path), writes
the length, binding and key length, and zeroes the rest. Any refusal leaves the whole
frame zeroed. The first byte of the packed, unsealed body is `A`. It is not a
`ControlToBrain` tag, so that body read as a control frame fails to decode.

The shell control writer accepts a submission marker only with one matching
private frame in that connection's outbox. The public control senders reject bare markers.
Queue refusal drops the frame. The writer takes it out of the slot before I/O, then writes
the marker and the whole frame in order, without reading another command between them.
Cancel follows both. Each write uses the same absolute deadline, 30 seconds from queuing
Begin; it does not change the reader's timeout. A missing frame, short write, error or
expiry breaks the connection. The frame is wiped on drop, including on teardown.
The [Windows adapter](accounts.md) protects only the 2,096-byte body,
not the four-byte length. The reader must receive the entire body before opening it.
An incomplete body ends the pair. A complete body for a different request fails the
binding check and can't start a provider check.

On macOS the bound control writer seals the whole guarded frame in one encrypted
record, immediately after the marker. There is no second cipher, handshake or
plaintext fallback. The opener wipes its delivery scratch on drop. The record
reader wipes each range as it hands it out and clears any remainder on refusal or
drop. These are application buffers, not a guarantee of erasure of system or
compiler copies. Both processes check [submission admission](accounts.md) independently.

### Key check controls

NativeShell uses these controls to check a key before saving it.
Each carries metadata only; the tap records just the op name, with no
length or payload.

- `BeginAnthropicKeyCheck { request, target }` starts an attempt against the saved
  revision `target` (`None` when no key is saved). It shares one strictly increasing
  request sequence with `ReconcileAnthropicKey` on each connection.
- `SubmitAnthropicKey { request }` is the marker for one private frame that follows it
  directly on the control pipe. The pair's reader takes that frame straight after the
  marker when the attempt armed it (accounts.md); any other marker ends the pair, because
  the frame that follows can't be skipped. The erase-maintenance reader never receives
  one, so it ends that connection on a marker.
- `CommitAnthropicKey { request }` saves the checked key. It is the only step that
  changes the key's route, so it is the only one that ends a hold.
- `CancelAnthropicKeyCheck { request }` gives the attempt up.
- `AnthropicKeyCheck { request, outcome }` tells the shell where the attempt stands:
  `ReadyToSubmit`, `Checked`, `Rejected`, `Unverified`, `Committed(revision)`,
  `Failed(Changed | Unavailable | Unknown)`, or `PairUnsupported`. Only
  `PairUnsupported` is standing: the connection can't carry a key, and retrying on it
  can't help. Each `Failed` kind can pass.

The shipped build uses `Verified`. No eligible pair means no submission, never a staging
fallback. In `Legacy` tests the brain answers Begin with `Failed(Unavailable)`.

## Transport

The shell and the brain talk over two named pipes per Windows session: **control** for small,
urgent messages and **data** for everything that can grow. Frames are a `u32` little-endian
length followed by a `postcard` payload from the closed enums in `crates/protocol`. The length
is checked against the pipe's cap (64 KiB control, 256 KiB data) before anything is allocated.

The brain's platform module owns native pipe creation and peer process queries. Without the
Windows adapter, opening or creating a native pipe is unsupported. Shared frame and relay tests
can use in-memory streams, but those streams don't authenticate clients or serve as a runtime
transport.

On macOS a parent-bound brain uses two connected Unix stream pairs instead of the pipes. Only
the Dev NativeShell build starts one, through
`prepare_owned` ([shell-nsh.md](shell-nsh.md), "The Mac"); every other Mac
build exits before it links. The shell makes both pairs, sets `SO_NOSIGPIPE` on all four
ends, keeps one end of each and starts the brain with `--parent-bound`, the optional draw and
budget arguments, and the other ends on its descriptors 3 (control) and 4 (data); see
[processes.md](processes.md), "The shell's brain
child". The sockets prove only that the two ends are connected; the session handshake on top of
them authenticates.

The brain's side lives in `platform/unix/pair.rs`, reached only parent-bound. `adopt` takes the two
inherited descriptors and needs no runtime. It refuses unless each is a connected `AF_UNIX`
stream with a stable identity: two `fstat` samples that agree and have a nonzero inode, because
Darwin numbers a socket's inode lazily from zero. On macOS it also refuses an end without
`SO_NOSIGPIPE`. The two identities must
differ, so one socket can't pose as both legs. Darwin doesn't answer `SO_ACCEPTCONN` for a Unix
socket, so a listener is refused because it has no peer, and a TCP stream because its peer isn't
`AF_UNIX`. `adopt` then sets close-on-exec and non-blocking. Inside the runtime, `keyed` hands
both ends to tokio and keys the responder with the published secret, so the caller can wipe its
copy before READY. `ready` writes the one READY byte, `SESSION_READY` (`R`, 0x52), on the control
leg. It waits for room against the parent's loss and the deadline, then checks both again with no
await before each write, so a loss seen first means no byte goes out, and it stops at the first
byte written. It goes out once the instance item is published and before the shell's first
handshake message, and the shell reads the item only after it. `respond` takes that registered
pair and runs the responder handshake by one deadline: control
init and Finished, then data init and Finished, then Bind. It writes `BindAck` before it
returns an `AuthenticatedPair`, and it refuses a proof that doesn't name both of the pair's own
openers. Each greeting is read once, control first, through that leg's record reader. Each of
these sets the pair cell, so the whole pair stays refused: a read out of order, a second read, a
frame that isn't the greeting, a data greeting in the other mode, a missed deadline (checked
again after ready I/O completes), or a greeting read that's dropped part way.

`PairLegs` (`pair_legs.rs`, reached only parent-bound) runs the shared `greet` over an authenticated pair, with the
same checks in the same order as the pipes. The control greeting is authorized as `SessionBound`
(the zero placeholder) before a build mismatch is disclosed, Welcome goes out through the
control sealer, and the data greeting and text metrics come through the pair's own reader.
Acquiring the data leg does nothing, and binding names the parent shell. Three `Legs` hooks keep
transport policy out of `greet`. `fence` refuses once the shell is known to be gone; `greet`
checks it, each time with no await in between, before it reserves the session and after the data
greeting. A third hook, `before_reply`, runs right before Welcome or BuildMismatch is written:
`PairLegs` refuses there on parent loss and then on a passed deadline, since `timeout_at` polls a
ready write before its timer. The pipes check nothing in either hook, so Detached greets as
before. `mismatch_notice` runs before the BuildMismatch reply, so the pipes log a mismatch even
when the reply can't be written. `PairLegs` logs nothing and never writes its tap, since
nothing before the commit may. It writes through the pair's own `write_control`, so a write
before the control greeting refuses the pair.

`admit` runs READY by the attempt's deadline, then the handshake and then the whole greeting,
each by that deadline capped at the 5-second handshake phase. The handshake and the greeting are
each raced against the parent's loss as one unit, `read_text_metrics` included, and fenced again when they
finish. A loss drops the unit and refuses at once instead of at the deadline. A refusal drops
the pair, which closes both legs. The parent-bound root's own `admit` runs before it, once per
root. It fences and checks the clock, admits this process to the item from its own entitlements,
takes custody, where Busy makes no item call, and fences again; then the instance attempt, placed in
the root before the first item call so settlement always finds it, then a fresh `OwnedKey`. It
publishes the key, keys the pair, and drops the key, which wipes it before it is recorded. Then
it reserves Welcome's session from the root's own epochs, which the Brain later continues. After
the greeting it fences, checks the clock and takes the commit claim, with no await between them.

Serving sends ShellTuning through the pair's `write_control`, raced against the parent's loss,
then `into_legs` hands the same advanced readers and writers to `serve_split`. The greeting's
text metrics go on as a value; a frame the shell sent right after them stays in the data
reader, and a replayed TextMetrics would end serving as Broken.

The shell's side lives in `shell-core`'s `platform/unix/leg.rs` and `connect_pair`
(`platform/connect/pair.rs`). The link reaches them through `platform::connect`, and only first
light's link runs on the Mac. On macOS `session_id` is 0, since the instance item and lock are per user,
and the named-pipe connector isn't built. On macOS the
brain is the helper nested in the shell's bundle: from an absolute
`<name>.app/Contents/MacOS/<shell>` up to `Contents`, then down `BRAIN_HELPER`
(`Helpers/kumochid.app/Contents/MacOS/kumochid`); any other path is `NotFound`. Windows and Linux
keep the sibling `BRAIN_EXE`. Before the spawn the shell admits itself to the instance item from
its own entitlements, with no Keychain call; a shell that isn't entitled, as an unsigned or ad hoc
build's, is `Item` and starts no brain. After the spawn, `after_ready` reads exactly one byte on control by
what's left of the attempt's deadline, before the shell writes anything. A byte other than
READY, or the stream ending, is `Rejected`, and the deadline is `ConnectExpired`; none of them
touch the Keychain. After READY the shell turns off its core dumps (K-7, session.md); a failure
is `Harden`, with no read and no byte written. The owned link then runs its first touch (`AtReady`),
checked against the clock and custody on each side, so an answer past either doesn't count: the
shell takes its lock in the product folder the brain made, never creating that folder, and makes
`logs` only once the lock is held (`InstanceLock::try_acquire_existing`). When `logs` fails,
`Admitted::start` hands the lock back with the error; NativeShell's first touch drops it at once,
before the attempt settles. A refusal is
`FirstTouch`, with no read and no byte written, and a busy exit from the child doesn't replace it.
Each failed attempt or loss replaces `LinkHandle::reason` with its kind (a child's busy exit is
`BrainBusy`, a timeout at the deadline `Expired`), the attempts after it keep it, and a connect
clears it. A Quit keeps only a definitive refusal (a refused first touch, 75, 78, 79 or 80,
decided by `LinkError::definitive` before it reads as a `Refusal`, so a busy Windows pipe isn't 75)
beside its own receipt, never its own teardown, and a loss seen before the Quit stays `Lost`.
`prepare_owned` takes the audio session from its caller and refuses as `Unsupported`, before any
worker and whatever the policy, outside the macOS Dev and Release editions. Draw and capped starts
never relaunch: the first failed attempt or loss offers Failed without waiting and ends the link thread.
Uncapped Normal runs `NORMAL_OWNED`, which is
`Ordinary`: it reconnects after a first loss and waits for Retry as the Windows link does,
running first touch again at every READY. After first touch
the shell reads the instance item, by that `Role::Shell` admission, into a `Secret`: a boxed buffer, allocated before first touch's closing checks, that wipes itself when
dropped, so a move copies only the pointer. The clock is checked before the read and again after
it, before its answer counts, so a read that ends past the deadline is `ConnectExpired` whether it
succeeded or not. A refused read is `Item`. Either way no byte is written. Past the item, a
transport timeout at or past the deadline is `ConnectExpired` too, whether the session layer or a
frame read reports it, so a peer that authenticates and then never sends Welcome expires. From the spawn on,
custody of the child ending (reaped, Lost or Unsettled) shuts the shell's two ends down, so the
READY wait, the initiator and the wait for `Settings` return at once however long the deadline,
and the attempt is `Custody` on each side of the item read and at the handoff, each asking
whether custody has an outcome, so no item is read and no connection handed over once it has.
Attendance asks once more as Connected goes out: the event is enqueued without waiting, under the
lock that publishes custody's outcome, and refused once there is one. The legacy start retries a
full UI queue outside that lock and asks again each time; the queued start refuses a full queue,
and also counts an ended custody as cancelled while it waits for the microphone to retire. Either
way the link shows Failed, and an Ordinary one waits for Retry, with no Connected and no generation
recorded.
A failed attempt shuts its ends down before it settles, so a child that exits on EOF is reaped,
not killed. A child in Quit's grace is still owned and may finish connecting. A live child that
closes only one leg holds the attempt until its deadline, then is settled. `initiate` takes the
box and drops it once the initiator is keyed, before its first message goes out. It runs the
initiator's steps over the shell's two ends by one deadline and returns the legs only once
`BindAck` verifies. Each leg is the link's `PipeClient` over the session crate's record owners.
A timeout bounds each read or write call as a whole, however many socket transfers it takes, and
the initiator and the wait for `Settings` end by their deadline even when the peer trickles
bytes. The shell's two ends are nonblocking, and a transfer that can't go ahead waits in `poll`
for what's left of the call's deadline, because Darwin restarts a blocking send's timeout on
every wake and ignores `MSG_DONTWAIT` on Unix streams. A read
that times out keeps its partial record and resumes it. A write takes exactly one frame and
writes it whole, because a frame cut off part way can't be resumed. A record that fails to
authenticate, a stream that ends inside a record, or a write that stops part way refuses the
whole pair and shuts down both legs, so a reader blocked on the other leg wakes. After a local
abort or a refusal, reads fail and deliver nothing, not even a frame already looked at, and the
affected readers' buffers are wiped at once; a call that holds a reader then wipes it as it
lets go. A dropped leg wipes its own reader too. The stream ending between frames is an ordinary end. `connect_pair` starts the child,
waiting for its spawn report no longer than the attempt, waits for READY and reads the item, runs `initiate`,
sends both greetings with the zero placeholder and the text metrics, accepts `ShellTuning` as
the pipes do, and then reads the next control frame by the same deadline. That frame must be
`Settings`, which the runtime sends first once it has committed, in both audio modes; anything
else is `Rejected`. So the link reports Connected only on the first authenticated frame after
commit. The frame stays buffered in the control leg, and the link reads it first and in order.

## Who may connect

- The brain creates both pipes with a protected DACL that grants only the user who made them,
  reads the DACL back before listening, and refuses remote clients.
- Each pipe allows two instances: the one in use, and its replacement, created before the used
  one closes so another process can never take the name in between.
- The brain only talks to the `kumochi.exe` beside its own executable, and the shell only to
  the `kumochid.exe` beside its own. Each side checks the other's image path through the pipe.
  Rejection logs name the failed check, not the image path, DACL contents or peer build string.
- The control and data clients must be the same process. Once both hellos pass, the brain
  checks the control client's image again and holds its process handle for the whole connection.
  It registers the shell's pid so the screen walk excludes the shell, and clears it on disconnect.
- On every start the brain writes a fresh random 32-byte **instance capability** to Windows
  Credential Manager. A shell proves it runs as the same user by reading it back. It's never on
  a command line, in a file, or in the environment. Builds without a native credential adapter
  refuse to store or delete the capability; they don't use a fallback backend.

## The handshake

```mermaid
sequenceDiagram
  participant S as Shell
  participant CM as Credential Manager
  participant B as Brain
  S->>B: open control pipe (image path checked both ways)
  S->>CM: read the instance capability
  S->>B: Hello(build id, capability) on control
  B->>B: capability compared in constant time, then build id
  alt capability wrong
    B-->>S: close
  else build id differs
    B-->>S: BuildMismatch, then the brain exits
  else match
    B-->>S: Welcome(incarnation, epoch)
    S->>B: open data pipe, Hello again
    B->>B: validate both legs as one pair
    S->>B: TextMetrics (or explicit None)
    B-->>S: ShellTuning(incarnation, epoch, timings)
  end
```

The capability is checked before anything else, so a client without it learns nothing, not even
whether its build matches. A shell that meets a brain from another build waits for that brain to
exit and starts the one beside itself. A brain built before `QueuedHello` can't decode the queued
greeting and closes without answering. So when a queued greeting goes unanswered, the shell asks
again on a fresh control leg with the Legacy Hello every build reads, and an older brain answers
`BuildMismatch` and exits as usual. Any other answer still counts as a refusal: the shell never
opens a data leg after that probe or starts a Legacy session.

After authenticating both legs as one process, the brain reads that pair's single
`TextMetrics` frame. Both Hello modes use one absolute deadline from the control handshake
through the data Hello, metrics and tuning. A completed frame at or after the deadline
doesn't start the session. The brain rejects a declared payload
over 304 bytes before allocating or reading the body. The optional profile has 99 postcard
`u16` values in 1/1024 em: advances for U+0020–U+007E in order, line height, then the CJK,
remaining BMP and wide-exception maxima. An explicit `None` or a decoded profile with any
out-of-range value selects the complete built-in measure. Missing, malformed, repeated and
late frames are protocol failures. The Hello and mismatch bytes are unchanged; exact-build
checking happens before either peer uses the new frame. No font name or text is sent.

The brain sends `ShellTuning` only after the authenticated startup data is complete, before
Settings and before queued registration. Before publishing Connected, the shell-core link
stores the pair in the session's existing shared allocation, so session clones don't grow.
It rejects missing, invalid or wrong-session tuning, and tears down the connection
on a later duplicate. A reconnect must authenticate its own values. Both eligible raw modifier
makes must be queued strictly after the current connection's readiness and any input-coverage
boundary. A modifier known down at reset needs its own source's break; a first make with no
prior evidence may be a repeat of an already-held key. The exact-chord read validates the
recovered pair but supplies neither a make nor evidence of release. Closing
or locally aborting the pair revokes native hold eligibility
without waiting for the outbox. This doesn't block local Quit or cancellation.

### Who owns the greeting

The brain's transport acquires each leg and reads its greeting. The shared greeting flow
checks authorization and build, reserves the issue session, and sends Welcome before it asks
for the data leg. It checks the data greeting and any queued echo before the connection can
be admitted. The caller's one startup deadline covers every step. The pipe caller then sends
`ShellTuning` by that deadline and installs the reserved session only after that send.

On Windows, the pipe adapter still checks the client image before reading each Hello.
The data accept, Hello, pairing and metrics keep their existing order. No transport on
macOS is wired through this flow yet.

## After the handshake

Each pipe has its own reader and writer, all polled together in one task with the core loop
(`crates/brain/src/runtime/`). A reader never waits behind a write, so `Stop` reaches the
coordinator even while the data writer is blocked on a shell that stopped reading.

```mermaid
flowchart LR
  CR[control reader] --> L[core loop]
  DR[data reader] --> L
  SYS[store thread, engine, timers] --> L
  L --> CQ[control queue, 256 frames] --> CW[control writer]
  L --> DQ[data queue] --> DW[data writer]
  DR -. Credit .-> DQ
```

| Pipe | Carries | Bound | When it's full |
|---|---|---|---|
| Control | `RunState`, `Ping`, `Settings`, `Error`, `Scenes`, `ThreadDeleted`, `TurnRefused`, `ThreadsChanged`, `Focus` | 256 queued frames [guess] | The connection ends, a deliberate overload policy; store, engine and timer effects still apply |
| Data | `AssistantText`, `Work`, `StepCommit`, `RunEnd`, `ThreadList`, `TaskPage`, `Page`, `PageFailed`, `SceneSnapshot`, `ScenesRemoved` | 512 KiB queued pauses the engine and new turns [guess]; credit limits bytes in flight to 512 KiB [guess] | Frames wait; 2 s with bytes waiting and no write finishing, on credit or on a shell that stopped reading, ends the run as `view_stalled` |

| Page message | Direction | Fields |
|---|---|---|
| `PageRequest` | Shell to brain, data | `request`, `PageOf::Threads { search, after }`, `PageOf::Events { thread, before }`, `PageOf::EventsAfter { thread, after }` or `PageOf::Tasks { search, seek }` |
| `ThreadList` | Brain to shell, data | `request`, thread rows (`id`, `title`, `updated_ms`, `kind`, optional `choice`, optional `task`, `last_line`, optional `app`), `next` |
| `TaskPage` | Brain to shell, data | `request` and a `TaskResult`: `Window` (task rows as in `ThreadList`, `previous` and `next` as `TaskEdge`s, `TaskTotals` with `needs_you`, `done`, `earlier`, `sleeping`, `working`, `as_of_ms`), `Changed` or `Narrow` |
| `Page` | Brain to shell, data | `request`, `thread`, events (`id`, `created_ms`, optional `run`, `kind`, `text`, `cut`, `written`), `next` |
| `PageFailed` | Brain to shell, data | `request`; the read failed and the brain logged its kind |

An event request walks from its exclusive id in the requested direction. The reply is
always newest first; `next` is the farthest id actually sent in that direction.
`created_ms` is the stored Unix time for display; ids still order every page. These
frames use the existing exact-build handshake, not mixed-build decoding.
`written` is true only for a turn stored as typed or spoken by the person (`runs.written`): false for
one Kumochi composed, one stored before store version 23 and every other event.

The plain list and search attach the same read-only task fact from the page's store snapshot.
Kumo's chat has no task fact. A task carries its latest saved run ID and outcome, last real
activity and a state derived at read time. None of those fields changes the page's order or
cursor. A stored active run does not establish live Working status; a run failure or
interruption reads as Needs you.
After strictly more than five quiet days, the state is Sleeping without discarding the saved
outcome. A crash recovery timestamp does not count as activity. Reads do not acknowledge
Done; the separate compare-to-latest write is described under [thread ops](#thread-ops).

A task page reads the Tasks list in both directions. `PageOf::Tasks` (tag 3) seeks `First`,
`After` a sent page's `next` edge or `Before` its `previous` one; its reply `TaskPage` (data
tag 29) lists up to 50 tasks in list order, never Kumo's chat, with each edge set only when a
task lies beyond it. The same statement counts every task the list holds into `TaskTotals`, so
the totals and rows come from one snapshot at `as_of_ms`; a search counts only its matching
tasks. `working` names the one admitted working task and the saved state it's counted in, but
only while its run is the task's latest active one in that same snapshot, so a stale
announcement reports nothing. Its saved bucket keeps counting it; a reader that shows it as
Working moves it there. It reads the page again only when `working` names a different run than
its newest announcement, or when a committed change invalidates the list: `None` also means
the list doesn't hold the task, as a search excluding it does, so it never starts a reread.
A search ranks as the threads search does, and its words never
print in `Debug`. When the frame is too big, the rows farthest from the seek go first and that
edge moves in. Both tags are appended, so frames older than them are unchanged; `Window` gained
`working`, which only a matched build reads, since pairs refuse each other otherwise. A search
materializes at most `SEARCH_HITS + 1` ranked hits for the join and grouping. The extra hit
yields `Narrow` (result tag 2, appended after `Changed`) with no rows, edges or totals, so a
broad search never claims a prefix as its whole result. FTS5 can still scan all phrase
matches to compute BM25 weights
([store](store.md#page-reads-and-checkpoints) has the budget's measurements).

```mermaid
sequenceDiagram
  Shell->>Brain: Tasks First
  Brain-->>Shell: Window, edges at revision R
  Shell->>Brain: Tasks After(edge at R)
  alt the list still reads as R
    Brain-->>Shell: Window from the edge
  else a task moved, appeared, went or rescored
    Brain-->>Shell: Changed
    Shell->>Brain: Tasks First
  end
```

An edge names the result it came from: `revision` is a digest of every listed task's id and
order key (its `updated_ms`, or its rank in a search), summed as one hash per task in the same
statement. A seek whose list no longer has that digest answers `Changed` instead of a page, so
a task that crossed the edge between reads is never skipped, repeated or mistaken for the end.
Facts that don't move a task, such as its saved state, leave the revision as it was.
With no list index, the read scans every live task with two index lookups each and sorts for
the page: about 18 ms at 10,000 tasks and 86 ms at 50,000 on an M-series Mac, and 14 ms for
the first page and 24 ms deep at 10,000, 64 ms and 103 ms at 50,000, on the reference machine. A `(updated_ms, id)` index (OSC-1586's follow-up) would make the rows a
seek, but the totals and the revision still count every task, so they stay linear until they
come from kept counts.

A page read runs under its 2 s lease less `PAGE_ANSWER` (500 ms [guess]): its wait behind
earlier store work and its SQL stop there and answer `PageFailed`, which the lease still lets
the writer send. A page that is answered but not written by the lease's end, as when the shell
stops reading, still ends the connection. The shell then reconnects: the page it waited for
goes with the old connection, its read slot is freed, and Browse reads its first page again
(`Threads::disconnected`, then `connected`).

- **Credit.** The brain may send 512 KiB of data frames, headers included, before the shell
  grants more with `Credit`. That holds the largest frame the pipe allows, so no frame is too
  big to send, and several 64 KiB text frames. Grants never raise the credit past the window.
- **Stop drops the stopped run's unsent data**, and so does a new turn that replaces a run, so
  the replacement's first frame isn't stuck behind text nobody will show. Only a `Stop` or turn
  the coordinator accepts drops anything, and the run's `RunEnd` is queued after the drop, so it
  still arrives, as long as the shell keeps reading data.
- **Watchdog.** Only while a run is active, the brain sends `Ping` every 500 ms and ends the
  connection if one goes unanswered for 2 s (checked on the next tick, so 2 to 2.5 s). Outside
  runs there are no timers, and a run's deadline goes when the run does.
- **The tap** records control frames only; data frames carry what the user typed and the
  answer, so they're never written to it. Even on control it keeps only each frame's op and
  length unless the op is on its content-free list (see Debugging) or omits length as well
  (Anthropic staging).
- **Settings** go to the shell once per connection before `Scenes`, once for every
  `Settings` change the shell sends, in order, applied or refused (`answer: true`), and when a
  change an earlier connection sent is saved (`answer: false`). See
  [settings.md](settings.md).
  `SettingsOp::SetShortcut` is appended as tag 17 and uses the same reply. Decode checks a
  present chord's sided modifier mask and optional function key before the brain can stage it.
  `SettingsView` appends the stored value's Default, Custom or Invalid status. Existing op and
  greeting tags are unchanged; the positional settings view is for matched builds only, as
  enforced by the existing exact-build handshake. The shortcut status does not drive input yet.
  `SettingsOp::SetLook` and `SetBackdrop` append tags 18 and 19, and the confirmed
  `SettingsView.appearance` follows the shortcut in both settings snapshots. Neither carries
  platform capability. These settings messages are redacted to names and lengths in the tap;
  neither the recorded payload format nor the mixed-build control bootstrap changes.
  `SettingsOp::SetKumoRate` appends tag 20 and its value follows Look and Backdrop in the
  same snapshot. It is independent of the GPUI shell's numeric `MaxFrameRate`.
  `SettingsOp::SetMicrophone` appends tag 21. Its optional, bounded endpoint ID follows
  Appearance in both settings snapshots and never enters the tap payload or diagnostics.
  `SettingsOp::SetWarnOnWorkingQuit` appends tag 22. The confirmed preference follows the saved
  microphone choice in `SettingsView`, before the existing `Settings.answer` bit in that envelope.
  `SettingsOp::SetHelpInstructions` appends tag 23, and `SettingsView.help_instructions` follows
  the working-quit warning in both settings snapshots. An older brain ends the connection on the
  unknown tag instead of reading it as another setting, and the existing build check refuses a
  mixed pair first. The settings exchanges still carry only name and length in a recording.
  `SettingsOp::SetLocalServer` appends tag 24 and `CheckLocalServer` tag 25, and
  `ControlToShell::LocalServer` (50) answers with the saved server and where its check stands
  ([engines](engines.md#the-local-servers-check)). The saved `pictures` is consent; the `Ready`
  bit now means confirmed support alone. Neither the shape nor the content-free tap changes.
  `SettingsOp::ListLocalModels` appends tag 26, and `ControlToShell::LocalModels` (52) answers the last
  one with what the server at its address lists, or why that wasn't read.
  `SettingsOp::SetSpokenLanguage` appends tag 27, and `SettingsView.spoken_language` follows the help
  instructions. `VoiceView.multilingual` follows the two parts it had, and is empty where the brain
  can't offer that voice. `VoiceView.gpu` follows it, with that voice's state, whether this computer can run it
  and whether it has files to remove; it is empty where neither holds. Recordings
  keep `VoiceView`'s payload, so their format is now `KTAP` version 5, and `pipe-dump` refuses an
  older file at its header. A failed GPU voice install can carry `VoiceRuntimeMissing`
  (error key 92, appended after `ScreenMirrored`) in `VoiceView.gpu.state`. No existing tag,
  payload shape or control greeting changes. KTAP stays at 5: earlier frames still decode,
  and an older `pipe-dump` marks a frame with the new key undecodable and continues.
  `SettingsOp::SetDockWidth` appends tag 28 and its value follows Kumo's frame rate in
  `SettingsView.appearance`. The tap records no settings payload, so the recording's version stays.
  `OnboardingStep` keeps tags 0–3 for the original pages and appends Ready, Language and
  Greeting at 4–6, then Voice at 7. Progress order is separate from tag order. The existing build check
  still refuses mismatched shells and brains, and the tap records no settings payload.
  `DockPosition` keeps tags 0–8 for the named positions and appends tag 9 for `Along`, carrying
  an edge and an integer from 0 through 1000. A value past 1000 fails the frame's decode, which
  closes the control link without a settings reply. This affects neither the control bootstrap nor
  any tap payload.
- **Voice preview** appends `ControlToBrain::VoicePreview` (43) and its state
  `ControlToShell::VoicePreview` (45). Play and Stop share a request number on the current
  connection. The shell sends no text; the brain only accepts Play for Ready spoken replies and
  a registered idle output. The transient ID then uses the same queued speech, `RunEnd`, and
  quiet receipts, without a `RunState`, thread, or provider request.
- **Link previews** append `ControlToBrain::LinkPreview` (46), its cancel
  `ControlToBrain::CancelLinkPreview` (47), and the answer `ControlToShell::LinkPreview` (48).
  The shell sends one only when the user clicks "Load preview" on a link, numbered per
  connection, and the brain answers once on that connection with the page's Open Graph title
  and description and the host (with a non-default port) it was finally read from after any
  redirects, or a closed failure. It sends no answer when the shell cancels the request
  first or the connection ends, and answers `Refused` when the erase fence refuses the work.
  A cancel aborts the fetch if it still runs; the shell has already dropped what it would show.
  The URL and the page's text are the user's content: the tap records only the op and length,
  and neither is logged. The brain requests only public http(s) addresses, checked after DNS
  resolution and again on every redirect, follows at most 5 redirects, and reads at most
  256 KiB, keeping the prefix of a larger page.
  **Old readers.** Both new messages are appended after every existing tag, so no existing tag
  moves. An older build decoding one hits an unknown variant index, which postcard refuses: the
  frame fails to decode and that side's reader stops, ending the connection. Mixed builds are
  refused by the build-id handshake first, and data traffic between builds isn't promised
  ([CONTRIBUTING](../../CONTRIBUTING.md)).
- **Errors** the user should see travel as `Error(UserError)`: a closed `ErrorKey` into the
  shell's Fluent catalog, at most 4 typed arguments (`Seconds`, `Count`; never text) and at most
  3 actions. Both limits are checked when one is built and when it's decoded, so a frame over
  them breaks the connection like any malformed frame. The settings model retains the brain
  error and its setting attribution; Presence caches its localized presentation for the typing
  panel and tasks panel, with a short **Check settings** dock label for settings keys and
  **Needs attention** for any other brain error.
  It clears when a turn is successfully sent or a successful answer settles a retry of the
  setting kind that produced it. An unsolicited view, reconnect, or another setting's success
  cannot clear it. Only `SettingsRefused` and `ConfigUnreadable` are attributed to the settings
  FIFO's unanswered head operation. Other keys remain general brain errors and never fail a
  pending settings save.
  A failed submit leaves that error intact. Local submission refusals are separate, shown only
  in the typing panel in preference to the retained brain error. Reconnecting or accepting a
  `SettingsView` clears the local refusal; a successful submit clears both. A new key goes at
  the end of `ErrorKey` (provider refusal keys occupy 75–89 after `LocalOllamaOld` at 74; an
  older `pipe-dump` prints a recorded control frame that carries it as undecodable and goes on), and
  also in its feature's group in the catalog list,
  `error_id` in `shell-core`'s `strings.rs` (or `Text::id` for shell-only text), and
  `locales/en/shell.ftl`.
  Non-wire text entries go in their feature's section, never at the file's tail:
  keep `Text`, its catalog list and ID mapping in `crates/shell-core/src/strings.rs`,
  `ErrorKey`'s catalog list and mapping, and `locales/en/shell.ftl` grouped together.
  The [shell selects its catalog](shell-nsh.md#the-app) locally. Language choice
  changes neither the error keys and arguments nor the session greeting.
  Catalog array lengths are derived from their lists. Wire enums, including `ErrorKey`,
  remain append-only because postcard tags are positional; concurrent error-key additions
  can still conflict at that enum's tail and are reconciled per batch.
  When two PRs in one batch add text to the same feature, insert one PR's additions at the
  head of that section rather than putting both at its tail.
- **Admission.** The core loop never awaits a pipe, the store or an engine, and it always takes
  control frames and store replies, so `Stop` is never queued behind data. The data reader never
  waits on the core either, so credit is always read. While the data queue holds 512 KiB,
  frames and their bookkeeping counted, engine events wait in a 16-event channel and the engine
  waits on it, and new turns wait too. While 16 ended runs wait on the store, new turns wait
  until it catches up [guess]. Memory stays bounded however slow the store or the shell is: the
  cap is checked before each event and each turn, and only a turn adds a run and so a `RunEnd`,
  so the queue can reach the cap plus one event, the text held behind a step, and one small
  `RunEnd` per run still ending. Drawing frames held for a pending thread delete have their
  own 64-slot bound; a run's owed end attaches to its last held run-bearing frame without
  taking another slot, and can outlive its stored outcome. Replaying or discarding that
  payload settles the end; revocation preserves it and connection loss retires old-session
  debt before a new connection can receive delete replies, even before recovery description.
  That bound excludes typed turns not yet taken: up to 64
  `TextSubmit`s of up to 256 KiB each wait ahead of the core, and one more ends the connection
  as broken. Separately, at most four page requests may remain unanswered [guess], counting
  replies waiting on credit or a blocked write; a fifth breaks the connection. Pages are at most
  50 rows and 32 KiB per encoded frame [guess]. Browse and chat share four identified admissions;
  only a complete terminal write releases one. Their frames use at most 128 KiB plus bounded
  queue metadata, so pages alone cannot
  stop turn admission. See [panels](panels.md) for continuations, repair, and stale replies.
- shortcut: the control queue reserves no slots for urgent frames and doesn't coalesce
  `RunState`, so a burst can fill it and end the connection even with a slow but healthy shell;
  both come with the first urgent brain-to-shell message.

### Turn work

`DataToShell::Work` carries a repair note fragment, a typed call start, or a typed call end.
The call number counts starts within the run, not provider IDs. The frame has no tool arguments,
results, or error text. Note fragments use the same UTF-8 byte limit as reply deltas and are never
reply or speech. The next non-note frame for the run ends the note.

Work waits first behind the drawing write's attempt-keyed queue, then behind any pending
step acknowledgement, like reply text. Adjacent note fragments share a waiting queue entry.
Claude Code's MCP calls and stdout text have no shared upstream order; the brain keeps the order
it observed. The pipe accounts for work bytes normally; GPUI credits work and drops it.
History pages add `Note` and `ToolCall` kinds. The changes append tags, do not change the
control bootstrap, and add nothing to the pipe tap's recorded payloads.

A committed model choice is a history page's `ModelChanged { choice }` (tag 13), with `None` for a
task that went back to the default. Carrying a `ModelChoice` makes `PageEventKind` no longer
`Copy`. The tag is appended, the control bootstrap is unchanged, and pages aren't a recorded tap
payload. A brain older than this reads a stored `model_changed` row as an unknown kind and fails
that page (OSC-1541 makes later kinds skippable).

Kumo's note that its turn stopped a working task is a history page's
`TaskStopped { thread, run }` (tag 14): the task and the run the turn replaced, by id, with no
title or text. It follows the user's turn in Kumo's chat and has no run of its own. The tag is
appended, the control bootstrap is unchanged, and pages aren't a recorded tap payload. A shell
older than the tag fails to decode a page holding it rather than guessing its fields; the shell and
brain ship together, so only a mismatched pair can meet one. A brain with OSC-1541's page-kind
filter skips a stored `task_stopped` row, as it skips any kind a newer brain wrote; a brain older
than that filter fails the page, as with `model_changed` above. NativeShell draws it as Kumo's line
([shell-nsh.md](shell-nsh.md)).

`TurnsLeftOut` (tag 15) is the line before a turn whose model isn't sent the ones just before it,
which were for a model on this computer ([store.md](store.md#who-a-run-is-for)). It carries nothing.
`OlderLeftOut` (tag 17) says older turns no longer fit the request and no summary covers them.
Both tags are appended like the two above, and NativeShell draws each as a centred caption.

`FellBack { why, from, model, without_screen }` (tag 18) is the line between a turn its cloud model couldn't take and
the answer a model on this computer gave it ([runs.md](runs.md#falling-back)). `why` is a
`FallbackReason`, `from` the connection that was to answer and `model` the local model's display name.
`without_screen` says a spoken message went on without its screenshot, which the cloud model may or may
not have had. It is false for a turn that never had one, whose `HeldTurn` already says why.
A failed turn that fell back reads as `FailedLocal`. NativeShell draws the line under its turn
([shell-nsh.md](shell-nsh.md#chat)); the GPUI shell reads it and shows nothing.

### Reply speech hints

On queued output, `ReplySpeech { run, spoken: true }` precedes the first text of a spoken
reply. While pacing is open, `ReplySegment { run, segment, text_end }` precedes its
`SegmentQueued` on the same credited FIFO, after the text it covers. For a drawing's sentence,
the hint also follows the `SceneStepCommit`. `text_end` is an exclusive byte offset in the
delivered `AssistantText`, including paragraph breaks and text released after a drawing.

If a committed drawing line is added to the reply without a speech segment, the brain sends
`ReplyUnsegmented { run, text_start, text_end }` immediately after the line's `AssistantText`,
before releasing held output. The offsets enclose the delivered line, including its leading
paragraph break. This is run-owned credited data, not a scene or audio frame. NativeShell accepts
it only in order for the same paced run, after the last announced segment and silent line, with
the end equal to the bytes received so far. The next segment end must be past it. The shell checks
UTF-8 boundaries within the retained prefix and opens pacing on a malformed hint or more than
64 lines. The appended variant carries no text; the tap stores no payload. Older data readers
cannot decode the new variant, so the unchanged bootstrap still requires a matched pair.

### A fully written answer

`ReplyWritten { run }` says that only a run's speech is left: no `AssistantText` and no drawing step
follows it. The brain sends it at most once, as the run starts to
[drain](runs.md#draining-a-spoken-run), on the data pipe behind everything the run wrote. The shell
keeps it with the live run (`Runs`), which decides at once what Esc or a hold stops: `quiet_run`
returns `StopSpeech { run }` (control tag 53) without fencing the run, so the drawing goes on, where a
run still being written is fenced and gets `Stop`. Once its voice is stopped here, the run counts as
moving only while its drawing has work left: the next Esc then fences it, and otherwise goes on to
clear the drawing or close the panel, whether or not `RunEnd` has come. The Stop button for the
box's own turn and a question typed over the speech always fence. The live run goes with its
connection, and the brain ends the run then, so a reconnect has nothing to learn again. The variant
is appended, carries no text and stores no payload in the tap.

`ReplySpeech { spoken: false, .. }` ends hints when synthesis stops, the segment cap is reached,
speech is revoked, or a range cannot be placed in the delivered text. A terminal can purge pending
run data, including the off hint; a pacing consumer must handle Stop or revoke without waiting
for it. Audio ingress does not read these display hints. The GPUI shell credits and ignores them.
NativeShell drops pacing for that run if a segment is out of order or its end is past the text
received. The original speech hints remain tags 26 and 27; audio tags are unchanged.

### Reply expression

`ReplyMood { run, mood }` appends data tag 28. The four wire values are Neutral, Happy,
Sad and Excited; no frame means Neutral. An expressive reply sends one run-owned hint.
A withdrawal can send Neutral before a replacement hint on the same FIFO. The frame carries
no message text, is credited like reply data, and affects neither speech nor reply success.
The pipe tap records only the operation and length. See [Reply mood](reply-mood.md).

### Words for the model on this computer

`DataToBrain::LocalText { turn, thread, working, sent_on, text }` appends data-to-brain tag 17. It is a
typed turn written for the local model: a `TextSubmit` with no screen or, with `working`, a
`ReplaceTask`, and it's counted, queued and answered as they are. A switch to a cloud model on the
control pipe can reach the brain first. `sent_on` names the one cloud model the user, told whose the
words were, sent them on to. If any other cloud model would answer when the brain stores the turn,
it fails with the appended `ErrorKey::LocalUnsent` (tag 71), stores nothing, makes no thread and
sends nothing, and the shell gives the words back.

Words sent on with a picture stay a `TextSubmit`, and its choice names that model:
`ScreenChoice::AttachedSentOn(ScreenRecipient)` (choice tag 4) is `Attached` with such words, sent on to
the image's own model, and `ScreenSentOn(Box<TypedRelease>, ScreenRecipient)` (tag 5) is `Screen` with
them. Each is admitted as its plain form is, and its turn is stored for that model alone, or refused
with `LocalUnsent` if another would answer.

`DataToBrain::RepeatSentOn { turn, thread, event, how, working, sent_on }` appends tag 18: a `Repeat` of
such words, sent on to the model `sent_on` names. The page marks the message that needs it with the
appended `PageEventKind::FailedLocal { failure }` (tag 16): a failed turn that isn't the cloud's, one that fell back included, with its
recorded failure. A plain `Repeat` of one that a cloud model would answer, or a `RepeatSentOn` that
another model would, is refused with `LocalUnsent` and changes nothing. Hello
requires the same build on both sides, so no older peer meets either.

### The app a task is linked to

`DataToBrain::TaskApp { turn, app }` appends data-to-brain tag 19. It names the app that turn `turn`'s
new task was started from. `AppName` is 1 to 64 characters on one line, one of them a letter or digit
that draws, with no control, direction or invisible character from its list. The joiners U+200C and
U+200D are allowed. It's checked on both sides, and its `Debug` prints only a length.

- The brain keeps the name for the next typed turn on that pair and stores it only when that turn is
  `turn` and starts a task ([store](store.md#the-app-a-task-is-linked-to)). The next typed turn or the
  pair's end drops it, so a refused turn's name waits in memory until then and links nothing.
- The shell writes it directly before the turn's submit frame, after any upload, in one step. An
  upload can be cancelled and its turn's number used again, so a name sent before the upload could
  reach a later turn that has no link. `Outgoing` holds a message and its app, and `send_data` and
  `send_attached` queue them as one item. If only the name is written, the pair ends.
- A second name before that turn replaces the first. It's never answered, and takes no place in the
  turn queue.
- It permits nothing: no capture, control or microphone.

`ControlToBrain::HoldApp { gesture, app }` appends control tag 52 and does the same for a hold's words.
The shell sends it as the keys come up, before that hold's `KeyUp`, and a name that can't be queued fails
the hold. The brain keeps it with the pending hold only: another gesture's name is dropped, a second one
replaces the first, and a hold that ends takes it along. It can come while the brain still reads the
hold's thread. A hold for an open task never uses it.

Kumochi's shell sends both for a linked New draft ([custody](custody.md#a-new-tasks-link)).
Only a double tap while Kumo sits on an app links one, and he can't be dropped on one while
`PULL_ENABLED` is off.

### Repeating a message

`DataToBrain::Repeat { turn, thread, event, how, working }` appends data-to-brain tag 12. It
sends a stored message again as a new turn ([runs](runs.md#repeating-a-message)). It carries
ids only: the brain reads the words from the store, and no screenshot goes. It's counted and
answered like `TextSubmit`, with one run state or one `TurnRefused`, in the same FIFO of turns.
`working` is the task the shell says is working. While another run is live, the brain admits the
repeat behind it and stops that run only when the store accepts the repeat; a refused repeat
stops nothing. The shell asks before a repeat that would stop a working task and sends that
task as `working` once the question is confirmed; an unconfirmed repeat stops nothing. A queued (audio-registration) pair
admits it as it admits `TextSubmit`: after its registration, through the same turn queue.
`RepeatHow` is `TryAgain` (0) or `AskAgain` (1). A turn the store
can't repeat is answered with the appended `ErrorKey::NotRepeatable` (tag 59).

History pages append `PageEventKind::Repeated { how, failure, screen }` (tag 12) for a failed
user turn that a later turn repeated. It carries the failure and screen the turn was stored
with, as `ConnectionFailed` and `FailedHeldTurn` do, so the original keeps its delivery line.
The new turn is an ordinary user event.

**Old readers.** All three are appended, so no existing tag moves. An older build decoding one
of them hits an unknown variant index, which postcard refuses. The frame fails to decode and that
side's data reader stops, which ends the connection (the brain's `data pipe failed`, the shell's
`link/reader.rs`). Nothing reads it as a neighbouring kind. Mixed builds don't get that
far anyway, because the handshake refuses a different build id first, and data traffic between
builds isn't promised ([CONTRIBUTING](../../CONTRIBUTING.md)). The pipe tap names `Repeat` but
records no fields, and it never records pages, so these messages add nothing to a recording.

`DeliveryProof::Unproven` (tag 3) is appended for a saved failure whose cause is known but whose
delivery nothing proves: any usage limit nothing ties to delivery, such as one refused before the
upload finished, one inside the stream before any answer text, or one read after the upload of a
request other than the turn's first ([runs](runs.md#availability)). History pages carry it in
`ConnectionFailed`. **Old readers:** no existing tag moves. An older build decoding it hits an
unknown variant index, which postcard refuses, so the page frame fails to decode and that side's
data reader ends the connection, as for the tags above; the handshake refuses a different build
first. The pipe tap never records pages, so no recording format changes. The store's
`runs.reason` gains the value `unproven` ([store](store.md)).

`HistoryFailureCause::ChatGptUnreachable` (tag 16) and `AnthropicUnreachable` (17) are appended the
same way, for a turn never sent because its provider couldn't be reached, and older readers fail on
them as above. The store's `runs.reason` gains `chatgpt_unreachable` and `anthropic_unreachable`.

Provider refusals append history causes 18–35 and fallback reasons 9–11. Append a new
history cause and give it a stable name in the store codec. An unknown saved name reads as
`Refused` with the recorded delivery. Insert a new fallback reason immediately before
`Unknown`: this last `serde(other)` variant reads unfamiliar stored JSON names, so its wire
number isn't reserved. Only matching builds exchange pages. Pages aren't recorded; no
bootstrap or recording version change.

## Thread ops

The ordered store writer publishes one standing task mark, with Needs you ahead of
Done. A separate optional field identifies a completion that just committed on this
pair; reconnect restores the standing mark without replaying that completion. Titles
stay out of diagnostics and pipe recordings. These are presentation inputs, not
instructions to open a view.

The same writer sends `TaskCounts` for the Tasks tab: live tasks awake and needing you, and
live tasks asleep. It sends them when a watch starts, after a write changes them, and when the
next awake task falls asleep, never twice in a row unchanged. Kumo's chat and hidden tasks
don't count. The pipe tap records the counts, which carry no content.

A consumer may acknowledge a Done run on explicit open, never on a list read or
automatic focus. Only the store clears the standing mark: a stale acknowledgement
cannot clear a newer run. Working comes from a live run announcement, not an Active
database row or a pending shell turn.

| Message | Pipe | Fields |
|---|---|---|
| `ThreadOp::AcknowledgeDone` | Control, shell to brain | The displayed `thread` and exact Done `run`; a committed change invalidates the list. |
| `TaskAttention` | Control, brain to shell | Optional standing `task` and newly `completed` task. Both use bounded titles. |
| `TaskCounts` | Control, brain to shell | `needs_you` and `sleeping`. Appended as control tag 46; an older shell never receives it, since pairs need matching builds. |
| `ThreadOp::Rename` | Control, shell to brain | `thread`, `title`: a `ThreadTitle`, trimmed, one line, 1–80 characters, checked on decode |
| `ThreadOp::SetModel` | Control, shell to brain | `request`, `thread`, `choice`: a `ModelSlug` (1–64 bytes of `[a-z0-9._-]`) and an `Effort` (`Low` to `Max`, the documented vocabulary), or `None` to clear it so each later run uses the global default |
| `ThreadModelSet` | Control, brain to shell | `request`, `thread`, and `result`: the committed `ChoiceRead` |
| `ReadModel` | Control, shell to brain | `request`, `thread` |
| `ThreadModelRead` | Control, brain to shell | `request`, `thread`, and `result`: the committed `ChoiceRead` |

- Each thread op becomes one store write (see [store](store.md#the-main-thread-titles-and-model-choices)).
  A rename is stored as the user's title. A thread that's hidden or gone changes nothing.
  Every committed title, a rename or a model's (see [engines](engines.md#background-jobs)), sends
  `ThreadsChanged` on the control pipe. It carries nothing, so it's on the tap's content-free
  list, and the shell reads its list again.
  The shell confirms a task's displayed title by an authoritative page reread, not by sending
  the op or taking an older in-flight page. Kumo's name waits for `SettingsView` instead.
- **A chat's model choice is read and written by id.** `ChoiceRead` is `Found { choice, revision }`
  with `SavedChoice` `Inherit`, `Chosen`, `Unavailable` (an unknown effort or a malformed record,
  which runs refuse) or `Kept`, `Missing` for no live thread, or `Failed`. `Kept`, appended last, said a
  task's model could never change again. No build sends it now; the shell still reads it as a choice it
  can't write. Kumo's main chat takes the same read and write as a task, and any chat's may change.
  A write answers what the store committed, never the request echoed, only after the store finishes;
  a read runs on the page reader after every write accepted before it.
  The brain stamps both with the pair's session and drops an answer for an earlier session, so a
  restarted shell reusing request numbers can't receive one. At most `MAX_PENDING_MODEL_READS`
  reads hold slots, cancelled ones included until the reader answers; one more answers `Failed` at
  once. A read of a New chat whose first turn's row is still waiting behind an older run's outcome
  parks until that write is queued. Every read answers `Failed` once at its two-second deadline,
  counted from admission, whether parked or held by a busy reader; a reader's late answer is
  dropped. Losing the shell cancels its reads, and a read that arrives with no shell is ignored. The tap records only the
  operation and length of both answers; `ReadModel` carries no content.

  ```mermaid
  sequenceDiagram
    participant S as Shell (Runs)
    participant C as Coordinator
    participant W as Store writer
    participant R as Page reader
    S->>C: ReadModel(request 1, thread)
    C->>R: ReadModel (stamped after accepted writes)
    R-->>S: ThreadModelRead(1, Found{Inherit, rev 0})
    S->>C: SetModel(request 2, thread, Some(choice) or None)
    C->>W: SetModel (one transaction, revision + 1)
    W-->>S: ThreadModelSet(2, Found{choice, rev 1})
  ```

  The shell's `Runs` keys the answer on the connection, the selection and the thread, so focus, a
  New chat's promotion, Kumo's id arriving, a confirmed delete and a reconnect each forget the answer
  and make a read due on the next `Runs::model_read` call, whether or not a panel is open.
  `EventsChanged` for that chat makes one due too, after any read in flight; the last answer shows
  until then. The brain sends one when a stored turn has just set a task to the local default it
  followed. The shell keeps one read and one write outstanding, matches answers by request, kind and
  thread, and takes a found choice only at a revision at least the newest it saw. It writes only over
  a current found answer; a write that fails, isn't sent or goes unanswered for `MODEL_WRITE_TIME` leaves
  the choice unknown until a read sent after it answers. A failed read is asked again after
  `MODEL_READ_RETRY`, and a read unanswered for `MODEL_READ_TIME` is asked again, its late answer
  dropped. `Runs::model_due` names the next of those instants. NativeShell's pump sends
  `Runs::model_read` on every settle and wakes itself at `model_due`
  ([shell-nsh](shell-nsh.md#the-link-and-the-pump)); nothing writes a choice yet. GPUI forwards both
  answers to `Runs` and sends no read. A hold's screen target follows that answer
  ([screen holds](#screen-holds)).
- **The main thread's name isn't a title.** Generic `Rename` of the main thread is gone: the
  brain refuses it with no write, and logs that it did, never the title. The shell renames Kumo
  with `SettingsOp::SetAssistantName`, under the 24-character name rule. `SettingsView` carries
  `main_thread`, and each `ThreadRow` its `kind`, so the shell knows which row is Kumo's.
- **The plain list pins the main thread.** The first page of `PageOf::Threads` without search
  starts with it and counts it toward the 50 rows; continuations leave it out, and the cursor is
  always a task's, so the main thread never repeats and its own updates never move a cursor. A
  first page keeps the main thread and at least one task whenever a task exists, shortening that
  task's title if it alone overflows the frame. A search ranks the main thread like any other.
- `ThreadOp` isn't on the tap's content-free list, since a rename carries the user's title.
  Titles and model slugs also print only their lengths in `Debug`, including inside rows and ops.
- Typed text and the assistant's answer travel as `Content`, a plain string on the wire whose
  `Debug` prints only its length, so `TextSubmit`, `AssistantText` and the brain's inputs, effects
  and store writes that carry them never print it.

## Account

| Message | Pipe | Fields |
|---|---|---|
| `AccountOp` | Control, shell to brain | `SignIn`, `CancelSignIn`, `SignOut`, `EnablePlan`, `Retry`, `CheckSavedSignIn` or `LoadModels`, with no fields, or `ForgetSavedSignIn` with the `u64` revision its view offered |
| `Account` | Control, brain to shell | an `AccountView`: `SignedOut`, `SigningIn`, `SigningOut` (cleanup progress), `Busy`, `SignedIn` (an optional `AccountEmail`, a `PlanState` and an optional `AccountRecovery`) or `SavedSignInUnavailable` (a `SavedSignInFailure`, whether it's checkable, the optional revision Forget may give up, and whether a check is running or an earlier revocation is unconfirmed) |
| `Models` | Data, brain to shell | the `ConnectionKind` the list belongs to, then at most 200 `ModelInfo`s in catalog order: a `ModelSlug`, a `ModelName` (one line, 1–80 characters) and optional `EffortSet`. A present set is one byte, a nonzero mask using only the five known effort bits. Absent means unknown, not all efforts. A trailing optional list of at most 200 `ModelSlug`s names the models among them that take an image now; absent means unknown. The largest postcard payload is 90,807 bytes before the frame header, under the data frame cap. This wire change requires the existing exact `BUILD_ID` match |

- No token, code or account identifier crosses the pipe. The only identity is the display
  email: one line, 1–254 bytes, checked on decode, and its `Debug` prints only its length.
- `AccountOp` is on the tap's content-free list. `Account` isn't, because it carries the email.
- `Models` goes out after a connection's account view, and again whenever the list changes; an
  empty one means the account no longer has one. Claude Code's is every model while a launch
  would be admitted ([claude-code](claude-code.md#a-question)). Nothing revokes it. The local
  route's is the [saved server's one model](engines.md#the-local-servers-check).
- The image list in `Models` is `Coordinator::image_models`, which asks `picture_model`, the same
  rule every other picture check uses, about each model in the catalog. It never depends on
  whether the user shares their screen. It's absent, unknown, when the answer isn't known for every
  model: the connection isn't ready, its picture fact is unconfirmed (an Anthropic key whose last
  check failed keeps its catalog), or the catalog is empty. A shell reads unknown as unknown,
  never as text-only. When only the image answer changes, the brain sends that connection's last
  catalog again with the new one. The list is advice for the picker: the brain checks the
  signed-in account and its own fact again before a picture goes.
- The view is authoritative: every op is answered by one `Account`, a refused one included, and
  the shell never moves the account on its own. See [accounts](accounts.md).
- The shell retains the current connection's Account view for Settings → Accounts. Views and
  errors are fenced by the reading connection's generation; disconnect clears the account UI.

## Claude connections

| Message | Pipe | Fields |
|---|---|---|
| `Connection` | Control, shell to brain | a `ConnectionOp`: `BeginAnthropicKeyStage { request, len }`, `AnthropicKeyStaged { plan }`, or fieldless `CheckAnthropicKey`, `RemoveAnthropicKey`, `ConnectClaudeCode`, `CancelClaudeSignIn`, `DisconnectClaudeCode`, `FindClaudeCode` |
| `Warm` | Control, shell to brain | the `ThreadId` the user is about to type into |
| `Connections` | Control, brain to shell | a `ConnectionsView`: the key's `KeyView` and Claude Code's `ClaudeCodeView` |
| `AnthropicKeyStage` | Control, brain to shell | the request number and a one-use plan or closed refusal |
| `AnthropicKeyStageDone` | Control, brain to shell | the plan id and committed-adoption outcome; success does not imply the key is still current after a later Remove |

- No key appears in an ordinary control message. Verified entry uses the
  [protected private frame](#private-submission-layout); the old shell stages a pasted key
  in Credential Manager and sends its plan id. No Claude Code token or output crosses the pipe.
- Every reason is a closed enum: a refused key's `KeyRejection`, an `Unsupported` install. A
  launch that didn't start correctly is the one `ClaudeCodeView::Failed`, with no detail. A `ClaudeVersion` is three 16-bit numbers.
- `Warm`, `Connections` and the fieldless connection ops are on the tap's
  content-free list. Staging ops and both paste replies redact their payloads.
- A `ModelChoice` names its `ConnectionKind`; one saved before Claude existed reads as `ChatGpt`.

## Scenes and recovery

A drawing is a **scene**, named by a `SceneId`: the id of the store event that began it. At most
four scenes are visible; [processes](processes.md) has the rule that keeps that set durable. Each
`StepCommit` names its scene and its index in it.

| Message | Pipe | Fields |
|---|---|---|
| `Scenes` | Control, brain to shell, once per connection | up to four `SceneDescriptor`s: `scene`, `revision` (every step committed, never goes back), `committed` (the steps kept after any Stop) |
| `SceneSnapshot` | Data, brain to shell | `scene`, `revision`, `chunk` of whole steps, `last` |
| `ClearDrawing` | Control, shell to brain | the user's clear: `scene_ids`, at most four; five or more end the connection as broken |
| `ClearScenes` | Control, shell to brain | the shell's own clear of exactly `scene_ids`, under the same cap |

- **The connect barrier.** Each connection starts awaiting `Scenes`. The brain serves `Stop`,
  `ClearDrawing`, `ClearScenes` and `Pong` but takes no turn, and sends `Scenes` only once the
  visible set has settled: no earlier connection's run still ending and no clear still being
  written. If it hasn't settled within 2 s [guess], the brain ends the connection as unavailable
  and the shell reconnects; it never sends a partial list.
- **Snapshots.** After `Scenes`, each scene's kept steps go out in chunks of whole steps packed up
  to 32 KiB [guess], one at a time whenever the data queue has room, ahead of engine events. A
  step bigger than the target goes alone. Turns are taken only after `Scenes`, so no live step
  belongs to a scene in recovery. Either clear stops the cleared scenes' chunks that haven't
  started writing, queued ones included. Snapshot frames are data, so the tap never records them.
- **Two clears.** `ClearDrawing` is the user's Esc or Clear, or a Stop during recovery. When the
  brain receives it, it also ends every open draw call that is starting a new scene and hasn't stored
  its first step; one adding to a scene it doesn't name goes on. `ClearScenes` is
  sent when the shell clears scenes on its own: screen marks that go, an app switch, a scene that
  can't be recovered or kept, and a remembered id sent again. It names what goes, so a draw call
  that is only starting goes on, and one drawing into a named scene ends as it does for
  `ClearDrawing`. Everything below holds for both, and a second receipt changes nothing.
- **Clears.** A cleared scene leaves the visible set at once, so no later `Scenes` lists it, and
  counts as cleared once its write commits. A failed write, a clear's or a late Stop's kept
  selection, is retried with the next store operation, at the next connect barrier, and on a
  timer that waits 0.5 s and doubles up to 30 s while the writes keep failing [guess]. The
  timer is armed only while an owed write has none in flight, doubles only when it fires, and
  goes back to 0.5 s when any owed write commits, replacing a longer deadline. So a store that
  recovers lets typing go on without the user doing anything, and one that keeps failing is
  tried rarely, not constantly. An id that isn't visible changes nothing.
- **Owed writes hold back turns.** While eight scenes [guess] have a clear or a kept selection
  owed, new turns wait; Stop, both clears and `Pong` are still served, and nothing owed is
  ever dropped. A scene counts once even when both are owed, as when it's cleared while its
  selection is being written. Eight is a watermark, not a cap: after turns stop, debt can come
  only from scenes that already exist, the four visible ones and one for each admitted run, the
  current one and up to 16 ending. So at most 7 + 4 + 17 scenes are owed, each at most twice.

The shell's [`Drawing`](presence.md#the-drawing) follows each connection's recovery:

```mermaid
stateDiagram-v2
  [*] --> Awaiting: Connected
  Awaiting --> Awaiting: SceneSnapshot held, credit withheld
  Awaiting --> Receiving: Scenes (held chunks applied in order)
  Receiving --> Receiving: SceneSnapshot, credited as it's classified
  Awaiting --> Offline: connection lost
  Receiving --> Offline: connection lost
  Offline --> Awaiting: Connected
```

- **`Scenes` is authoritative.** A shown scene it doesn't name goes at once. A named one stays
  until its snapshot installs and then is replaced, even at the same revision.
- **Install.** A scene's `last` chunk installs it only on the connection that described it, with
  no clear since, the descriptor's revision on every chunk, and exactly `committed` steps. A
  chunk at any other revision spoils its scene's snapshot, so none of it installs. Installed steps show
  as already activated, and installing sends nothing.
- **Esc during recovery.** While awaiting, Esc drops the held chunks, granting their credit, and
  keeps a clear intent through disconnects and Retry: the next complete `Scenes` clears every id
  it names in one `ClearDrawing`. A legacy wait with nothing held or shown has nothing to
  recover yet, so it doesn't count as a drawing: the press goes on down the Esc order. Once `Scenes` has arrived, Esc clears the shown and recovering
  scenes at once and leaves no intent, so a later scene is never cleared by it.
- **Cleared ids.** The shell remembers the newest 64 cleared ids [guess]. One that `Scenes` lists
  again, after a clear the brain never got, is sent again in `ClearScenes` and never shown.
- **Validation.** More than four descriptors, a repeated id, counts outside `committed ≤
  revision ≤ 64`, a label over 256 bytes, or more steps than `committed` end the connection as
  broken input. Counts are checked before a step is kept, and errors name sizes, never labels.

### A stored scene for history

History can show a drawing again after it left the screen. The shell asks for one scene by the
id a history row names, and the brain streams that scene's stored log back on its own frames,
apart from the live scenes and their recovery.

| Message | Pipe | Fields |
|---|---|---|
| `ScenePreviewRequest` | Data, shell to brain (tag 13) | `request`, `thread`, `scene` |
| `ScenePreview` | Data, brain to shell (tag 30) | `request`, `thread`, `part`: `Chunk(ScenePreviewChunk)` or `Refused` |

```mermaid
sequenceDiagram
  participant S as Shell
  participant R as Data reader
  participant Q as Data queue
  participant P as Page reader
  S->>R: ScenePreviewRequest
  R->>Q: admit (page pool, lease); refuse any older preview
  R->>P: read in one snapshot, after the store's earlier ops
  P->>Q: chunks, or a refusal
  loop one chunk queued at a time
    Q->>S: ScenePreview Chunk, against credit
    S->>R: Credit
  end
  Q->>S: last Chunk or Refused, which frees the slot
```

- **What it shows.** Only a settled overlay scene of a live thread: one a durable
  `scene_cleared` ended, with a typed begin at the current layout and a whole log that replays
  under recovery's final budgets, cuts included, and leaves something to show. Each
  `ScenePreviewChunk` carries a `SceneSnapshotChunk` as recovery sends it (header in chunk 0,
  ordinals in order, `last` on the final one), and chunk 0 also carries the scene's
  `SceneDescriptorV1`, so the shell checks the lifetime revision, retained count and log length
  as recovery does, then installs the replayed final still, never the steps a cut discarded. A
  scene still live, another thread's, a legacy marker, an inline or screen scene (a screen's boxes
  were never stored), one cut to nothing, or one whose rows don't read, name an impossible scene
  or don't replay is `Refused`. The read never clears or writes anything.
- **Admission.** The request takes one of the four unanswered-read slots pages use, with the
  same 2 s [guess] lease from admission to its terminal's write; a fifth, or a request id
  already outstanding, ends the connection as broken. One preview is outstanding at a time: a
  newer request ends every older one.
- **Credit.** Each chunk is its own frame under the ordinary data credit. The next is owed once
  the one before is written, and the core queues it after live engine work, only while the queue
  is under the data watermark, so a preview never fills the queue ahead of live drawing, and a
  scene larger than the credit window streams as the shell credits each chunk on receipt.
  A chunk that doesn't fit the actual frame turns the preview into `Refused`.
- **Exactly one terminal.** Each request ends with its `last` chunk or one `Refused`, and its
  slot frees only when that frame is written. A newer request, a main chat Clear once accepted,
  Delete everything once fenced, or a hidden task's delete answer cancels the read, drops the
  chunks not yet written and queues `Refused`, unless the last chunk is already being written.
  A request ended before the core took its input gets its `Refused` when the core takes it, so
  its slot stays held while the input still waits in the four-place admission channel. A shell
  ignores parts of a request it superseded, so a partial preview never installs.
- **Refused while owned.** A thread being deleted or cleared, or any thread while Delete
  everything is fenced, is refused at the request and again when its read finishes. The end of
  the connection drops every admission, cancelling a read still running, and a read finished for
  an older connection is dropped.
- **Privacy.** A preview stays on the data pipe: the tap names the op and never the payload, and
  its carriers print counts only. It never joins the live scenes, model context or speech.
- **Old readers.** Both tags are appended; an older build decoding one fails as for the tags
  above, and the handshake refuses a different build first. No recording format changes.

In the shell, `Threads::ask_drawing` takes the ask only while connected, for a scene a
`NoVisual` event of the open history names, once while its ask stands, and never for a thread
being deleted or cleared; the history's pump sends it with its pages, so a full outbox claims
nothing and a refused send ends the pair as a page's does. Its read slot is typed: only its own
`ScenePreview` parts end it, at the terminal, whichever ask it belongs to, and a page or card
reply carrying its id frees nothing. `threads/preview.rs` assembles the parts with the presenter's
`snapshot::Stored`, which takes the descriptor in chunk 0 only, checks the ordinals, log length,
revision and retained count against it, and refuses a log that keeps no step; any break, a
part for another thread or `Refused` makes the ask unavailable. Switching threads, the thread's
delete or main Clear, the connection's end and Hide or Esc revoke the ask, and the drawing owner
takes the whole log once (`take_drawing`), see [presence.md](presence.md#a-stored-drawing-shown-again).

## Deleting a thread

Clearing Kumo's chat is a separate, main-only operation: `ClearMainChat` (control to brain,
tag 40) carries a connection-local request number and the submit watermark. Unlike task
deletion, the shell never resends a Clear after reconnect: a replay could erase a new chat.
`MainChatCleared` (control to shell, tag 41) identifies the same request and the main thread.
`Busy` and `Failed` leave the old chat intact. `CleanupPending` is the commit: invalidate
old pages and run frames now, without waiting for a clean copy. `Complete` follows on the
requesting connection only after disk cleanup; it does not invalidate the new chat.
`CleanupUnsupported` is for a host without a store swap: the chat's rows are gone, but its old
copies stay on disk until a build that can purge removes them. It closes the request in place of `Complete`, so
nothing waits for a cleanup that can't happen here.
`HistoryCleanupPending` (control to shell, tag 42) reports the store’s physical cleanup
debt, including task deletion, on reconnect and on change. It is never a Clear receipt.
The tap records only the operation name and length for these messages, so old and new recording
readers can skip their fields. Neither bootstrap messages nor existing recorded tags change.

| Message | Pipe | Fields |
|---|---|---|
| `DeleteThread` | Control, shell to brain | `thread`, `after_turns` (the `TextSubmit`s this connection queued before it), `resend` |
| `ThreadDeleted` | Control, brain to shell | `thread`, `outcome` (`NotHidden`, `Hidden` or `Removed`), `last_run` |
| `TurnRefused` | Control, brain to shell | `turn`, the `thread` the refused submit named, and an optional `reason` with no content: the store's when it refused the turn, or the cause of a refusal before a run that the person can act on (absent otherwise; it never says the shell stopped the turn) |
| `TurnKept` | Control, brain to shell | `run`, and whether the store `kept` its turn. Appended as control tag 51. |
| `ScenesRemoved` | Data, brain to shell | the deleted thread's visible scenes |

```mermaid
sequenceDiagram
  participant S as Shell
  participant B as Brain core
  participant ST as Store thread
  S->>S: confirmed: thread marked Deleting, a slot taken
  S->>B: DeleteThread(thread, after_turns, resend=false)
  B->>B: end its current run as interrupted(deleted)
  B->>ST: Delete(thread)
  S->>B: TextSubmit naming the thread
  B-->>S: TurnRefused (no run id)
  ST-->>B: Hidden or Removed, last_run
  B-->>S: ThreadDeleted(outcome, last_run)
  B-->>S: ScenesRemoved, on data
  S->>S: fence runs up to last_run, then drop the rows
```

- **The main thread** is never deleted: a `DeleteThread` naming it is answered `NotHidden` at
  once, before any run is interrupted or any fence is added, with no store operation.
- **Admission.** A delete ends the thread's current run and queues one store operation. One
  for a thread already being deleted only moves its watermark. The brain keeps at most eight
  in flight, twice the shell's four slots [guess], because deletes outlive the connection that
  sent them and a restarted shell can't know about them. A ninth is answered `NotHidden` at once
  with no store operation; the accepted ones stay.
- **Kept turns.** A turn is named before the store has it. `TurnKept { run, kept: true }` says a typed
  turn is stored; `HoldStored` says it of a spoken one. When the write fails, or the store refuses it,
  `kept: false` goes just before that run's `Failed`, whatever its error, typed or spoken, stopped or
  replaced meanwhile or not. A run that had already failed fails again after it. The error can't say
  it: a kept turn whose answer fails may carry the same one, or none. A run ended with no shell to tell
  gets neither. The tap records it.
- **Refused turns.** Until the answer, a turn naming the thread gets `TurnRefused` before it
  gets a run id. After `Hidden` or `Removed`, so does any of the first `after_turns` turns this
  connection reads, since the shell sent them before the delete. A blank turn is refused the
  same way. The shell counts a refusal as one answered turn, and as one cancelled turn and one
  turn sent before the latest selection when it has any. Nothing is stopped, fenced or
  retargeted, and a refusal says nothing about whether a thread is stored.
- **The answer.** `last_run` is the thread's newest run, stored or still ending. The shell
  fences every run up to it, so the thread's frames still queued, or held for a `RunState`, are
  dropped, and their credit is granted once. The thread's scenes leave the visible set, and
  `ScenesRemoved` takes them off the drawing on the data pipe. `NotHidden` changes nothing: the
  panel says the delete failed, and the user can try again. Because the brain sends no
  `EventsChanged` for a thread while it is deleting, the shell treats the answer as one for that
  thread, so an open page of it is read again.
- **Across connections.** The shell keeps each confirmed delete until it's answered, and sends
  it once per connection, after that connection's `Scenes`. A full control queue is retried
  every 250 ms [guess]. A delete that reached an earlier connection goes with `resend: true`,
  through every failed enqueue; a delete the user confirms goes with `false`. A new connection
  drops the old connection's watermarks and fences. An answer the brain gives on a later
  connection than the one that sent the delete covers that connection's resend: the resend is
  consumed with no store operation and no second answer. A resend that arrives before the
  answer moves the watermark to this connection. When the answer arrives, the shell drops a
  resend it hasn't queued yet. A brain that restarted knows nothing of a delete and runs it
  again, and a thread that's already gone answers `Removed` with no `last_run`.
- **Quit.** The connected shutdown owner queues the active gesture's cancellation, held deletes
  in order, then `Quitting`. A failed cancellation aborts the control pipe. Any locally
  aborted control pipe refuses shutdown even if its mailbox has room again. Local queue
  acceptance otherwise doesn't guarantee that the brain read the frames. The brain's quit
  waits for deletes in flight as it does for ending runs. A delete that hid nothing, or a ninth
  refused on that connection, makes the quit incomplete. A delete read with the control pipe's end is still applied.

## Delete everything

`ControlToBrain::EraseProfile { request, remove_models }` asks the brain to erase the whole
profile (`store.md#delete-everything` lists what goes). It's answered on the same connection by
`ControlToShell::ProfileErase { request: Some(request), state }`, and never replayed on a later
connection. Each connection gets one request: a second one on it is answered `Busy`, refused or
not, so a shell retries only after it reconnects.

```mermaid
sequenceDiagram
    participant S as Shell
    participant B as Brain
    participant F as Fresh shell
    participant N as Next brain start
    S->>B: EraseProfile
    alt Busy, Failed, TooOld or SettingsUnreadable
        B->>S: ProfileErase Busy, Failed, TooOld or SettingsUnreadable
        Note over S,B: nothing changes; the shell carries on
    else the marker may exist
        B->>B: fence, store check, marker
        B->>S: ProfileErase Restarting
        S->>S: exits with SHELL_EXIT_RESTART, no Quitting
        B->>B: settle, restart barrier
        B->>F: launch, as its last act
        F->>N: start a brain
        N->>N: profile lock, marker found, first attempt, no log
        N->>F: Welcome, ShellTuning, ProfileErase Complete or Incomplete
        Note over N,F: Complete: the ordinary start goes on
        N->>F: first frame of the first ordinary connection: ProfileErase None Complete
    end
```

The live brain answers `Busy` while work owns the profile (a run, a lease held or failed closed,
a delete, a Clear, the background job), while it would reach a provider (an issue filing, a voice
download) or while a key paste runs, since a paste writes credentials outside the profile lock.
Credential-issuing work (`ChatGPT`'s exchange and refresh, `GitHub`'s device code, poll and
refresh) goes out only with a permit from one gate, taken where the work is queued and held until
what it issued is saved; the erase is `Busy` while any permit is out, and once it fences the gate
none is handed out. It answers `Failed` only when the erase is definitely not recorded: this
platform's credential store can't name every entry, the profile's folders aren't the ones a start
erases (the same check maintenance makes), no vault is open, or the marker's write failed and no
marker is read back. It answers `SettingsUnreadable` when the models are to be kept while the
settings that list them can't be read (checked after the vault, so a v5 profile still hears
`TooOld`; the erase couldn't tell what to keep while that lasts, and a request on the next
connection can remove them instead), so the shell can say what to tick. It answers `TooOld` when
the open vault is v5, whose credentials every copy of the folder shares (`accounts.md`); like the
other refusals before the fence, both record and change nothing. `SettingsUnreadable` (tag 7)
is the last `EraseState` tag, appended after `TooOld` (6); Hello's exact-build check means no
older shell ever reads either. A `Failed` lets the fence go and the shell carries on. `Restarting` follows a marker made
and flushed, or one whose write failed but may still exist; either way the next start decides.

The fence also covers messages not yet started: a hold still decoding, and a spoken or typed
message waiting for a screenshot. None starts a run while the store checks the erase. If it
refuses, new messages can start again and [unsent words](custody.md#a-sent-turns-outcomes)
come back as for any other refused turn.

From the fence on, the brain refuses unapplied every control that reaches a provider or makes
credentials outside the coordinator (account, connection, GitHub and issue ops), live or drained
after the pipe ends, and the owners hold what callbacks would start: `GitHub`'s automatic work
and issuing requests until the erase lets go, `ChatGPT`'s refresh (a bearer still valid goes out
unrenewed) and exchange (a callback ends its attempt), and the next voice download. After a
successful marker write, before `Restarting`, the brain cancels pending browser sign-in, retires
the old account's catalog, and stops the Claude Code lane. A definite marker refusal leaves that
work alone. Local writes go on: the erasing start takes the profile lock before it reads the marker,
and the old brain holds that lock until it exits, so whatever it writes is in the folder that start
empties. A write to the profile folder
that runs off the brain's thread, a settings write or a voice model delete, holds a clone of that
lock until it ends. On Mac, the settings writer also uses the session's held directory to stage
and replace the settings, so a queued write cannot enter a replacement at the old pathname.

Once the marker may exist the brain ends as Quit however the pair ended, even when the answer
couldn't be queued. The erase is local: it starts no provider sign-out or revocation. On Windows,
the detached brain's quit settles like any other. Then the
restart barrier: the shell that asked has exited, every shutdown stage settled, the capability is
deleted, and the pipes and the profile lock are released. Only when all of that is shown within
its wait does `main`, once the runtime is gone, start a fresh shell from the brain's sibling image
with the same budget handoff a relaunch uses, as the brain's last act. Otherwise nothing starts:
the user reopens Kumochi and that start runs the erase.

A shell that ends with `SHELL_EXIT_RESTART` while no erase may be recorded is relaunched at once
by the ordinary serve loop: no crash count, backoff or drawing clear. Exit 0 is still never
relaunched, and any other code keeps the crash policy. The code is read from the admitted shell's
process handle. Before a relaunched shell connects, its watcher reads its code too, and only
`SHELL_EXIT_REFUSED` is set apart (`Session::before_connecting`): a start the shell refused, with
no crash count, clear or relaunch ([runs](runs.md#shell-crash-containment)).

A detached Windows start that finds the marker owed runs the erase's first attempt before it publishes its
capability, since the erase removes the instance capability it finds. A complete first attempt
goes straight on to the ordinary start. Otherwise it publishes and serves a maintenance connection:
the ordinary handshake, then `ProfileErase { request: None, state }` as the erase stands, and
nothing else. It hears the shell's frames and the erase together, so `Quitting` and the pipe's end
are heard while a retry runs. It accepts `EraseProfile` as Try again only on a connection that was
sent the current `Incomplete { remaining }`, once, answered `Erasing` with that request; any other
is answered `Busy`. Its `remove_models` turns an erase that keeps the models into one that removes
them before the retry runs, so settings that can't be read needn't hold the erase owed; false
keeps the recorded choice, and a removal is never turned back. If that change can't be made, the
attempt leaves everything and reports `Models` among what's left, so the shell keeps offering the
checkbox. The brain converts the bit to its `erase::Models` once, where the frame is read; the
shell's `runs::Models` does the same where it builds the frame. The retry's result goes to the
connection that asked with its request, and a shell that reconnects is told the state as it stands, a finished retry's included, with no request.
Each status write is bounded by the handshake timeout. The erase's result decides: on
`Complete` maintenance ends whether or not a shell heard it, its capability is
deleted, and the same pipes serve the ordinary start, which publishes a new one. Nothing is logged
or tapped until then, so an erase writes no new log. A start that can't read the markers refuses to
open anything.

The first ordinary connection after a completed erase in the same process gets
`ProfileErase { request: None, state: Complete { .. } }` as its first control frame, once. The
receipt reports the number `others`; the former `remote_confirmed` bit remains false and ignored
so existing recordings keep their layout. The notice is kept only in memory: a start that exits
before a shell connects loses only that notice. A start that didn't erase never sends it.

The initial marker probe runs under custody before READY, within the overall admission deadline
but before the separate tuning deadline. Ordinary open checks again before opening SQLite.
For a Normal, unscoped Mac start with an owed marker, the committed pair sends `ShellTuning` and an
unasked `Erasing` before starting the blocking sweep or opening the erase vault. The sweep and
marker changes use custody's held folder. Draw and Scoped starts with an owed marker, and an
ordinary open that finds one only on its recheck, still refuse with `BRAIN_EXIT_ERASE_OWED` (80).
The shared maintenance loop reports the first result without a request and answers Try again with
its request. It waits
for an accepted attempt to settle before releasing custody, even if the pair is lost.
The shell queues `Complete` before it ends the connection. The child keeps both legs open
until control closes, bounded by the handshake timeout and parent loss, so its data EOF
or reap cannot discard the receipt first. The next child opens the ordinary profile;
the shell keeps the receipt and doesn't count the handover as a crash. At the new child's READY,
the surviving shell's logger replaces an unlinked log descriptor through its held folder before
the shell reads the instance item ([logging](logging.md)).

## The shell's side

`crates/shell-core/src/link.rs` connects and reads control on the link thread, because pipe reads
block. Once connected, each pipe gets a writer thread and data gets a reader thread. The UI
thread sends on bounded channels and never waits: with no connection or a full channel the send
fails at once, so a typed turn shows it wasn't sent, and `Stop` or `ClearDrawing` is logged as
unsent after its local effect already happened. `DismissDrawing` is a one-shot request: if the
queue refuses it, the shell leaves the connection and the drawing alone and does not retry.

After `EraseProfile` on an ordinary connection, the link takes only `Quitting` there until the
answer to that request is `Busy`, `Failed`, `TooOld` or `SettingsUnreadable`, which change nothing else. It owes the
connection and the request together (`link/erase.rs`), so an answer without a request, or to any
other request, lets nothing go, and it sends no second `EraseProfile` on a connection still
owed one: the brain answers a second request `Busy` whatever became of the first. For every
send that goes through the outbox (control, data, microphone packets, Talk Back), the fence, the
debt and the queue change together under its lock, so none queued after the erase gets past it,
and an erase that couldn't be queued owes nothing. `Stop`, `StopSpeech`, `StopScenes`,
`ClearDrawing`, `ClearScenes`, `DismissDrawing` and `SceneFailed` skip that lock and check the fence only before
they queue. Maintenance's unasked `Erasing` or `Incomplete`, the first frame after `ShellTuning`, is the only thing that makes a
maintenance connection: one later on the connection, or one that answers a request, changes
nothing, and the unasked `Complete` an ordinary connection may get first is only a notice. On a maintenance connection, an `Incomplete` with
its request lets the next Try again go out. `Restarting`, or an ordinary erase ending
unanswered, ends the link without sending `Quitting`. On Windows the shell exits with
`SHELL_EXIT_RESTART` and the brain starts a fresh shell. On the Mac, the shell first reaps
its child and releases its own storage, then asks NativeShell to restart. If the link couldn't
confirm the reap, the shell quits without starting another instance and leaves the erase owed.
For a Mac bundle, NativeShell waits up to its exit limit for the old shell, then uses `open -n`
with the same bundle. It forwards launch arguments after `--args` when present, and adds no
`--args` otherwise.

A plain private file at the Mac's `logs` name leaves first touch holding its checked lock but
without a logger. The pair must authenticate normally and its first frame must be maintenance's
unasked `Erasing`; an ordinary `Settings` cannot pass without the logger. A link or otherwise
unsafe `logs` leaf still refuses before the item read. After maintenance removes the plain
file, a later READY makes and admits `logs` through the same lock and starts logging.

A link that never relaunches (drawing replay or capped launch) ends lost instead, and a
maintenance connection's Try again never restarts the shell. A `Complete` is only a notice.

`Runs` (`runs/erase.rs`) holds the shell's side and gives every view one `EraseStatus`.

- **Consent.** The one confirmation opens only when an ordinary settings snapshot arrives on the current connection (`profile_opened`), never on `Connected`.
- **Try again.** `confirm_erase` sends the confirmation, and `try_again` sends only the retry offered by the current maintenance connection's latest `Incomplete`, under that offer's ID, with the page's models choice. Neither can stand in for the other: a retry pressed for one maintenance connection can't erase an ordinary profile that opened since, and a second press made for an older `Incomplete` spends nothing.
- **Correlation.** An answer counts only for the request the connection owes. While one is owed, an unasked frame changes nothing.
- **Classification.** The link marks each `LinkEvent::ProfileErase` with whether its connection is maintenance's, read after the first frame's fence. Only such an event offers a retry. An ordinary request-bearing `Incomplete`, `Erasing` or `Complete` changes nothing.
- **Losing the connection.** Maintenance outlives a lost connection: the page stays, without its offer or list, until an ordinary snapshot opens the profile.
- **Complete.** A maintenance `Complete` is a handover (`Opening`). `Runs` keeps that receipt
  through the reconnect and shows it only when a fresh ordinary snapshot opens the profile.
  An ordinary connection's unasked `Complete` also supplies a receipt, as when the Windows first
  attempt completed without a maintenance connection. Welcome shows the notice until the user
  leaves its first step.
- **Not sent.** A confirmation that never left, because of local work or a link that refused it, is `NotSent`, not the brain's `Failed`.

`link/reader.rs` reads the data pipe. Audio is handled first: queued ingress takes
`SegmentQueued` and `SpeechPcm`, and on Legacy PCM is wiped and credited at once. One exhaustive
match, `scene_naming`, then picks each remaining frame's event: the seven scene kinds
(`SceneBegin`, `SceneStepCommit`, `SceneSnapshotV1`, `SceneCutApplied`, `SceneEnd`,
`ScenesRemoved`, `ScenesReplaced`) reach the UI as `SceneData`, whose payload is destroyed on the
scene dropper, and the rest as `Data`. Both carry the frame's exact wire size for credit. The
match names every frame kind, so a new one doesn't compile until its event is chosen there.

`link/policy.rs` decides what the shell does with what arrives, and the shell applies it one
event at a time in batch order. It drops events another pair sent, decides what a link state
does first and whether the models come up on that pair or go down, accepts a run's `Focus` only
from the current pair, and decides a scene frame's run disposition and freed membership. The
pair is read again after anything that can end it, such as placing drawings. A stop or scene
stop is sent before anything else; if the queue refuses it on an open pair, the run's queued
playback stops and then the pair ends. Speaker stops are offered in order, ten times 1 ms apart
to a busy owner, and only a stop the brain was told can end its pair when those run out.
A Hold stop uses its own scenes rather than redirecting the stop to another run's drawing.
The settings model classifies the notice and decides if a link error rolls back the dock.

Each connection reaches the UI as `Connected` with a session that carries the shell's own
connection generation, not the brain's incarnation, since the same brain may be reconnected to.
Sends and grants go through that session, and data events carry its generation, so a turn,
page request, `Stop` or grant meant for a connection that has ended does nothing on the next one.

| Channel | Bound | When it's full |
|---|---|---|
| Control out | 64 messages [guess] | The send fails; a targeted dismissal is not retried; a delete is tried again |
| Data out | 64 turns plus 8 for pages and credit | Not reached: the shell refuses a turn first and keeps at most four page requests unanswered |
| Brain to UI | unbounded, one channel in arrival order | The link thread never waits on the UI |

- **Credit** for a data frame is granted once the UI thread has taken it, applied or dropped by
  the fence, so a UI that stops taking frames stops the brain within its window. Grants add up
  in the connection's own counter, without a lock, and the data writer sends them after each
  wake-up, so a grant waits at most for one data write.
- **Data before its run is named.** A frame for a run no `RunState` has named yet is held, and its
  credit withheld, until the state arrives: dropped if Esc cancelled that run's turn, applied
  otherwise. Since withheld credit stops the brain, its credit window bounds what's held.
- **Pages.** Each list has one request in flight. A superseded query or closed thread drops its
  reply when applied, but still earns credit. Page frames are never held for a RunState.
  Both thread models share one checked request-id allocator and four pending target slots.
  Superseding a view retains its slot until its matching terminal; old-session frames cannot
  release current slots. Exhaustion or a failed send ends the actual connection. Brain admission
  rejects active id collisions and retains one cancellation owner and absolute two-second end
  through the reader, held output, credit wait and write. No phase renews the budget. Cancellation
  or expiry is checked before every resumed write poll, with the timer waking stalled writes;
  this cannot interrupt an executing write syscall. It closes the connection if delivery cannot
  finish; a partial frame is never abandoned while continuing the stream. Session teardown cancels
  every remaining admitted read. Correlated `IssueCardsRequest` batches use the same allocator,
  cap and budget. `IssueCardRead` never releases admission; only its matching `IssueCardsDone`
  does. Deleting unsent cards preserves that terminal even when none remain. Old uncorrelated
  `IssueCards` is a protocol error; appended variants preserve all earlier enum indices.
  Displayed issue ids schedule those real card reads through the same four-slot registry.
  Session-fenced ActionState notifications update the one shared version watermark; unknown
  ids only coalesce an owner-page reread. Equal-version state contradictions end the connection.
- **Turns.** The shell keeps at most 63 turns unanswered; a 64th is refused until a new run's
  first `RunState` answers one. The brain's queue holds 64, so the shell never sends the turn
  that would end the connection. It refuses blank turns, which the brain would refuse too, and turns
  too long for a data frame.
- **Broken input.** A malformed frame on either pipe, a repeated `Welcome`, or scenes or
  chunks that break the rules above end the connection, and the link reconnects as after any
  loss. A lost brain fences every run it knew and forgets the unanswered turns. A reconnect to
  a new incarnation lifts that fence: a brain that crashed before storing a turn hands its run
  id out again, and the answer and scenes still shown belong to none of the new brain's runs.
  A non-durable input target returns to Kumo; a stored task target stays. Disconnect clears
  the main id, and submits wait for the new connection's `SettingsView.main_thread`. Opening
  a row only views it: explicit switches and per-turn selection revisions govern targeting,
  as described in [runs](runs.md#the-shells-input-target).

## Hold and screen-choice wire contract

One run owns admission. An ordinary typed turn, part click or unwarned hold cannot
replace a task working in another conversation. `ReplaceTask` counts as a typed turn
on the data pipe. Its confirmation binds the original draft and destination to the
working thread and run; the brain checks that pair again before interrupting anything.
`TaskHoldRecognized` adds the same authority for a warned hold. Its words still have to
pass normal admission after release. The ordinary voice and screen hold frames retain
their byte layouts; neither a greeting nor a recorded payload changes.

Carry on is a new user turn in the selected interrupted task's saved history, using
that task's model choice. It does not rerun a tool call, restore a canceled provider
request or queue a turn behind another task. If another task is working, Carry on
requires the same replacement confirmation as a new message.

The hold variants are appended to the control enums, and `Listening` is appended to `Phase`.
Existing handshake bytes stay unchanged; the build-id check still rejects mixed binaries.
`GestureId(u32)` and `LeaseGeneration(u32)` are shell-owned counters scoped to a connection;
there is no hold sender yet. A display is a `DisplayRef(PhysicalRect)`, with an `[i32; 2]`
physical desktop origin and `[u32; 2]` pixel size. Negative origins support displays left of
or above the primary display. `WindowRef(u64)` is an opaque HWND on Windows or CGWindowID on macOS.

| Direction | Control message | Fields |
| --- | --- | --- |
| Shell to brain | `HoldRecognized` | `gesture`, optional `thread`, `selection`, `pointer`, `lease`, `t_qpc`, optional `notice` |
| Shell to brain | `KeyDown` | `gesture`, `t_qpc`; it only warms speech input, never starts a run |
| Shell to brain | `KeyUp` | `gesture`, `t_qpc`, `chunks`: the `MicPcm` chunks the hold sent |
| Shell to brain | `HoldApp` | `gesture`, `app`: the app its new task is linked to, sent before `KeyUp` ([the app a task is linked to](#the-app-a-task-is-linked-to)) |
| Shell to brain | `GestureCancel` | `gesture` |
| Shell to brain | `FocusHint` | `gesture`, `hint`: `Region(PhysicalRect)` or `Window(WindowRef)` |
| Shell to brain | `ExclusionLapsed` | `lease` |
| Shell to brain | `CancelPictured` | `through`: the highest typed turn stopped before its run was named |
| Shell to brain | `WithdrawAttached` | `turn`: the attached turn taken back before an account change ([attached images](#attached-images)) |
| Shell to brain | `ScreenOfferFor` | optional `ScreenRecipient { connection, slug }`: the model the screen offer speaks for ([screen holds](#screen-holds)) |
| Brain to shell | `ScreenOfferAnswered` | the requested `ScreenHolds`, distinct from the initial state and unsolicited changes |
| Brain to shell | `CaptureDone` | `capture_for`: `Gesture(GestureId)` or `Turn(u32)` |
| Brain to shell | `CaptureFailed` | `capture_for`, `reason`: `ExclusionUnavailable`, `Cancelled`, `Unavailable` or, appended, `NotPermitted` when the system refused the capture |

These controls are staged: the brain ignores hold controls and logs only their operation
names until B2a supplies admission and capture tickets; the shell releases a matching
exclusion lease on a capture result. The tap records only these controls' operation and payload
length, never coordinates or native window references, even when dumping a forged payload.
The largest of these is 52 payload bytes, below the 64 KiB control cap. `t_qpc` is the
shell's performance-counter reading when the key moved, for latency checks only.

Each `TextSubmit` now carries `turn: u32`, counted from one per connection, and
`screen: ScreenChoice`. The shell advances the count only after a successful enqueue and
sends `None` for a message with no picture: a queued pair refuses `Screen` only with the shared
`TYPED_SCREEN` switch off, and refuses `Include` always. A
`Screen` turn's words leave room for the release and the model such words were sent on to, at
their longest encoding (143 bytes, not 64), a refusal before its run is named gives them back,
and Esc follows any `Stop` with `CancelPictured { through }` only when a turn it stops asked for
the screen before its run was named. No shell sends `Include { lease }`. The appended
`Screen(Box<TypedRelease>)` carries a typed send's covered screen: its `lease`, the send's
`t_qpc`, `excluded_qpc`, the `pointer`, its `display` as in `ScreenReleaseVisible`, and the offer `notice` the check was ticked under. Its
`Debug` prints only the lease. The brain refuses `Include` on every pair, and
`Screen` too with `TYPED_SCREEN` off, in order with the plain turns around them: the turn is counted and
answered by `TurnRefused` and then `CaptureFailed { Turn(turn), Cancelled }`, which ends the
shell's lease, and nothing is captured. `CancelPictured { through }`, a content-free control the
tap records in full, says no screen may be captured or sent for a `Screen` turn at or below
`through`; the brain records it per connection. A `Screen` turn is checked first, in a hold release's order: its
words, a lease above the connection's newest (a hold's release counts) that didn't lapse before
the turn came, no stop covering it, the offer it was ticked under and the gate. Then its
thread's choice is read as a hold's is and must be the offered model on its kind's sign-in, then
the stamps. Then the display under its pointer is captured as a hold's is, while no hold's capture
may hold the worker's one frame (and a hold's capture doesn't start while a typed one may);
later turns wait for the read and the capture. The held frame answers the lease with
`CaptureDone { Turn(turn) }`. Its own lease lapsing before the frame, a `CancelPictured`
covering it, showing the screen turned off, or its recipient losing pictures (or Claude Code's
generation moving, for a Claude Code recipient) closes the capture: its frame is retired and its
turn refused once, with `CaptureFailed` only if no frame answered the lease: `NotPermitted`
when the system refused the capture, `Cancelled` otherwise. A lost connection
retires it and owes nothing. A capture the worker refuses because the display changed or is
mirrored, before its frame or after it, refuses its turn with `TurnRefused { reason }`: appended
error keys 90 `ScreenDisplayChanged` and 91 `ScreenMirrored`, whose line the shell shows beside the
words it gives back, and so does one the system didn't permit, with appended error key 93
`ScreenNotPermitted`, unless the person stopped that turn in the shell before the refusal arrived:
the stop wins, so the words come back, with their check when they are the untouched draft again, and nothing is said. Every other refusal of a screen turn before its run carries no reason, and
the shell says only that the screen couldn't be included, again unless the person stopped that turn. At the seal the checks after the read
run again (a stop or lapse,
the offer and gate, the recipient on its read's sign-in), and the picture is handed to the turn,
which is admitted as a typed turn is, then refused unless its thread isn't being deleted and its
read's sign-in still answers with the same recipient. The run starts on the sign-ins the read saw
and carries the picture frozen to that recipient; the store writes its turn only while its thread
keeps the generation the read saw (clearing Kumo's chat moves it), else refuses it with
`ScreenUnavailable`. A `CancelPictured` covering a turn whose run the shell doesn't know yet
stops that run. The picture rides every build of its run, re-checked each time against its frozen
recipient by the same rule as a hold's (D2, run-scoped carriage), so no code beyond that check
was needed for it. One lost before any send could write it fails the run with
`ScreenUnavailable` rather than going without it, and the failed row's Try again repeats the
words with no screenshot. Its developer line says the user chose to include it. The brain
preserves FIFO admission and copies that submit's `turn` into `TurnRefused` or the admitted
run's first `RunState.origin: Some(RunOrigin::Typed { turn })`. Later states have `origin: None`.
`RunOrigin::Hold { gesture }` and `Phase::Listening` are reserved for hold admission. The shell
still settles pending turns in FIFO order; B2a replaces that with keyed correlation.
Slice 7 appended `t_qpc`, `chunks`, `KeyDown`, `MicPcm` and `Transcribing` without renaming these
types or allocating another run.

An ask about a clicked part, `DataToBrain::AskAbout { turn, scene, element }`, is data tag 7. It carries only its turn count, a `SceneId` and a `Handle`, all varints, so at most 19 bytes
with the tag. It counts as a turn like `TextSubmit`, shares its 64-turn bound, and is answered by
`TurnRefused` or the run's first `RunState`, and then a `Focus` (see
[runs](runs.md#asking-about-a-part)). A queued pair admits it once registered, as it admits
`TextSubmit`. The tap records only its operation and length.

### Attached images

A typed turn may carry 1 to 5 images the user attached (OSC-857, OSC-1960), behind the shared
`ATTACH_IMAGES` switch, which is on. The shell uploads them on
the data pipe, in order with the turns, before the `TextSubmit` naming them: `ImageBegin { turn, lens }`
(data tag 14) with every image's length, then `ImageChunk { turn, bytes }` (15), each image's chunks
before the next one's, until all have arrived, or `ImageAbort { turn }` (16) to drop them. The lengths
go first so that an upload cut short or out of time is refused whole: with a begin for each image,
the first could be lost to the deadline and the rest sent. A chunk's bytes are one byte string, decoded in one copy. The submit's appended
`ScreenChoice::Attached(ScreenRecipient)` (choice tag 3) names the model the shell showed the
images going to; its words leave room for that at its longest encoding (87 bytes).

```mermaid
sequenceDiagram
    participant S as Shell
    participant B as Brain
    S->>B: ImageBegin { turn, lens }
    loop each image, until its length
        S->>B: ImageChunk { turn, bytes }
    end
    S->>B: TextSubmit { turn, screen: Attached(recipient) }
    B-->>S: Thinking, or TurnRefused { turn, reason }
```

| Bound | Value | Breaking it |
| --- | --- | --- |
| `lens` | 1 to `MAX_IMAGES` (5) of them, each 1 to `MAX_IMAGE_BYTES` (2 MiB, the picture cap) | ends the connection, with nothing kept |
| a chunk | 1 to `MAX_IMAGE_CHUNK` (192 KiB), within its image's length | ends the connection |
| open uploads | one at a time | a begin while one is open or busy, or a chunk naming another turn, ends the connection |
| held uploads | one turn's, from its submit until its run takes them | a begin meanwhile is busy: its frames are dropped and its submit refused `ImageBusy` |
| time | `IMAGE_UPLOAD_TIME` (10 s) from the reader taking the begin to the submit | the upload is zeroed and a late chunk dropped |
| size | the JPEG header's, nonzero, at most 1568 a side, and at most 1280×720 for Claude Code | the submit is refused `ImageUnreadable` |
| framing | the seal's marker framing: the start marker and the encoder's one JFIF header (version 1.2, 1:1 aspect, no thumbnail); then only table (DQT, DHT) and one baseline frame (SOF0) segments before one scan; in the scan's data no marker but stuffed bytes; then the end marker. No comment, restart interval or marker, second JFIF header, APP1 (Exif, XMP), APP2 (ICC, MPF), APP13 (IPTC) or other segment anywhere. The table, frame and scan segments' contents aren't checked, so this doesn't prove the seal wrote them or that the pixels decode; the worker's re-encode is what leaves no source bytes, and this is a second barrier | the submit is refused `ImageUnreadable` |

The shell queues the images and their submit as one item (`link/attached.rs`), so a full queue refuses
all and gives the images back. A `TextSubmit` naming attached images is refused anywhere else. The
data writer expands the item into its frames with nothing between them: microphone packets and credit
wait for at most one turn's images. An item that fails part way ends the connection, since the brain ends one
that begins another upload over an open one. A chunk's two copies on the way out, the message and its
encoded frame, are each written into one buffer registered as a `DumpExclusion` before any byte of
the image is in it, and wiped before that ends.

An attached turn goes only to the sign-in it was sent for. The brain pins that when it takes the turn
up, and the control pipe can overtake the data pipe, so until the brain names the turn's run or
refuses it the shell remembers the turn. An erase, or any account or connection operation that fences
held input (`changes_hold_route`), first queues `WithdrawAttached { turn }` (control tag 51) in the
same step; if that can't be queued, neither is the change. It isn't a Stop. The brain refuses that one
turn with no reason wherever it is before its run: not yet arrived, arriving, held or reading its
thread. A run that began before the shell heard so goes on with the sign-in it pinned, as does every
other turn. If the change then costs that run its image before any send, it fails with
`ImageUnavailable`, which brings the words back as not sent.

The data reader takes each image frame as it arrives, so frames never wait in the turn queue and
an upload never waits behind a run. It assembles the upload in the pair's one slot, each image in a
dump-excluded buffer of exactly its length, which the core shares: `Empty`, `Open` while arriving, `Ready`
once whole and checked. Any submit, repeat, replacement or question closes an upload still
arriving. Only the attached submit of the upload's own turn, with every image whole, starting and ending as
a JPEG, in the seal's marker framing and with a frame header whose size fits its recipient, makes it
`Ready`; one that fails refuses them all. One walk over an image's segments, in place and with no pixels decoded, both checks the
framing and reads the size, so no second parser can read the segments another way; the turn queue
then carries only the turn and whether its images are held. The core's timer, which a begin wakes, the next frame and
the submit each zero an upload past its deadline. A `CancelPictured` covering the turn zeroes the
slot at once, whether arriving or held, and keeps that turn's later upload from opening; so does
the pair's end, before its grace. A `CancelPictured` the control leg reads during that grace still
stops a run whose picture it covers, as it would with the shell there. `ImageBytes` prints only its length, `ScreenRecipient` neither its
route nor its model, and the attached turn neither its words nor its recipient; the tap records no
shell-to-brain data frame after the greeting. An unregistered queued pair refuses the image frames
as it refuses turns. With `ATTACH_IMAGES` off the brain drops every image frame, and refuses
every attached turn in its place with `TurnRefused` and no reason.

An attached turn is admitted as a typed screen turn is, with the upload in place of a capture.
Its thread is read first, and later turns wait behind the read. The read choice must be exactly
the kind and slug the shell showed, and that model must take images on its route; then its
sign-in is pinned. Only then do the images move, bytes and dump registrations together, from the
slot to the run as the run's picture (`PictureOrigin::Attached`), with their real sizes. From there
it is the typed screen picture's carriage: every build checks the frozen recipient, a send's grant
waits for the store's `granted_image`, Stop ends the run, and a picture that may no longer go
before any send fails the run with `ImageUnavailable` (its turn reads `unsent`), whether its model
stopped taking pictures, the first build found another sign-in, or the store refused its turn.
Once a send may have carried it, the run ends with `ImageStopped` instead, which says the image
may already have reached the model; neither ever names a screenshot. Turning showing
the screen off withdraws desktop captures only, not an attached image. It still ends a Claude Code
run whose send also carried protected drawing context; once that send may have carried the image
too, the run ends with `ImageScreenOff`, which says so. The request carries the
`image-attached` developer line, or `images-attached` for several, never a screenshot's, and no canvas is ever drawn on it. A later
Try again sends the words only.

Each refusal answers its turn in place with `TurnRefused { reason }`, appended error keys 61 to
65 (66 `ImageStopped` and 67 `ImageScreenOff` end a run only): `ImageUnreadable` (no whole upload, not a sealed JPEG, or
out of fit), `ImageBusy`,
`ImageModelChanged` (the read choice isn't the shown kind and slug, or there's none),
`ImageModelCantSee`, and `ImageUnavailable` (the read failed, nothing is signed in for it, or the
run's picture can't go). A turn the user stopped, a blank one, or any while the switch is off has no
reason, whatever else would have refused it. The pin is kind and slug, not the sign-in or the thread the shell showed: the
shell itself binds the image to its displayed recipient, pair and thread, drops it
on a switch or reconnect, and never resends it or sends the words alone in its place.

## Voice wire contract

Voice is appended at the end of each enum, so earlier tags keep their bytes. The bounds live
once, in `crates/protocol/src/message/voice.rs`, and every one is a guess until slice 7's
gate measures it. Audio and transcripts print only their lengths in `Debug`, and the tap
records only their operation and length.

| Direction | Pipe | Message | Fields |
| --- | --- | --- | --- |
| Shell to brain | data | `MicPcm` | `gesture`, `seq`, `rate`, `last`, `samples` (i16) |
| Brain to shell | data | `Transcript` | `run`, `text` |
| Brain to shell | data | `SegmentQueued` | `run`, `segment`, optional `step` (`StepRef { scene, index }`), `start` (`Plain` or `Speech`), `output_generation` |
| Brain to shell | data | `SpeechPcm` | `run`, `segment`, `output_generation`, `seq`, `samples`, `last` |
| Shell to brain | control | `SpeechProgress` | `run`, `segment`, `sample`, `t_qpc` |
| Shell to brain | control | `SegmentPlayed` | `run`, `segment`, `samples` |
| Shell to brain | control | `SpeechStopped` | `run`, optional `cursor` (`Cursor { segment, sample }`) |
| Shell to brain | control | `SpeechRetired` (queued output) | `run`, logical `output`, `segment`, cumulative `retired`, `heard`, `final_segment` |
| Shell to brain | control | `AudioOutput` | `rate`, `generation` |
| Shell to brain | control | `QueuedAudioOutput` | `rate`, `generation`, narration (`Plain` or `Conducted`); selects retirement receipts before a run is admitted |
| Shell to brain | control | `SpeechDecision` | `run`, logical `output`, `segment`, Allow or Discard |
| Brain to shell | control | `SpeechDecisionTaken` | the same run, output and segment, after consumption or terminal |
| Shell to brain | control | `AudioOutputUnavailable` | `generation` |
| Brain to shell | control | `SpeechRevoked` | `run` |

- **Microphone.** A `MicPcm` holds exactly `rate / 50` samples (20 ms) unless `last` is set,
  when it holds 1 to `rate / 50`. `seq` counts from 0 below `MAX_HOLD_CHUNKS` (3,000, 60 s), and
  the hold's `KeyUp` says how many chunks it sent. Rates are 8,000 to 192,000 Hz.
- **Speech.** A `SpeechPcm` holds 1 to `rate / 10` samples (100 ms) at the rate of the output
  generation it names; PCM for an older generation is dropped. Every queued segment ends with
  exactly one chunk whose `last` carries its total samples, at most `MAX_SEGMENT_SECONDS` (30 s)
  of them. That chunk may be empty, so audio goes out as it's made, and a segment that made no
  audio or was cut still ends. The announcement is run-owned, like PCM; a scene clear can
  remove its scene-owned commit from the shared FIFO without removing the announcement. The
  stored start class is therefore independent of whether the shell receives that commit.
- **Legacy wire compatibility.** The brain still accepts the legacy output controls below;
  the stock shell never sends them.
- **Withdrawal.** `AudioOutputUnavailable` (a fault, or talk-back turned off) withdraws the
  output of its `generation` without ending the connection; a withdrawal of any other
  generation changes nothing. Until an `AudioOutput` of a strictly newer generation, no run gets a reply: the brain ignores one at or below the
  withdrawn generation.
- **Progress.** `SpeechProgress` goes out at most every 250 ms. `SpeechStopped` confirms that
  output for the run is quiet; `cursor` is `None` when nothing of it played.
- **Out of bounds.** A `MicPcm` or an `AudioOutput` rate out of bounds ends the connection as
  broken. Kumochi's shell announces no audio output on a Legacy connection, and it wipes,
  credits and drops unexpected speech PCM there. On a registered queued pair the worker handles PCM and revoke
  ([speaker.md](speaker.md)).

## GitHub and issue wire contract

These variants are appended, so existing postcard tags and handshake bytes stay unchanged.
Mixed binaries still fail the build-id check. Protocol values carry no credentials: the brain
owns account binding, content hashes, approval revisions and monotonic state versions; the
shell will own presentation and pending edits.

Current connection controls route to the configured [GitHub account owner](github.md).
The unset public client ID refuses Connect without starting account work. Saved issue cards
activate explicit review/rearm followed by File consent, Dismiss and Unknown-only GET-only Check again; IssueEdit,
FileAnyway and ThisIsTheIssue remain refused. Cards use the bounded history/card reader
described in [issue actions](issues.md). None of those reads grants consent.
`GitHubView::NotVerified { login }` is appended at tag 6. It carries only the saved
display identity and grants no authority; Check again reuses RefreshRepos for GET-only verification.

| Pipe and direction | Message | Fields |
| --- | --- | --- |
| Control, shell to brain | `GitHub(GitHubOp)` | Connect, cancel, sign out, retry cleanup, set default repository or refresh repositories |
| Control, shell to brain | `Issue { session, request, op }` | Originating `IssueSession { incarnation, epoch }`, strictly increasing nonwrapping per-session `u64` request; consent (`draft`, `hash`, `approval`, `decision`), discard, check again, rearm (`draft`, `version`, `hash`) or cancel review (`draft`, original rearm request) |
| Control, brain to shell | `GitHub(GitHubView)` | Connection state; a connected view has a login, at most 200 repositories, truncation flag and optional default |
| Control, brain to shell | `ActionState` | Optional final-ack `request`, `draft`, `version`, `state`, optional `approval` |
| Control, brain to shell | `IssueRefused` | Original `request`, `draft`, authoritative `version` and optional `approval`, content-free `reason`; no stage/content change |
| Control, brain to shell | `IssueUnavailable` | Original `request`, `draft` and closed `kind`; no authoritative stored answer is available |
| Data, shell to brain | `IssueEdit` | `draft`, checked `title`, normalized `body`, optional `repo` |
| Data, shell to brain | `IssueCards` | At most 16 draft ids; empty is valid |
| Data, brain to shell | `IssueCard` | `draft`, `thread`, optional `repo` and `account`, `title`, `body`, `hash`, optional `approval`, `version`, `state` |
| Data, brain to shell | `IssueReview` | Original `u64` rearm request and authoritative full card; only this correlated live reply may open confirmation |

Titles preserve 1–256 Unicode scalar values, refuse blank or multiline text and controls, and
are never silently trimmed. Bodies allow empty text, LF and tab, up to 32 KiB of UTF-8 after
CRLF normalization; wire decoding refuses CR. Issue URLs allow only canonical
`https://github.com/{owner}/{repo}/issues/{number}` URLs with a positive number. Checked
repository and login values compare byte for byte. A card fits the 256 KiB data cap and the
bounded repository view fits the 64 KiB control cap.

The correlated Issue, ActionState and IssueRefused shapes retain their existing enum tags
(25, 18 and 19). This is a paired-build wire change: the exact `BUILD_ID` handshake rejects
mixed binaries, as for earlier shape changes; there is no independent protocol number.
Welcome keeps tag 0 and now advertises `issue_epoch` after the brain incarnation. One
`IssueEpochs` counter lives for the Detached brain process. After the control capability and
build checks, both modes reserve an epoch before Welcome, even if the data leg later fails.
Legacy installs it immediately; Queued installs it only after the data leg passes its checks.
The shell copies this pair into newly created issue frames; it never rewrites an old frame for
a new connection. Missing, stale or foreign provenance ends the connection before SQL, client
construction, request-watermark updates or HTTP work. It sends no old correlation into the
replacement. Transport provenance is constant-size state; it does not prove a human click.
`Rearm`, `CancelReview` and `IssueReview` are appended variants under the same paired-build rule.

The largest correlated consent is 89 bytes including its frame header; the largest
ActionState is 249 bytes and IssueRefused is 57 bytes. `Some(request)` on ActionState
acknowledges the final outcome, including an unchanged GET result. Progress, initial lookup
reads and unsolicited updates use `None`. Before a refusal, the brain sends authoritative
ActionState with the same final request; the shell retains that request after acknowledgement
to accept only the matching reason/version/approval. These metadata fields carry no issue
content and stay off the tap payload allow-list.

The brain records the session's request high-water mark before SQL or job admission, even if
storage later fails. Equal or older identities receive only `IssueUnavailable`: no SQL read or
write, renewed deadline or HTTP work. Before that watermark or any other non-transport refusal,
Consent synchronously looks up and removes its approval from the brain's outstanding offers.
Absent means invalid even when SQLite says unused; a different request or connection label
never restores permission. Only a committed live rearm can register a new offer, bound to its
session/request and immutable draft/version/hash. Its pending reservation plus outstanding
offers share `MAX_ISSUE_REVIEWS = 16`; cancelled pending SQL retains its slot until acknowledgement.
Both cancellation and expiry are rechecked before registration. Restart starts with no offers;
saved cards, state notifications and history reads never register any.
Successfully read or committed state from an old session still reaches a replacement as
unsolicited `ActionState` with `request: None`; its old request/refusal/error never does.

`IssueUnavailable` is appended at tag 29 under the same exact `BUILD_ID` pairing.
Its maximum complete frame is 26 bytes: the four-byte header, one-byte tag,
two ten-byte `u64` identities and one-byte kind. The brain sends it when SQL cannot provide a
terminal authoritative answer or a request identity is already spent; it carries no version,
approval, state or foreign error. The shell generation-fences it and releases only the matching currently
pending request/draft in the shared history cache. Retained provenance after a
final acknowledgement does not make a late error current; duplicates and stale
errors are ignored. A matching error preserves the held card and watermark. Action is generic;
ReviewNotSaved says the review sent nothing and needs storage repair; ReviewCapacity asks the
user to finish/cancel another review. AttemptNotSaved is reserved for a confirmed job whose POST
may have been handed off and warns against filing again. None promises readable details when
storage cannot read them. No kind schedules a read, rearm, retry or network request.

Successful rearm returns only the full IssueReview data frame, not a preceding ActionState that
could invalidate its own pending intent. Late committed rearms may publish unsolicited saved
state but never permission or a preview. Review frames include queue-entry overhead in the
existing 512-KiB data queue cap; failed enqueue ends the link and retires its reviews. Cancellation
can name the original rearm request before the shell knows the minted revision.

P1 originally staged these messages without senders or action handlers. That staging baseline
is superseded by the current account and saved-card paths above: it logged only the operation
kind and dropped GitHub/issue requests, including edits and card reads, without a reply.
The shell ignored the new controls and cards, returning data credit for each dropped card
without waiting for a run state. A history event can carry
`PageEventKind::Issue { draft }`; its existing text supplies the localized one-line
`Issue draft: {title}` placeholder, not a card or a consent surface. The tap records the new
controls only as operation and payload length, never content; data frames are not tapped.

P8 adds the card reducer and its version-merge tests. Its contract is:

- State changes only for a strictly newer version.
- Card content is accepted only when `card.version >= held_version`, so an equal-version card
  can fill content after its control state arrived first.
- An older card cannot fill missing content. If no content is held, request the current card
  again with `IssueCards`.

For example, Draft A v3, edited Draft B v4, Sending v5 and Filed v6 followed by delayed card A
v3 must never show Filed with A's content. Request the current card and accept B at v6 without
regressing the state. Approval revisions bind consent separately from presentation versions;
Sending is presentation-only, with durable send phases left to the brain.

Screenshot fields wait for slice 6's real `AssetId`. Client id and app slug wait for P3's app
registration; P1 invents neither.

## Scene v1 wire contract

Production drawing uses the v1 messages: drawing calls commit typed steps through the
reducer and send `SceneBegin` and `SceneStepCommit` ([tools](tools.md), "`draw`"). Only the
trusted debug fixture's newline-label route still uses the labelled placeholder messages
above. The brain accepts
`StopScenes`, `StepShown`, `StepReady` and `StepFailed`; the shell consumes v1 data and `ScenesV1` through
its presenter. The legacy run-only `NoVisual` control is an authenticated no-op: it never
clears a scene, adds a call result or ends the connection. Before Welcome it remains invalid.
These variants are appended; the handshake
tags and bytes do not change. Mixed builds still fail their build-id handshake.

| Pipe | Messages | Meaning |
| --- | --- | --- |
| Control, shell to brain | `StopScenes { run, cuts }` | Fence the run and apply each scene's activated revision and finished handles. A scene can span runs. |
| Control, shell to brain | `StepShown`, `StepReady`, `StepFailed` | First paint containing a lifetime step index, the step's preparation succeeding and queueing it to activate, or a content-free preparation failure with its scene-wide cut; the appended `LabelPage` reason marks a step whose picture's labels don't fit the shell's label page, which the brain reports as `drawing.TooMuchLabelText` with a fixed "shorten or drop labels" phrase (scene.md, "The label page"); the appended `PaintWork` reason marks a step past the shell's paint-work cap, which the brain reports to the model as `drawing.TooMuchToPaint` while the step's draw call is open or its result is held for the shell ([tools](tools.md), "`draw`"), with the paint budget the draw prompt states (the shell sends no counts, so the refusal can't say how far over the step was). The brain refuses most such steps at admission, before writing them (scene.md, "The brain's count"); this is the late residual. A draw call's result waits until the shell has prepared or refused its last step, so the model hears a refusal made while preparing; a step refused when it activates (Residency or Validation), or a screen scene skipped after its steps were prepared, is not reported to the model, and the person sees the existing notice when nothing is left on screen. Control order keeps these observations ahead of later Stop cuts. |
| Control, brain to shell | `ScenesV1` | Authoritative visible membership and each scene's lifetime revision, retained count and full log-entry count. |
| Control, brain to shell | `NoVisual` | Legacy run-level advisory, consumed without changing state. |
| Data, brain to shell | `SceneBegin`, `SceneStepCommit` | An immutable typed header/layout version, then original typed steps after durable commit, with an optional live speech promise (`output_generation`, `segment`). |
| Data, brain to shell | `SceneSnapshotV1` | Complete ordered original steps and effective cuts, packed as whole events. Chunk zero alone carries the header. |
| Data, brain to shell | `SceneCutApplied` | Authoritative cut, after every step committed before it; the last committed revision is included for a cheap consistency check. |
| Data, brain to shell | `SceneEnd` | A call completed or ended incomplete; already committed history remains. |
| Data, brain to shell | `ScenesReplaced` | One to four unique removed ids and a distinct successor, before its begin/first step; a bounded presentation bridge, not a transaction acknowledgement. |
| Control, brain to shell | `DrawingReplacementFailed` | Fixed localized loss feedback for the original thread/run, including after its tool result ended. |
| Control, brain to shell | `MovedToLocal { run, model }` | Appended as tag 53. A live run's move to the model on this computer is stored, and `model` names who answers it now ([runs.md](runs.md#falling-back)). |
| Control, brain to shell | `LocalSlow { run }` | Appended as tag 54. A live run has waited ten seconds on the model on this computer without a word, said once a run ([engines.md](engines.md)). |
| Control, shell to brain | `Ollama(Pull(job, model) / Cancel(job))` | Tag 54. One job per connection, one of two model tags, no address, URL or free-form name. |
| Control, brain to shell | `Ollama(List / Progress)` | Tag 55. Answers `ListLocalModels` at Ollama's default address with the list and download eligibility, or reports a job's byte count, phase or terminal result. Neither direction records payloads. Existing `LocalModels` and bootstrap bytes stay unchanged. |
| Control, shell to brain | `Settings(SetAutoUpdate(on) / CheckForUpdates)` | `SettingsOp` tags 29 and 30. The switch is saved like any setting; a check saves nothing. Both are refused in a copy that doesn't update itself, and a check while the switch is off ([updates.md](updates.md#the-check)). |
| Control, shell to brain | `Settings(SetKumoStyle(style))` | Appends `SettingsOp` tag 31. `KumoStyle` tags 0–4 are Current, Relief, Solid, Cotton and CottonOutline. The style follows `dock_width` in the live `SettingsView.appearance`, including in `SpokenRepliesDefaulted`. Only a matched build reads these views; the bootstrap and `KTAP` payloads are unchanged. |
| Control, shell to brain | `RestartToUpdate` | Appended as tag 55. The person chose Restart to update, and `Quitting` follows on the same pipe. The brain keeps it for that Quit, also when it reads it only as the connection ends, and a new connection clears it; once it has quit and the shell has gone, its last act starts a fresh shell with `--update-now` ([updates.md](updates.md#the-install)). A copy that doesn't update itself ignores it. No payload. |
| Control, brain to shell | `Update(UpdateView)` | Appended as tag 56. On connect and on every change, only from a copy that updates itself: the switch, when an answer was last read, a newer version's number, whether a check is asking or the pressed one failed, where that version's file stands (`UpdateDownload`: none, fetching with its hundredths, ready, cut, refused, no space, or a Mac's app that can't be replaced where it is), the page to get the latest version from, and how many times an install of the file that is here was started (`tried`). No payload is recorded. No released build reads this tag, so the field was added in place. |
| Control, brain to shell | `DrawingNotReturned` | A run whose `done` outcome is stored called `draw`, and the shell refused every step it committed, if any; fixed localized feedback for its thread/run. |
| Control, shell to brain | `SceneFailed` | A terminal whole-scene refusal, distinct from a user clear; the brain already owns its originating run/thread. |
| Control, shell to brain | `SceneSkipped { scene }` | The shell skipped a screen scene because the user's screen may have changed since its picture, so nothing of it was shown. Appended as tag 31, after `ScreenRelease`; it carries only the id. |
| Control, shell to brain | `DismissDrawing { scene, revision, cut_revision }` | Appended. Retires one overlay card only if its commit and cut revisions still match. Success uses `ScenesRemoved`; stale requests do nothing. A newer revision of the scene arriving afterwards shows that, and the shell asks once more for a choice from the list. |
| Control, shell to brain | `ClearScenes { scene_ids }` | Appended as tag 50. The shell's own clear of exactly these scenes, whatever their revisions; see [Scenes and recovery](#scenes-and-recovery). |

The brain checks a dismissal after older queued drawing work. A newer commit or cut invalidates
the request. On success the chosen scene leaves, its paint charges are released, and its original
records stay in history. The run may continue drawing in a new scene with a fresh name; the
dismissed scene is no longer a continuation target. Other scenes and in-flight newcomers are not
cleared or interrupted. The shell does not replay a dismissal against a new connection.

`SceneFailed` reports a cause to the brain, including a header refused before the shell knows
its run. `DrawingReplacementFailed` returns fixed localized feedback to the original conversation
after the brain resolves that identity; it can arrive after the tool result ended. One cannot
serve for the other: they travel in opposite directions and only the brain owns the original
binding. Both appended controls carry identifiers only, are not persisted, and expose only a
closed kind to diagnostics. Neither changes the first-step commit as the replacement boundary.

History does not reconstruct typed visuals. A stored step with usable bounded scene metadata
is returned in its ordinary `Page` as `PageEventKind::NoVisual { scene }`, with its original
event/run identity, text and cursor. Missing or unusable visual metadata stays an ungrouped
legacy `SceneStep`; either kind gets the “I made a drawing here” label, not a claim that the
step appeared on screen. The body-size guard runs before JSON inspection; no geometry
or scene log is loaded. Only actual query/read failures and unknown event kinds fail the page.
Raw 50-row/32 KiB page limits, continuation and credit accounting are unchanged.

The new page kind is appended at tag 5; existing kind tags and the control's tag 10 are
unchanged. Old readers cannot decode the new kind. The capability-first exact `BUILD_ID`
handshake rejects mixed committed builds; this is paired-build compatibility, not negotiation.
The live speech metadata also requires that exact build match. A received live commit's
`None` means no live speech promise; a missing commit is not an absence signal. Snapshot log
events have no live speech metadata.

`SceneStepCommit` and `StepShown` indices are zero-based lifetime indices; scene revisions and `StopCut.activated`
are one-based bounds. They are not dense indices into the kept steps. The per-run 64-step
budget and scene's 64 lifetime committed-step cap are distinct. A recovery log contains every
original committed step, even one dropped by a cut, and every effective cut, with at most 128
entries. Descriptors advertise log length separately from retained count. The consumer checks
unique membership, consecutive chunk ordinals, matching revision, exact log/kept counts and
semantic replay, and installs only on `last` from the describing connection, provided no clear
generation changed. A wrong index, bad cut acknowledgement or rejected cut ends the connection;
ordinary reconnect recovery rebuilds all four scenes together, not one against a new budget.
If a stored scene cannot replay or the brain builds an invalid descriptor, chunk or encoded
frame, that whole scene is omitted and cleared durably before membership is sent. Other scenes
recover against one shared budget; the failure does not force a reconnect loop. A recovered
scene that the shell cannot prepare is refused through `SceneFailed` and cleared, retaining its stored history,
not cut through a stale run's `StepFailed` observation.

The data FIFO orders removal of an evicted scene before the next scene's header and first
step. Recovery queues one snapshot chunk per loop turn while the bytes queued ahead of it stay
under the data watermark. A live frame or speech announcement for a scene whose chunks are still
owed shuts a gate for that scene in the FIFO: it and every later frame wait behind the gate, and
the remaining chunks go in ahead of the first gate. While a gate is shut, recovery feeds the
first shut gate's scene before any other, each scene keeping its chunk order, and a scene's
gate opens once its own last chunk is queued. A later held frame for another owed scene gets
its own gate in place. So a recovered scene's snapshot always precedes its live frames and
promises, and a held frame waits for the frames already queued ahead of it, the snapshots their
gates name and its own scene's snapshot, not for the rest of recovery. The one exception to
waiting is a retirement: its marker must precede the victim's retained promise, so when that
promise is ahead of a gate the marker, and the earlier removal or replacement markers held
behind it, go ahead of the gate. Held frames count toward the watermark that pauses the engine
and new turns, and Stop, scene revocation and retirement treat them like any other queued
frame. Live scene headers, steps, snapshot chunks, cut acknowledgements and call-end frames are
scene-owned, not run-owned: Stop never revokes them. A durable step whose store acknowledgement
arrives after Stop still travels before the cut acknowledgement. `ScenesRemoved` remains the
non-revocable FIFO removal marker, so clearing the scene cannot discard the removal itself.
`ScenesReplaced` is also non-revocable and appended to the data enum. It replaces the removal
marker only when the successor will be delivered; fenced, cleared or deletion-held successors
use immediate `ScenesRemoved`. The shell validates the victim count, uniqueness, distinct
successor and connection generation. Retaining a frozen picture never retains semantic membership.
In the narrated path, a same-run replacement drops unsent victim drawing frames
but keeps the victim's exact speech-promise commit and announcement if they are
still queued. The marker precedes whichever of those frames are still queued,
without overtaking earlier removal or replacement markers or a frame already
writing. The speech final follows the announcement. The shell drains the retained
commit without recreating the removed scene.
The shell drains fenced commits into its semantic mirror without preparing or activating them,
then applies the acknowledged cut. While any cut is outstanding, no run activates more work in
that scene. A cut for an already removed scene is stale. The shell sends at most one cut per
scene between commits. A replaced run alone does not cut its committed scenes.
`StopScenes` names every visible v1 scene the shell knows, even if the stopped run has not
committed there yet. Incomplete recovery scenes are cleared through the existing clear path
before Stop is sent. The brain cuts an unseen, never-activated scene to zero after any held
first-step transaction commits. This scene-wide policy relies on D1 having one current run;
OSC-56's concurrent runs must replace it with per-run revocation so Stop cannot discard
another run's in-flight work.
Every accepted cut receives `SceneCutApplied`, including a cut that changes nothing and adds
no recovery-log entry, so the shell can release its outstanding-cut hold.

A cut applies the scene's current activation (zero for a fresh scene, or the recovered
bound); pending removals stay conservatively charged. Only v1 scenes send v1 cuts. Live
activation and `StepShown` follow [scene](scene.md), "Serialized activation and first-paint
acknowledgement". Drawings are intended to remain until Esc; a fifth overlay
scene retires the oldest first and leaves it in history. That is the recommended default while
the owner's retention question remains open.

The 32 KiB chunk packing target is not a cap on a legal step's binary form: number-dense JSON
expands in postcard. One whole event may travel alone up to the 256 KiB data-payload cap.
Bounded sequence decoding limits entries before extending a list. Return data credit per staged
chunk, not only on final install; a log may exceed the 512 KiB credit window. Chunks received
before membership withhold credit and are thereby bounded by that window. They are a recovery
under way, so with the typing panel open Esc clears them first, through the presenter, as it
does a held legacy chunk: their credit returns and the next `ScenesV1` clears what it names. Encoded staging is
limited to 32 MiB per scene and 128 MiB across four, including frame headers, independently of
the 64 MiB prepared-geometry residency budget. B4 enforces accumulated counts/bytes and measures
a process-memory staging proxy; these wire-policy caps are not a measured heap bound.

Every new scene message is excluded from the tap's content-free allow-list. The tap records
only its operation and byte count, never headers, steps, speech, model ids or parser diagnostics.
Even a forged recording's payload flag does not authorize contentful fields in `pipe-dump`.

`Diagram` appends an optional `title` after `dir`. Postcard always carries the
option, including `None`; an old positional decoder cannot read the new step
layout reliably. Only matched builds exchange these steps. No tag, control
bootstrap or recorded tap payload changes. Stored steps use [scene JSON](scene.md)
instead and omit an absent title.

The 32 KiB JSON cap applies to original model records, not to persisted typed JSON. Numeric
values such as `0` can reserialize as `0.0`, expanding a legal record. Store typed steps in
the event body (never the FTS text column), then deserialize the bounded typed log on reload;
do not feed reserialized storage JSON back through the model-record byte cap in `parse_record`.

## Starting and reconnecting

When no brain transport is admitted, the disconnected link entry sends `Failed` on the
same event channel without starting a worker or acquiring a session. It refuses text and
voice admission. Retry reports unavailable and cannot start an attempt, and Quit uses
the shared one-shot guard without waiting for a worker. The Windows connection entry
does not use this mode.

One shell runs per Windows session. It holds an exclusive `std::fs::File::try_lock` on the empty
file `<SHELL_LOCK>-<session id>.lock` in the data folder for its whole life, and a second shell
that finds it held exits. The OS releases the lock when the shell exits, even after a crash, and
a shell that can't resolve the data folder or open the lock refuses to start. If no brain pipe
answers, the shell starts `kumochid.exe` detached, outside its own job where the job allows it,
and retries for up to ten seconds. A shell started by hand finds a running brain the same way, so
after a shell crash nothing needs restarting.

If a closed session still owns a bound microphone, queued connection startup waits on the
link thread for that exact inhibit to retire, using the time left in the ten-second
connection attempt. Opens and peer checks are bracketed by that deadline. Each queued
handshake pipe transfer takes the smaller of its existing timeout and the remaining attempt
budget. A retry or successful handshake can't extend the budget. Cancellation is not
retirement; a different inhibit or unresolved output debt still refuses admission.

The final deadline and Quit checks decide admission before the link publishes the outbox or
offers Connected. The UI can consume that event later; this isn't a real-time delivery
guarantee. A timely admission starts a separate five-second registration budget and allows the
existing metadata-only Stop replay on the authenticated pair.

If the user quits before publication, a fully authenticated queued pair sends held deletes in
order (with no turns on that pair), then Quitting. It starts no session or playback, and it
doesn't replay or settle microphone Stop debt. A partial or unauthenticated pair never carries
these shutdown frames.

## How a connection ends

An accepted `Quitting` ends the connection as Quit. The brain applies controls accepted
before Quit in order, even if a fatal cause arrives later. EOF is Lost, never Quit: the brain
still reads control for the existing grace period so a Quit already in flight can be accepted.

When the runtime observes a fatal cause before accepting Quit, it stops accepting work and
discards queued controls. This also ends an in-progress grace period or drain; effects already
applied do not roll back. An effect admitted just before a cause arrives can finish, but the
next acceptance check stops dispatch. The core and grace loop check the retained values on
every poll, so a stored cause wins even if its wake is delayed. One connection-scoped waiter
relays watch notifications through a one-slot channel so unrelated input doesn't re-poll the
watch waiters. Detached connections select a runtime path with the original reader send,
core and grace arms, and control drain. It has no fatal checks, waiter or wake relay.

## Debugging

The shell's `brain from another build` warning keeps only its own `shell_build`, never the
peer's `brain_build`. Connection retries and final failures record a fixed `kind` and a numeric
`os_code` when available, without formatting the underlying error. Retries are debug-only. The
handshake, wire bytes and errors reported to the shell are unchanged.

A debug brain records the control frames it sends and receives, and both handshakes, when
`KUMOCHI_PIPE_TAP` names a file that doesn't exist yet; an existing file is left alone and
nothing is recorded. The tap fails closed. Each record holds the frame's op name and length, and
its fields only when the op is on the content-free list in `crates/protocol/src/tap.rs`
(`Quitting`, `Stop`, `StopSpeech`, `Pong`, `ClearDrawing`, `ClearScenes` and `DeleteThread` from the shell; `Welcome`,
`RunState`, `Ping`, `Scenes`, `ThreadDeleted`, `TurnRefused` and `Error` from the brain). Anything
else, `Hello`, `Settings` and `ThreadOp` included, is never serialized for the tap, and a new op stays
redacted until someone lists it. `cargo xtask pipe-dump <file>` prints one line per frame: the
fields of a listed op, otherwise `Op (n bytes)`.
