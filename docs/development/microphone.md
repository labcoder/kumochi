# Microphone ownership

The shell microphone has shared Rust authority and framing, with Windows and Mac
input adapters. There is no screen, playback, transcript, resampler, device watcher
or automatic reopen here. Brain admission and the connection-local hold identity
remain the caller's responsibility.

## Settings observation

On Windows, NativeShell lists active capture endpoints through Core Audio's metadata interfaces.
No endpoint is activated for this list. Explicit denial from `AppCapability::CheckAccess` offers
the fixed microphone privacy Settings URI; the worker checks again before opening it. If that
API cannot establish access for the desktop app, endpoint names can still be listed but do not
imply capture permission. The profile stores the chosen opaque endpoint ID, not its name, and
never changes the Windows default. Selecting System default removes the saved choice.

## Which microphone a start opens

A hold and Welcome's check read the saved choice from the brain's last confirmed settings as they
start, and hand it over with the claimed start (`Reserved::on`). Shared `stream::open_saved` then
picks the device, and each adapter supplies only its lookup, its default and its open:

```mermaid
flowchart TD
    start([start]) --> saved{saved choice?}
    saved -- System default --> fallback[open the system default]
    saved -- a microphone --> there{connected?}
    there -- no --> fallback
    there -- yes --> open[open it]
    open -- opened --> hold([capture])
    open -- failed --> still{still connected?}
    still -- no, it left --> fallback
    still -- yes, or unknown --> ended([the hold ends])
    fallback -- opened --> hold
    fallback -- failed --> ended
```

- **Connected** means what the Voice row lists: on Windows an endpoint `GetDevice` knows by ID and
  reports active, on the Mac a live, visible input that Core Audio's UID translation finds. The row
  says when the saved one isn't connected, as of the last time it read the list: as Voice opens, and
  while it shows, each time a start opens a saved microphone or fails to (`MicrophoneView::opens`).
- **A failed read isn't absence.** On the Mac, a device whose state can't be read is asked for by UID
  once more, and only Core Audio's unknown object means it left. The row leaves such a device out,
  so it can say "Not connected" of one whose hold then ends.
- **System default** is the default communications input on Windows and the system default input on
  the Mac.
- **A connected microphone that won't open ends the hold,** whether it's busy, in an unsupported
  format or refused. So does a lookup that fails, a cancel or an unconfirmed teardown.
- One start opens at most two devices, and the first is closed before the second opens. A device
  lost after it was opened, even before sound starts, ends that hold, and the next one falls back.
- The row shows the choice for the next start; changing it during a hold or a check doesn't move the
  open one.

## Handoff

`CollectionGate::arm(GestureId) -> Result<Generation, MicError>` accepts a checked,
strictly increasing nonzero gesture. The gate is cheaply cloneable for the native
gesture reducer. `release(gesture)` closes collection for normal finalization;
`cancel(gesture)` and `cancel_current()` discard. Cancellation upgrades release,
never the reverse. The native reducer must close this gate before deferring GPUI
effects. The link worker separately closes the shared `Arc<AtomicBool>` session
permit on either pipe ending; restoring that bool cannot resurrect a cancelled
generation.

If admission is refused or the gesture ends before any source start attempt,
`Generation::discard_unstarted() -> Result<(), MicError>` consumes its single-use
start claim and retires it without a device receipt. It cannot retire a generation
already claimed by `start`; that path always needs physical completion. This keeps
a refused hold from permanently occupying the shared gate.

The gate has a second owner: Welcome's microphone check (voice.md). `arm_next()` arms the gesture
after `latest()` for an owner that tells no one its number, and refuses with `Stale` while a
hold or an earlier check hasn't retired, the same rule `arm` keeps. The keys' fence numbers its
next gesture past both its own last one and `latest()`, so a hold after a check arms. The brain
only refuses a gesture that isn't newer than its last, so the check's unsent numbers leave a gap
it never sees.

`MicOwner::start(Generation, Arc<AtomicBool>) -> Result<MicOwner, MicError>` consumes
the generation's one start attempt and spawns the device worker. Only call it after
Brain admission, or from Welcome's check, which forwards nothing. No native audio work runs on the calling/UI thread. The owner
exposes bounded `running: Receiver<Running>` and `pcm: Receiver<MicPcm>` channels.
Forward audio on a separate nonblocking/cancellable link worker, not the UI thread.
`Generation::reserve() -> Result<Reserved, MicError>` claims that one start on its own,
so the speaker's output owner can claim it in the same step that checks the inhibit;
`MicOwner::start_reserved(Reserved, ..)` then spawns the worker, and `start` is the two in
one. A `Reserved` dropped unstarted retires its generation, since no worker ever ran.
`Generation::finished()` is true once it retired or a newer gesture armed.

`Running { gesture, rate }` means a stream exists but collection is **disarmed**.
After accepting this exact receipt and publishing the corresponding UI state,
call `accept_running(Running) -> Result<(), MicError>`. On Windows this records the
acceptance edge on the same performance clock that WASAPI uses to timestamp each
packet's first frame. The source rejects a packet that starts before the edge,
including a straddling packet, and keeps the first packet whose first sample is
known to be after the edge. The shared generation stores that edge once, only while
running, in the platform capture clock's units; each native adapter supplies its own
clock reading, and the copy-and-recheck of a borrowed batch (`copy_batch`) is shared.
The comparison skips the ambiguous adjacent QPC tick
and rounds forward to WASAPI's 100 ns units. Missing capture timestamps after
acceptance and explicit timestamp faults
fail closed. Preparing and stopping must remain distinct from Listening. A late
open/running result cannot reopen a released/cancelled gate.

The native gate's release and `stop(StopReason::Cancel)` are idempotent requests, never
physical receipts. `receipt(&mut self).await -> Result<StopReceipt, MicError>` awaits
the reaper without blocking the UI; the reaper joins the source off-UI before
publishing completion. Each completion/error is consumed once. A successful receipt contains the
gesture and either `Released { packets }` or `Discarded(MicError)`. Only after native
stop, interface destruction and thread join may the matching generation retire.
A failed stop/buffer release or worker panic returns `Unconfirmed`, leaves the gate
unavailable, and forbids another arm. No holder can strand the gate: dropping an owner cancels,
then takes a receipt that already arrived or, by closing its completion channel first, leaves
the join to the reaper, which retires the generation itself after a confirmed join. A
`receipt()` wait cancelled before the receipt arrives consumes nothing, so the next wait or the
drop still takes it. Drop also drains and scrubs reachable queued PCM. The nonblocking
polling/explicit-release helpers are test-only.

Normal release ends the hold at key-up. On Windows the gate closes collection, then times key-up
on the packets' clock, rounded back to 100 ns, then publishes the release:

```mermaid
stateDiagram-v2
    COLLECTING --> RELEASING: keys up, nothing new collects
    RELEASING --> RELEASED: key-up timed and published
    RELEASING --> CANCELLED: Esc
    RELEASED --> CANCELLED: Esc
```

Key-up here is the moment Kumochi times it, right after the gate closes. It isn't the moment the
key moved: sound from between the two can be kept. A packet the worker takes while the hold still
collects came before the timed key-up and is kept whole. A packet taken later is staged, its
buffer goes back to the device, and the worker waits for the time and cuts the packet at the last
whole frame before key-up or the 60-second cap, whichever came first. A packet already in hand
stays whole, so the cap holds to within one packet. The cut is as good as the device's
timestamps, which the acceptance edge trusts too.

The worker then reads what the device still holds, up to that end. This last read can only add to
the hold. A packet from after the end, with a bad timestamp or with frames missing before it goes
back to the device uncopied and ends the read. A failed read or a queue without room ends it too,
and unusable samples add nothing. A buffer that won't go back still fails the hold.
Audio the device hasn't handed over by then is lost: up to about one device period, plus any delay
of the device's own, such as Bluetooth's. A key-up whose clock can't be read adds nothing. The
worker then stops the device as strictly as before, finalizes the samples and reports only the
successfully queued packet count.
The parent sends that count and source receipt over control, with PCM on data;
neither cross-pipe order is assumed. shell-core's `voice::source::forward` sends the PCM, and the
hold owner's `source` decides what the receipt means (voice.md). Each pending `voice::Hold` owns a
`voice::level::VoiceLevel`, its microphone's latest loudness for Kumo to follow: one relaxed atomic,
0 to 1 linear in dB from -50 to -10 dBFS RMS, read once per frame. `forward` stores it once per chunk
the hold still owns and sends, never from a zeroized one, and clears it on a failed send and however
it ends, a drop included. `cargo xtask bench voice` times one chunk's level in release (p50 and p99
ns at 960 and 3,840 samples) with shell-core's `voice-level` bench.
Cancel/reset, session loss, permission/device
loss, deadline, format failure and overflow use discard, not KeyUp submission.
The transport reserves one stop slot before recognition and retains real completion until
the Brain accepts it. A late completion uses the current outbox rather than its ended
Session; reconnect replays only receipt metadata. Another hold waits for that acceptance.
This does not change native cleanup or allow a failed stop to become a receipt.
Other-key/reset, suspend, input-session loss, presence destruction, target/model
changes, deletion and newer explicit input must all reach the same gate/stop path.
Losing foreground alone does not cancel a global gesture.

## Bounds and privacy

The worker and its independent reaper check a monotonic 60-second cap even when no
audio buffers arrive, without GPUI or Brain progress. Preparation has the approved
`HOLD_START_TIMEOUT_MS` (10-second) bound starting at admitted `start`, continuing
through matching running/UI acceptance. A stalled native call cannot keep that
authority alive: the reaper closes the gate independently, but still requires
actual source stop/join before releasing ownership. Polling waits last at most one existing
20 ms packet interval, and explicit stop unparks the worker. Native COM/driver
calls themselves cannot be forcibly interrupted safely. An outstanding native
call keeps ownership unconfirmed, never authorizes replacement, and its eventual
return must recheck the generation/permit before collecting. There is no new
drain deadline in this source and no timeout advertised as successful teardown. Presence
observes that same gate at the existing polling interval. After revocation or normal release,
the two-second drain allowance only bounds when it warns that cleanup is unavailable; it
does not retire a generation, send a stop receipt or abandon the outstanding source owner.

PCM is mono i16 at the pinned native rate, sequenced from zero. The packetizer
retains one full 20 ms packet until a later sample proves it nonfinal. Release
marks the retained full/partial packet last. Zero samples means zero packets.
The 3,000-packet limit is terminal, as is a full/disconnected output queue; later
valid input cannot repair failure. The output queue holds four packets, the
packetizer holds one, and raw storage holds at most 3,840 frames in the supported
format (at most 30,720 bytes). A native packet exceeding that bound fails instead
of growing storage. No 60-second native-rate accumulator exists in Shell.

Maximum application raw/packet storage is approximately 75 KiB: 30,720 raw
bytes, 30,720 bytes in four queued packets, a 7,680-byte retained packet and
a 7,680-byte replacement during emission. This excludes metadata, allocator
overhead, native WASAPI buffers and audio already transferred to the link.

Raw storage, retained samples and reachable queued packets are zeroized on
discard. A packet already transferred to the link/Brain belongs to that owner and
must be fenced/cleared there; cancellation cannot erase someone else's copies.
Debug implementations expose identifiers/counts only. Errors are fixed kinds,
never driver strings, paths or audio. No audio is persisted or logged.

## Shared capture sequence

`platform::microphone::stream::run` is the part of a hold that every native
adapter shares once it has tried to open its stream. The adapter supplies the
open result, the stream's `format`, `stop` and `check` (the device is still
present with the format it opened with) and its own pump, which collects until
release or failure. An adapter that borrows packets supplies the native buffer,
timing metadata and release operation. Shared `copy_packet` checks the capture
edge, stages a bounded copy, and releases the buffer even for rejected packets.
The staging helper returns a release failure before its packet verdict.
Finalization still keeps a latched boundary fault unless teardown is unconfirmed.
Only a copied, successfully released packet counts toward loss accounting or
goes to the packetizer. Shared `poll` is the pump of an adapter whose device holds
audio until it is asked, key-up's last read included. On Windows the calls to WASAPI
and flag mapping stay in the adapter. Finalization proceeds in order:

1. A stream that failed to open because release revoked it is an empty release.
   Any other open failure discards.
2. A pump that ended `Cancelled` or `Stale` because release revoked it counts
   as clean. Any other failure cancels the generation and scrubs the packetizer
   before the device stops.
3. `stop` runs next. `Unconfirmed` returns at once and never becomes a receipt.
4. The packet boundary's verdict takes in the stop result and, only after a
   clean pump and stop, `check`. Any failure cancels and scrubs.
5. The stream drops. Only a generation still in release then sends its last
   packet; a queue too full for it discards and cancels.

## Windows boundary

CPAL 0.18.2 was source-audited and rejected: its WASAPI xrun path calls a
mutex-protected error callback while the input buffer is borrowed; its CoreAudio
error path has the same problem. The Windows fallback uses the existing
`windows` 0.62 bindings, not copied CPAL code. Required feature additions are
`Win32_Media_Audio`, `Win32_System_Com`,
`Win32_System_Com_StructuredStorage`, and `Win32_System_Variant`.

The dedicated COM worker selects the [saved endpoint](#which-microphone-a-start-opens) or
`eCapture`/`eCommunications` once, pins that device and its mix rate,
checks the mix format between borrowed buffers, and starts shared input with flags zero: never
loopback or automatic application-side conversion/migration/reopen. It supports mono/stereo
unsigned PCM8, signed little-endian PCM16/24/32 and IEEE float32. Extensible formats
must have the same valid/container bit width; padded 24-in-32 and other formats
refuse. Rates must meet the existing 8–192 kHz wire bounds and be divisible by 50.
Channels are averaged equally; finite float samples clamp to [-1, 1], conversion
truncates toward zero and saturates to i16. Nonfinite floats fail. Silence is
format-correct, including unsigned PCM8's midpoint.

While a native buffer is held, application work is bounded byte copying/filling,
integer checks and atomic gate/permit reads only. Raw HRESULT vtable calls avoid
constructing allocating COM errors on acquisition/release paths. No channel,
conversion, packet allocation, mutex or foreign error formatting runs there.
Each batch is staged, then committed only after a post-copy collection check,
ordered after the copy by a compiler fence. A cancel, session loss and the
monotonic cutoff reject and scrub the staged batch before packetization. These
authorities never reopen for that generation, so a passing post-copy check
linearizes admission before any later revocation. A racing copy may touch
temporary scratch after such an edge; the edge never waits for it, and rejected
scratch is scrubbed. Normal release doesn't reject a batch: what the batch holds from
after key-up is scrubbed from the scratch before packetization.
Discontinuity (apart from WASAPI's undefined
first-buffer flag), timestamp failure and endpoint loss fail closed. Failed
native release or teardown never becomes a successful stop receipt.

## macOS input pin

`platform::macos::microphone` decides what Mac capture may trust before any device
opens. It accepts only the stream's own virtual format: interleaved,
native-endian float32 that fills each frame, at the device's bit-exact nominal
rate, within the shared wire bounds. No client format is requested, so nothing
converts the audio. An IO cycle over 100 ms refuses, and the input counts as
stalled after two cycles plus 100 ms without a valid one. The acceptance edge
is the host clock that `AudioTimeStamp.mHostTime` uses, read two ticks on,
because a cycle at the adjacent tick is ambiguous across threads. A kept
cycle's sample time must be whole, finite, below 2^53 and moving forward. A
fractional, repeated or backward position fails the hold, and a forward gap
counts as missing frames.

## macOS capture ring

On macOS, CoreAudio hands each input cycle to an IO block on its real-time thread.
`platform::unix::ring` is where that block copies it, the ring being POSIX code shared by the
Unix targets while only the CoreAudio block is Mac-specific: slots preallocated from the
pinned configuration (140 ms of cycles, at most 256 slots and 256 KiB), filled in
place by the shared `copy_batch` and drained in order by the one capture worker,
which zeroizes each slot as it frees it. A fill or read that unwinds still
scrubs and frees its slot. The block never allocates, locks or waits.

```mermaid
stateDiagram-v2
    FREE --> WRITING: IO block, under the producer claim
    WRITING --> FULL: whole cycle copied while collecting
    WRITING --> FREE: revoked mid-copy, zeroized by the block
    FULL --> READING: capture worker
    READING --> FREE: staged or wiped, then zeroized
```

One atomic producer claim (open, in a cycle, closed) admits a single IO cycle at a
time. Teardown first revokes the collection gate, then closes the claim, and only
then scrubs every slot. While a cycle is paused
inside the copy, closing fails and teardown retries rather than touch that slot, and
the paused cycle fails its second authorization and zeroizes its own slot. A full
ring refuses the cycle instead of growing.

The IO block fills it. Each cycle runs entirely under the producer claim, so a
cycle that arrives after teardown closed the claim, or while another holds it,
changes nothing. The block reads the buffer count from the list's header before
it touches a buffer, and anything but one buffer of the pinned channels and
cycle size sets a sticky `Format` fault. A valid cycle counts as progress; only
while collecting is it copied, under both of the batch copy's authorization
checks, and only then does a full ring set a sticky `Overflow` fault. A filled
slot has already passed admission: normal key-up bars new copies, but does not
by itself discard slots committed before it. The block is reachable only as a
raw pointer for the device's IO-proc registration.

`platform::macos::microphone::source` owns one hold's device behind a narrow
`Hal` seam over the Core Audio calls it makes, so every failure path runs
against a scripted fake.

- **Open.** It reads the permission first, and anything but granted refuses
  before any Core Audio call. It then pins the
  [saved input](#which-microphone-a-start-opens) or the system default one: alive,
  not hogged by another process, exactly one active input stream in the
  accepted format, and a fixed cycle. Loss or hog is `Unavailable`; any other
  shape is `Format`. It checks the generation before registering the block,
  then limits the registration to that one input stream. A failure after
  registering tears it down before returning.
- **Check.** It runs between drains and again after stop. It requires the
  permission still granted, the same stream, format and cycle, and no fault
  from the block.
- **Teardown.** It stops a started registration and destroys it, each at most
  once, and a failed stop still destroys. Collection closes the ring and drains
  it before stopping, so what is still published at stop is wiped. Either call
  failing, or a cycle that never lets go of the ring within 2 s, ends the hold
  `Unconfirmed` for good: nothing touches the registration again, and the gate
  stays unavailable.

`platform::macos::microphone::collect` runs one hold through the shared stream
sequence. It starts IO and reports Running only once a valid cycle has arrived,
so Running means input flows. The generation's start deadline bounds that wait.
Accepting Running takes the acceptance edge from the host clock, as Windows
takes its QPC edge. Once Running is sent the worker drains every 20 ms poll and
checks the device. Input that stops advancing for two cycles plus 100 ms is
`Unavailable`. At key-up it closes the ring and drains it once more, so every
cycle committed before key-up is kept. The shared sequence then stops the
source and checks it again, so a permission revoked before the receipt still
discards the whole hold.

`platform::macos::microphone::core_audio` is that seam over Core Audio itself.
Each call is one property read on the pinned device or one step of its IO
proc, and any status but `noErr` becomes a fixed error kind that is never
logged. The block is registered with no dispatch queue, so it runs on the IO
thread. Core Audio keeps its own copy of the block until the proc is destroyed.
The proc's stream usage turns every output stream off and the one input stream
on, then is read back. Capture reads only device ids, rates, formats and flags,
and UIDs when a microphone is saved, to find it. It never reads a device name.

`input_devices` is the Voice settings row's inventory, also over Core Audio:
every live device that isn't hidden and has an input stream, by UID and name.
It needs no permission, opens no stream and logs nothing; `InputDevice`'s Debug
prints neither field. A device that can't be read, such as one unplugged
mid-list, is left out, and a system list that can't be read is `None`.

Welcome's [local check](voice.md#welcomes-microphone-check) runs this adapter through
`MicOwner::start_reserved`. Test and `test-support` builds use a synthetic source instead.
It needs no speech model and sends nothing to the brain. Mac holds still need a ready
speech input model and brain admission.

### Native checks

These open the microphone, so they run only with the owner at the Mac and
Kumo's word. N1 is a plain test binary, so its access comes from the terminal
app that launches it, and an undetermined permission refuses as `Permission`
without a prompt. Checks through the shell need the bundle from
`cargo xtask mac-bundle`, which carries the usage text and audio-input
entitlement. Only N1 is a test today:

```
cargo test -p kumochi-shell-core --lib platform::macos::microphone::core_audio::tests::native -- --ignored
```

- **N1:** a one-second hold on the default input releases contiguous packets.
- **N2:** with access undetermined or denied, a hold refuses before any device
  opens: no prompt and no orange indicator.
- **N3:** unplugging a USB input mid-hold ends it `Unavailable`, or
  `Unconfirmed`, after which holds refuse until the shell restarts.
- **N4:** revoking access in System Settings mid-hold, then key-up, must end
  `Discarded(Permission)`. It hasn't been run. Dev builds take holds now, so it is owed before
  the beta.
- **N5:** killing the shell mid-hold clears the indicator.
- **N6:** AirPods and other Bluetooth inputs are recorded as they behave.

The capture worker drains the ring in order. Each published cycle must carry a
host time and a whole, forward sample time, or the hold fails and later cycles
stay for teardown's scrub. A kept cycle passes the shared acceptance edge, is
staged in one cycle's scratch, converted and packetized frame by frame, and the
scratch is zeroized after every cycle, failures included. Key-up keeps what the
block already committed: the worker's cutoff survives release, while a cancel,
session loss or deadline wipes those cycles unread.

## Evidence

The adjacent shared tests use only synthetic PCM, explicit monotonic timestamps
and injected worker-completion results, including the actual owner/reaper with
a fake delayed source. They never open/enumerate audio devices.
They cover delayed open/running revocation, release-to-cancel upgrade, session
loss, callback-free cutoff, one-start/one-receipt ownership, exact framing and
sample order, queue/hold limits, conversions and outer-carrier redaction.
An offline barrier also pauses the actual batch copy/commit helper after its
authorization check, revokes release/cancel/session/cutoff, then resumes and
asserts zero admitted bytes and scrubbed scratch.

The brain's serve-loop fixture buffers a synthetic marker before data loss,
refuses a replacement hold while the old owner is live or unconfirmed, and
checks that confirmed exit lets only the new marker reach speech recognition
and the mock provider, even when the new connection reuses the gesture number.
An owned headless child checks the retained Windows handle's exit witness
separately. The Darwin parent watch has its own native tests; the Mac runtime
does not yet bind a microphone session to that witness.

## macOS permission

macOS feeds silence to input the user hasn't authorized, so Mac capture must read
the microphone permission before it creates any audio object.
`platform::macos::permission` reads `AVAudioApplication`'s record permission
(macOS 14 and later) without prompting. `admit` runs the opener only when it is
granted; undetermined, denied and any unknown value end the hold as
`MicError::Permission`, and on macOS 13 and older the class is absent and capture
refuses the same way. The voice reducer shows that as the existing microphone
unavailable text. Only the [permission row](permissions.md#microphone) requests access.
`permission::read` is the same read without that fallback: none when the class is absent or
the value undocumented. The Voice settings' microphone row shows that as unsupported, and
System Settings' Microphone pane opens only for a real denial.

Native permissions/device/rate/stop behavior and hot-path allocation,
latency and memory measurements still require their separately approved checks.
Windows 11 x64 is the initial target, not a measured support claim. Other Windows
versions/ARM64 and built-in/USB/Bluetooth differences remain unverified. There is
no native Mac capture result or parity claim here.
