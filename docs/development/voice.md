# Voice

Voice is optional. A user installs each part separately, and each runs locally in the brain:

| Part | Model | Size | License |
|---|---|---|---|
| Speech input | Parakeet TDT 0.6B v3, int8, run through sherpa-onnx | 670 MB | CC-BY-4.0 |
| Spoken replies | Phonon 31M (Q8) with the Juniper voice, run through `ptts` | 65 MB | Apache-2.0 |
| Spoken replies on the GPU | LFM3-Audio 2B (`Q4_K_M`) and its `Q8_0` audio projector, through llama.cpp's Vulkan build | 1,403 MB, plus 75 MB of libraries | LFM Open License v1.0 |
| Spoken replies in Spanish, French and Brazilian Portuguese | Supertonic 3, int8, run through sherpa-onnx | 145 MB | BigScience Open RAIL-M |

Sizes are decimal megabytes of the exact bytes installed.

The NativeShell **Play** command requires the installed Talking back model to be Ready and an idle
queued output. The Brain supplies one localized sentence to the existing TTS worker. If an
installed GPU voice is already loading, Play gives that load up to 400 ms to finish. It uses
the GPU if ready in time, otherwise the selected language's CPU voice. A failed load ends the
wait immediately and Stop discards the pending sample. Switching languages does not itself
reload the GPU. The transient reply uses ordinary queued audio and never creates a conversation turn, contacts a
provider, downloads a model, or stores text or audio. A matching Stop, playback stall,
15-second deadline or lost connection ends the audition using the existing revoke and
retirement rules. Without an explicit Stop, discarded or virtually retired samples do not
count as a successful audition.

Hold-to-talk failures log a closed stage and reason at shell admission, capture completion, and
brain hold status/decode boundaries. These diagnostics contain no audio, recognized text,
gesture/session identifiers, device names, paths or foreign error text. A microphone receipt
distinguishes unsupported/unavailable input from discontinuity, capacity and cleanup failures; the
generic user-facing notice does not identify the failed boundary by itself. Debug builds also record
the chord/hold, deferred delivery and stale-admission boundaries, including a chord suppressed by
outstanding key state. They record no key beyond the left Ctrl+Alt chord itself and no ordinary
typing, though debug builds stamp every left Ctrl+Alt chord, including other apps' Ctrl+Alt
shortcuts. Native keyboard registration and capture start remain separate boundaries. The native
gesture deadline records arming and delivery independently, so a delayed deadline can be
distinguished from an admission refusal. The recognition line names what reached the threshold,
`by=Deadline`, `Repeat` or `Release`, and a chord key arriving more than 50 ms after an armed
deadline logs the thread's message queue status bits as one number, once per gesture. Capture
receipts distinguish unreliable driver timestamps from gaps in retained native packets. `Timestamp`
always fails closed. Isolated discontinuities no longer discard an utterance. The adapter reports
each packet's device position, and after physical stop shared `PacketBoundary` sums the frames
missing between kept packets and rejects the hold when they exceed 25% of its span, kept plus
missing frames. Frames lost before the first kept packet are outside the retained audio and don't
count. Discontinuity flags are counted for diagnostics only, since one flag can stand for any amount
of lost audio. A position that restarts, goes backwards or always reads 0 counts no missing frames,
so on such a device the rule checks nothing and the hold passes. There is no lifetime gap limit, so
sparse losses in a long dictation remain admissible. A gap removes audio; it never inserts silence,
replays old audio or admits pre-Listening audio. The queue must still drain after Listening, and the
next nonempty packet is still discarded.

One `held microphone capture summary` is logged after each capture ends, with only numeric
fields: `discontinuities`, `first_discontinuity_packet` (one-based kept ordinal, zero if none),
`first_discontinuity_ms` (observed loop time since stream start), `kept_packets`, `kept_frames`,
`missing_frames` (device frames between kept packets that never arrived), `queue_high_water`
(the most wire chunks seen waiting for the forwarder after a send) and
`discarded_before_listening` (nonempty packets discarded before collection was first seen live;
packets dropped after that, while the queue drains, and the one straddling packet aren't counted).
These count native packets/frames, not the subsequently packed wire chunks. Counters commit
only after an authorized copy and native buffer release. No per-packet allocation, lock,
logging or extra clock query is added for these diagnostics; the first flag uses the loop's
existing monotonic time. Timestamp and over-budget holds are discarded, not transcribed.

The fake-source policy tests use no Windows types, apart from the teardown-error mapping test's two
HRESULT constants. Native adapters supply frame count, first-frame device position, discontinuity
and timestamp-error facts, collection authority and a post-Listening drained-queue observation.
WASAPI alone translates flag bits and owns acquire/release calls; a Core Audio adapter must supply
equivalent facts and the same consent, cancellation and cleanup guarantees. WASAPI requests at least
100 ms of buffering for its 20 ms polling interval. The wire queue is sized from that buffer, room
for all of it drained in one pass plus three chunks, so a stall the buffer absorbs can't overflow
the queue instead. The adapter allocates scratch before Start, and checks the pinned device/format
before Start and after Stop rather than making allocating COM queries in the pump. Mid-stream
unplug/reconfiguration errors from GetBuffer or GetNextPacketSize, a device-invalidated result from
ReleaseBuffer or Stop, or a failed after-Stop check, discard the hold; its generation retires, so
the next hold can open. Any other ReleaseBuffer or Stop failure stays unconfirmed. The initialized
stream's format remains pinned; no reopen or reinterpretation is attempted.

The stop receipt still asserts physical release/join, and the matched wire packet count still
asserts ordered delivery, not lossless device time. Previously the native validator implicitly
required continuity after startup; it now certifies the shared lost-frame bound instead. The
brain receives no synthetic samples or new continuity flag and still waits for true stop before
decoding. A confirmed discarded receipt logs `held speech input ended`; an unconfirmed receipt
logs `held speech input failed`.

## The manifest

`kumochi_protocol::voice` is the only list of voice files. Each model file has an immutable
Hugging Face `resolve` URL at a pinned commit, its exact size and its SHA-256. Each native
library has its size and SHA-256. Only the GPU part unpacks anything: its libraries come out of one
pinned release archive (see [The natives archive](#the-natives-archive)).

```mermaid
flowchart LR
  M["kumochi_protocol::voice"] --> D["brain: download and verify"]
  M --> L["brain: check DLL hashes before loading"]
  M --> X["cargo xtask voice-assets link"]
```

Installed files live in `<local root>\<DATA_DIR>\models\<part>\<file>`. The local root is
`LOCALAPPDATA` in an ordinary release build, a legacy route until cut 8 moves it to the Known
Folder and not a way to isolate a run, and the override pair's local half or the Known Folder in
Gate and debug builds (see [architecture](architecture.md)). The part folders
are `speech-input`, `spoken-replies`, `spoken-replies-gpu` and `spoken-replies-multilingual`.
Speech input's native libraries ship beside `kumochid.exe`, and nothing downloads them. The GPU part's libraries sit in its own
folder beside its weights, and start-up counts them as part of its files.

## Download path

`brain::voice::download::Downloader` installs one part from the pinned manifest. Its caller
supplies the models folder under `platform::data_dir`. Construction makes no request, and
startup never resumes anything automatically. Its only caller is the installer's one fetch,
through the `download::Fetch` seam, which makes a `Downloader` for each fetch, so start-up builds
none. Installing, cancelling, removing and start-up are in [The installer](#the-installer).

Before touching the model folder or making a request, **Install** and **Retry setup** for
the Windows graphics card voice check `System32` for `msvcp140.dll`, `vcruntime140.dll`
and `vcruntime140_1.dll`. A missing file gives `VoiceRuntimeMissing`; an I/O error gives
`VoiceStorage`. This checks presence, not versions or exports. No DLL is loaded by the
check. Speech input, both CPU voices and the Mac skip it.

The downloader shares the platform TLS config factory but doesn't emit the account client's
trust diagnostics. Its separate HTTPS client uses no proxy, credentials, cookies, Referer or
compression, and `Accept-Encoding: identity`. The first URL and up to five redirects must use
port 443 without userinfo, on `huggingface.co` or a subdomain of `hf.co`; IP literals are refused.
The one other starting point is the GPU part's exact archive URL on `github.com`, and only a
redirect chain that started there may reach `release-assets.githubusercontent.com`.
Signed CDN queries never enter diagnostics.

Off Windows a trust refusal fails the download as `Transport`. Once roots load the downloader
builds. On Linux, which has no protected-path adapter, creating the protected model folder then
refuses with `Unsupported` before any request; the installer reports that platform limitation and
does not requeue the download.

Existing final files are size- and SHA-256-checked; a bad final is removed before any request.
Inspection retains delete access on that same handle, so only the file actually hashed can be
discarded; an invalid final with another hard-link name is refused before deletion.
Before changing any existing file, the entire attempt checks the physical local folder chain,
every final and every partial. Junctions, symbolic links, redirected ancestors and network paths
are refused without cleanup or writes through them. Writable partials must have one name and
stay open exclusively across hashing, resets and writes; publication renames that checked handle
into its held parent, without replacing an unexpected arrival. A folder that
gives anyone untrusted write, append or extended-attribute access to itself or, inheritably, to
what's made in it is refused when it's held for creation, before anything is made in it. A partial whose checks refuse it right after it's created, as one racing a change to
its folder, is removed through the handle that created and locked it; if another
holder has it locked, it stays. Read-only final hardlinks remain supported for the development
installer, with writers and rebinding excluded while held.
Both model constructors hold their checked parents and model files until the loaded engine is
destroyed. These storage guarantees are the platform adapter contract; model policy has no OS
conditionals. Intentional linked-folder relocation is not supported.
Without a protected-path adapter, model checks, installation and removal refuse without touching
the tree, even in tests that inject TLS roots. Unsupported storage refuses new removal intents
and leaves any existing removal pending, with no retry or claim that its files were deleted.
Installation opens or creates every needed partial before discarding any invalid final, so a
later acquisition refusal leaves the existing files intact.
It denies write sharing on the owned model root and part directory through partial acquisition,
including while empty. These directory guards then close before publication; the checked partial
handles stay held. The shared primitive's threat boundary still applies: medium-integrity code
running as this user can already change the brain, so it isn't defended against here.
The runtime voice and online-fetch diagnostics omit model paths and nested content, including
when the brain is formatted for debugging.
Drive-letter network mappings are refused before opening their root; local drives still pass
the existing held-chain ownership, permission and resolved-path checks.
Start-up inspects sizes through the same checked file handles. A refused path becomes the
existing `Failed` state with `VoiceModelPath`, including constructor failures reported by either
owner; Settings explains that the model folder must be an ordinary local folder. This is not the
restart-only `Unavailable` state: no model remains held after a path refusal.
Removal preflights and retains every model-tree entry before deleting any of them. An unsafe
descendant refuses the whole removal without deleting safe siblings; unrelated staging cleanup
retains its existing behavior.

Free space must cover the remaining bytes plus 10%, rounded up. An exclusively locked `.part`
is rehashed before a Range request. A valid 206 appends; 200 replaces the prefix. A bad range
or 416 restarts once. The manifest bounds the stream, even without Content-Length; a 200 with
a different length is rejected before reading its body. Only a complete hash match is synced
and atomically moved into place.

Cancellation, a short body, transport failure, 429, 5xx or a 30-second idle timeout keep the
partial for the next explicit attempt. Size and hash failures delete it. Cancellation also
interrupts prefix hashing, and is checked again once every partial is held, before a stopped
publish is unsealed, and before each invalid earlier final is removed. Connecting is bounded to
30 seconds; there is no total download deadline. Progress carries a phase: `Verifying` while
bytes already on disk are hashed, and `Downloading` from the first request. A phase change is sent at once; byte counts within a phase
are coalesced to at most four updates a second, so a part that's already whole never shows
`Downloading`. Tests use only injected loopback TLS fixtures.

### The natives archive

The GPU part's fetch first checks the twenty published libraries in place, each against its pinned
size and SHA-256, as a weight's final file is checked. When all twenty match, it fetches only the
weights. Otherwise it adds `GPU_NATIVE_ARCHIVE` (llama.cpp b12774's Windows Vulkan x64 zip) to its
two weights, so the archive shares their resume and verification, and the space check before the
first request counts the libraries' 75 MB too. After the fetch the brain treats the archive as
untrusted input:

1. It checks the archive's size and SHA-256 again, from the published file, before opening it.
2. It refuses an archive with duplicate entry names.
3. It reads only the entries whose whole name equals one of `GPU_NATIVE_FILES`. Any other entry,
   including a pinned name under a folder, `..` or a drive prefix, is never read or written.
4. Each pinned entry must be a file of its pinned size. Its data is read through a limit of the pin
   plus one byte into a fresh `.part` file, then checked for its exact length and SHA-256. A
   missing pin refuses the whole run.
5. Only when every pin has passed is the old set deleted and are the `.part` files published under
   their names. Each publish hands back the final's handle, kept until the set is whole. If one
   publish fails, what it left (its partial, or its final when the rename went through), the
   libraries this run published and every `.part` left are removed, each through its held handle,
   so a file that arrived at a name in between is never deleted. So the set is all or none within
   one run. A crash partway through publishing can still
   leave a partial set: start-up doesn't count it whole, and the worker that loads the libraries
   must verify all twenty itself before it loads any.

The archive is deleted when extraction succeeds and when it fails, a cancel or a full disk during
extraction included, so the next attempt downloads it again. A fetch that finds the set whole
deletes an archive a crash left behind. Start-up counts the part whole only when its weights and
all twenty libraries have their pinned sizes.

## Spoken replies

`brain::voice::tts` turns text into mono PCM with Phonon 31M (Q8) and the Juniper voice. Phonon makes
24 kHz; each Speak names the output device's rate, and every frame is resampled to it.
One thread, `voice-tts`, owns the model and every open stream. The handle never waits on it.

```mermaid
flowchart LR
  C["caller (PR 7)"] -->|"load / unload / try_speak / cancel"| H["TtsHandle"]
  H -->|"state + condvar"| O["voice-tts owner"]
  H -->|"generation (watch)"| O
  O -->|"per-Speak bounded channel"| C
  O --> P["Phonon SpeechStream"]
```

- **Load:** one load at a time from `models\spoken-replies`, CPU and Q8 weights, seed 42, then a
  short warm-up. A failed load leaves voice output unloaded; nothing retries on its own. Loads
  and unloads carry an ask and are reported the way speech input's are (see
  [Load asks](#load-asks)).
- **A Speak during a load** waits for it, as the one waiting request: it's spoken if the load
  succeeds and gets `NotLoaded` if the load fails. Unload rejects it, and a cancel makes it stale.
  A stale waiting Speak is replaced unanswered by the next one, so a cancel never leaves TTS busy;
  only a waiting Speak of the current generation makes `try_speak` answer busy.
- **Speak:** text is non-empty, NUL-free and at most 1,024 bytes. Each frame is resampled, gets a
  fixed +5.5 dB gain, and is clipped and converted to `i16`. A NaN or infinity fails the segment,
  and so does passing 30 seconds at the Speak's rate. `Done` carries the total sample count at
  that rate.
- **Cancel:** `cancel` moves a generation. The owner checks it before and after each frame, and
  while it waits for room in a full output channel, so it never blocks on a slow consumer.
  Returning drops Phonon's stream, which stops and joins its two workers on the owner thread.
  Dropping the receiver has the same effect. Each Speak has its own channel: on cancel the caller
  drops that receiver, so no old-generation event reaches the next Speak.
- **Unload and shutdown** are state, not queued commands, so a full queue can't hold them up.
  An unload of the wanted ask also cancels and rejects a waiting Speak with `NotLoaded`. Load and warm-up can't be
  interrupted inside Phonon; unload and shutdown take effect when they return.
- **Threads:** xn runs its operators on its own process-wide pool. Voice sizes it to 8 with
  `xn::threadpool::start_pool_with` and checks the width before any inference. It never calls
  `xn::set_num_threads`, which writes the process environment. A pool that comes up short or
  loses a worker keeps voice output unavailable for the rest of the process. The pool's seven
  workers live as long as the process; unload frees the model, not them.
- **Memory:** xn-gemm keeps packed copies of the model's weights on each compute thread, up to
  256 MiB in all, and never clears them. `platform::skip_packed_weights` turns that off on the Mac,
  once, before the pool starts. After 60 sentences the measuring process then held 242 and 253 MiB
  instead of 459 and 494, at 6.3 and 7.0 times real time instead of 7.5 and 7.9. That was an M2 Max
  busy with other builds, with the signed Dev build's profile, two runs each; the release build and
  smaller Macs aren't measured. Unloading the voice gave back at most 38 MiB either way, because the
  system allocator keeps what Phonon frees. Windows keeps the cache only because it hasn't been
  measured there.
- **Environment:** Kumochi never reads, sets or unsets the process environment for voice. Its
  dependencies read five nonsecret numeric tuning variables themselves: `XN_SPIN_BUDGET`,
  `XN_Q8_REPACK` (xn), `GEMM_PACKED_LHS_CACHE`, `GEMM_PACKED_LHS_CACHE_MB` (xn-gemm) and
  `TOKENIZERS_PARALLELISM` (tokenizers). That's a granted exception until upstream takes explicit
  configuration. Nothing else is allowed: no network, no model hub or cache, and no other app's
  tokens or config.
- **Worker threads:** the vendored `ptts` 0.6.0 patch uses fallible thread creation for the
  decoder and backbone (and the single-worker inline path). The stream owns each worker as
  soon as it starts. If the next worker cannot start, the failed spawn drops its captured
  channel ends, then the partial stream closes PCM output and joins the decoder before
  returning an error. No worker is detached on this path. Warm-up failures map to `TtsError::Load`;
  request failures map to `TtsError::Synthesis`, without dependency error text. The owner can
  accept a later Speak or unload normally. This does not change xn's permanent-pool guard.
- **Logs:** the `ptts`, `xn`, `xn_gemm` and `tokenizers` targets are off at every level, since
  their messages can carry paths or text. Errors map to content-free `TtsError` values.

### Spanish, French and Brazilian Portuguese

Phonon speaks only English. `VoicePart::speaking` is the one place that says which part's CPU voice
speaks a language, and a run speaks only while that part is ready. The person chooses the language in
[Settings](settings.md), and a change applies from the next answer: the coordinator gives a run its
language with its right to speak, before its first words. For the other three it's
Supertonic 3, which Settings offers on Windows x64 and in an arm64 debug Dev build on the Mac.

The brain offers that voice only in an app that carries the two speech libraries
(`has_speech_libraries` in `platform::native_workers`): beside `kumochid.exe` on Windows, in the brain
helper's `Contents/Frameworks` on the Mac. It looks only for the files; the worker checks them at each
load. While the voice isn't offered, a saved language that needs it counts as English and stays saved,
so it speaks again once the voice is back (`Installer::spoken`, and `Settings::spoken_part` in the
shell).

`voice::supertonic` keeps the voice in a [speech worker](#the-speech-worker) of its own, beside
speech input's, in a job of its own (`platform::voice_job`), which Windows limits to one process and
[the Mac can't](processes.md). `voice::resident` owns that worker and the GPU voice's in the
same way: one task loads the voice, shows it while it can speak, and reports it gone only once its
job is empty and the worker was seen to exit. Windows stops counting a process in a job before it closes
the files the process holds, so an empty job alone let a removal start too early and fail. An exit
nobody saw, even one from a start that failed, leaves the part `Unavailable` until a restart. That
answer always comes: ending the job waits at most 5 s, and the supervisor gets 10 s after that.

- **A Speak** still goes through the `voice-tts` thread, whether or not Phonon is loaded. Its numbers
  are spelled out in the reply's language, then it's cut into pieces of at most 160 bytes [guess], at a
  clause where there is one. Each piece is made whole and can begin with half a second of
  near silence. Only on the first spoken piece of each Speak, before resampling, keep 50 ms
  before the first sample whose magnitude exceeds 98 out of 32,768 and skip anything earlier.
  Keep the whole piece if none does. Later pieces and the ends of all pieces stay intact.
- **Cancel** lets go of the piece being made at once, but the worker finishes it: the next Speak
  waits for that, up to one piece.
- **Which voice.** Each Speak carries the voice, taken only once its install is recorded, as the GPU
  voice's is. A voice retired after that is sent nothing more, and the pump forwards no more of its
  audio, even what was already made. Play speaks its sample in the saved language, with that
  language's voice.
- **A failure** to speak some words fails their segment. A lost worker, or one that answers without
  a voice, retires the voice, and the installer reloads it once. No other voice takes over.
- **Reinstalling** waits for the old worker's exit, since it holds its model files.

### Segments and the reply

A spoken run has two pure parts. Neither does any I/O; the coordinator's `speech` module wires them in (see **A spoken run** below).

**`voice::segment`** cuts the run's streamed answer into sentences:
- A segment ends at `.`, `!` or `?` followed by whitespace. Past 120 characters, `,`, `;` or `:` followed by whitespace also ends one.
- Past 240 characters the segment is cut at its last whitespace, or on a character boundary inside one long token.
- A mark at the end of a delta waits for the next character, so `3.` then `5` stays `3.5`.
- A step's `say` first ends the text before it, so speech keeps the answer's order.
- A closed text item ends the text before it too: the engine's `TextClosed` flushes the tail,
  even without sentence punctuation. Anthropic key, Claude Code and Responses emit
  `TextClosed`, so a preamble and a reply after a silent tool call are separate segments.
  A tool start alone ends nothing, because text can still stream into a block that stays open
  beside the call.
- The producer's close flushes the tail once. Whitespace on its own is never spoken.

**`voice::reply`** holds one run's speech: its segments, the one TTS is making, the audio the shell holds unplayed, and finality.

```mermaid
stateDiagram-v2
  [*] --> Open: Queued
  Open --> Last: TTS done or failed (final chunk sent)
  Open --> Dropped: its scene failed
  Last --> Played: SegmentPlayed with the total
  Last --> Dropped: its scene failed
```

- **The window.** At most one Speak is out at a time. A new one goes out only while the unplayed audio is under 20 s and at most two segments lie beyond the playing one.
- **Credit.** The pump forwards audio only on credit. `SpeechProgress` gives credit back as it plays, so a 30 s segment streams through the 20 s window.
- **Queued output.** Ordered retirement
  refunds the synthesis window even for unheard samples. Only the separate heard prefix updates
  history; duplicate retirement and a producer-side drop cannot refund the same samples twice.
  The device callback reserves presentation evidence before copying stamped speech. If the receipt
  ring or the worker's presentation timeline backs up, output is silent until there is room, and
  the next callback resumes at the same device frame. Stop retains its existing cutoff and
  conservative heard cursor. It fences copying immediately and the callback's fade and physical
  quiet acknowledgement do not depend on presentation-ring space.
- **One sentence ahead.** On a Conducted pair a speech-start step waits for its sentence in
  every spoken language. Once TTS finishes a step successfully, while some of its sound is
  still unretired, the brain can make the very next committed speech-start sentence. The
  same voice and window apply. A reservation, plain text, a failed or empty step and an
  already retired step don't start this work.
- **Speech-start admission.** Only an Allow for that run, output and segment releases
  samples. Before it, the pump can hold one event plus the ordinary bounded TTS channel.
  Nothing is forwarded, charged to the window or counted as heard. A failure or closed
  stream ends an empty segment without waiting for Allow. If samples came first, the
  failure follows them in order, as in an ordinary Speak. If the Supertonic worker retires
  before Allow or permission takes longer than one maximum segment (30 s), the pump drops
  the early job but keeps the text. Allow starts one ordinary Speak with the current
  resident of that voice. Discard or cancellation drops both. An early decision sticks
  to its announced segment; a duplicate cannot dispatch it again. Discard still owes the ordered
  final. A closed reply waiting only on eligibility invalidates its drain timer; resolving that
  wait immediately checks completion or resumes ordinary drain. The shell's narration
  adapter sends the eligibility decision. Every decision the shell sends is acknowledged once:
  a revoke acknowledges each latched decision it leaves untaken, and a decision for a run this
  connection started and already released is acknowledged when it names the registered output
  and a bounded segment. Any other decision for an unknown run stays stale.
  Authoritative whole-scene removal cancels only its queued Speech assignments, settling their
  existing decisions and ordered finals without stopping other narration.
- **Chunks.** Audio goes out as it's made, in chunks of at most 100 ms. Every queued segment ends with one empty chunk whose `last` carries the samples sent. TTS reaching `Done`, a failure, a zero-output segment and a failed scene all end a segment that way. Final chunks go out in segment order, so a dropped segment's waits for every earlier one's.
- **Finality.** The producer must be closed and synthesis idle. Queued output waits for worker finals, even for a scene failure that already refunded synthesis debt. After revoke it waits for confirmed `SpeechStopped`.
- **Revoke.** A revoke stops the run's speech for good, and nothing more goes out for the run, a later scene failure included. A Stop from the shell isn't told back to it; any revoke from the brain sends `SpeechRevoked`. A new output-device generation mid-run revokes too: the text stays, and nothing is replayed at the new rate.
- **Refused reports.** A report that can't be true is refused: an unknown segment, one out of order, a total that isn't the samples sent, or a false quiet answer or cursor. Legacy reports ignore dropped segments; queued receipts still account for their actual heard prefix.
- **The stall timer.** Every move of a draining run re-arms it, under a new epoch, and only the latest epoch counts. A repeated or backward progress report, or a scene failure that drops nothing, doesn't re-arm it.
- **Heard point.** It's the furthest played sample, with the answer's byte offset where heard speech ends. A text segment counts as heard to its end only when TTS finished it and all of it played, including by a quiet cursor at its total; one TTS failed counts only to its start. The quiet answer is the last word: later progress and played reports don't move the point.
- **The delivered range.** A line break ends a segment, as does a sentence boundary or the existing length cut. The coordinator counts reply bytes on their delivery path, including paragraph breaks and unspoken text written in for a drawing's say. The segment's range is mapped to those bytes when it is cut. `ReplySegment` uses the same end as a fully heard segment; a partly heard segment uses the start. The hints do not govern audio.
- **Silent drawing text.** A successful drawing receipt that carries its line as text rather than
  assigning it a speech segment may send `ReplyUnsegmented` immediately afterward if queued speech
  hints are open. The hint names the delivered byte range without reserving a segment, changing
  the heard offset, or advancing reveal. It waits behind the same writes as the text.
- **The stored point.** When the run is released (its outcome stored and the shell quiet, or gone), the brain writes the point to the run's row: segment, sample, and the byte offset into the run's answer text. The write is an UPDATE that only moves the point forward and never touches an active or deleted run. It's best effort, and NULL means unknown:
  - a run that played nothing, or whose store write failed, keeps NULL, because its stored text may lack what was heard;
  - a withdrawn attempt that discards delivered reply text leaves NULL; the live offsets still count that prefix, but history no longer does. Discarding only text that had not reached the delivery path does not invalidate the point;
  - a run the store gave up on, or whose thread was deleted, has no point;
  - after a disconnect or Quit, the point is the last one received;
  - a failed write leaves NULL too, and nothing answers it.

The authenticated Plain/Esc test drives the fake device while Presence takes run and drawing
events. A test-only witness on that exact route tells the test when the worker settles 480
contiguous source samples. After real Brain data credit exhaustion, a final identifiable
48-sample block must also settle before the pump hands over the device. Zero-length callbacks
keep the device live without advancing source while the worker settles the last anchor.
Presence presses Esc without another callback after handoff. Because 528 samples are below
the live retirement batch, the test checks the exact Brain retirement and quiet cursor after
Stop rather than waiting for a wire receipt before Esc.

### The pump and the resampler

**`voice::pump`** is the brain's one reader of TTS. It holds the current Speak's receiver and
forwards audio only while the run's reply has granted credit, so a full channel parks the TTS
thread, never the core loop.

```mermaid
flowchart LR
  R["Reply (credit)"] -->|"credit / cancel / revoke"| P["Pump"]
  P -->|"try_speak (rate)"| T["voice-tts owner"]
  T -->|"Pcm / Done / Failed, 4 deep"| P
  P -->|"next() on credit"| L["core loop"]
```

- **One run at a time.** Only a Speak picks the run: a Speak for another run stops the held one and
  starts over at zero credit. Credit for a run the pump doesn't serve is ignored, so a late grant
  from a replaced run can't take the pump back.
- **Credit** is samples granted minus samples forwarded. A TTS event may overshoot it; at zero, the
  next audio waits, read ahead as the one held event. `Done`, a failure and a closed stream need no
  credit, so a full window never hides a segment's end, but none passes audio still waiting.
  `next` is cancel-safe.
- **Cancel** stops the current Speak, drops any held event and keeps the run's credit for its next
  one. **Revoke** does the same and zeroes the credit. The reply, not the pump, keeps a revoked run
  silent for good.
- **A stream that closes without `Done`**, including a Speak TTS was too busy to take, comes back as
  a `Synthesis` failure for its segment.

**`voice::resample`** converts a stream between any two rates with a Blackman-windowed sinc:
16 zero crossings a side, a 128-point-per-crossing table interpolated linearly, and a cutoff at
19/20 of the lower rate's Nyquist.
- Each output sits at its exact rational position in the input, so lengths and timing never
  drift: n inputs make ceil(n * to / from) outputs, however the input is cut into frames.
- It waits for the input it needs on both sides, so there's no delay to trim. `finish` pads with
  silence and flushes the tail.
- Equal rates pass the audio through untouched.
- Per-frame cost on the reference machine is in the PR (the pump around it, 24 kHz to 48 kHz).

### A spoken run

Kumochi's shell plays replies only on a registered queued pair. The brain admits speech when its voice is
`Ready` and Talk-back is on. Kumochi's shell never announces output on a Legacy session, so
its text and steps run without audio. The brain still installs a Legacy `AudioOutput` for wire
compatibility ([ipc.md](ipc.md)).

```mermaid
sequenceDiagram
  participant E as engine
  participant C as coordinator (Reply)
  participant L as core loop (Pump)
  participant S as shell
  E->>C: TextDelta
  C->>S: AssistantText, SegmentQueued
  C->>L: Speak, Credit
  L->>C: Tts (audio, done, failed)
  C->>S: SpeechPcm ... final chunk
  S->>C: SpeechRetired
  C->>C: final? end Done
```

- **Feeding the reply.** The brain reserves a drawing step's optional speech segment before
  writing the step. It announces a reserved segment only after the corresponding live step
  commits, behind its scene frame on the same FIFO. The producer stamps the live commit with
  the exact announced output generation and segment only for speech-start steps. Revocation
  after reservation leaves no promise; a stopped but unrevoked producer still announces the
  segment and owes an empty final. Narrated `now`/`after` steps and ordinary text are `Plain`.
  A successful step receipt puts its nonblank `say` ahead of later text in the live reply and
  in the current attempt's unflushed buffer, even if the scene retired before the receipt. The
  reserved segment carries that text range, so it reveals the same line when its sound starts,
  or Chat reveals it without audio on failure. Chat history reads the saved reply; neither a
  speech receipt nor replaying a drawing adds another line.
- **A closed text item behind held text.** While a step's write holds the run's text, a
  `TextClosed` travels behind it on the same queue: it closes the held text of its own
  attempt, or waits as an empty closed entry even at the queue limit. Text after it starts a
  new entry. The receipt releases the text with its paragraph breaks and flushes a spoken
  tail. If Stop or shell loss ends the run first, settlement keeps the accepted text and its
  paragraph breaks in history without sending late chat, speech or a pending `say`. A stale
  attempt's close is dropped with its text.
- **What history keeps of says.** A committed say is stored as assistant narration with its call
  identity if it has one. Requests that can read the turn replay the text even if the call's arguments
  weren't kept or the call can't replay. A clean draw-only round ends with those says as its
  closing words (runs.md, "The tool loop").
- **Drawing timing.** The presenter doesn't estimate narration time for any step, assigned or
  not. A queued pair declares its narration when it registers. A Plain pair has no conductor, so
  a speech-start step's `say` is announced there as an ordinary `Plain` segment with no speech
  promise, and the step keeps its authored timing.
- **Sending text to the shell isn't paced to speech.** The brain sends ordinary reply text as it streams. Text
  behind a drawing step waits for that step. A direct route's response after a reported tool
  error waits for a tool call or the response's end. It bypasses speech if it becomes a repair
  note or is retained after a failure. With Talk-back on, the shell can receive a whole answer
  before playback starts and still reveal it a sentence at a time (`shell-core::runs::pacing`).
- **The narration log line.** A spoken run logs one `narration` line at info for each mark, with
  the run, a `kind` and, for a sentence, its segment, and never text; the line's own time says
  when. `text` is the first reply text sent to the shell and each release of text a drawing
  step held, `closed` is the provider closing a text item (`TextClosed`), and `sentence` is a
  sentence handed to TTS (its Speak). A run without speech logs none.
- **The pump** is owned by the core loop. With a full data queue it can still settle an
  unreleased sentence or time out, but never forward samples. With no pump, a Speak fails
  as if TTS weren't loaded, and the run's remaining segments end empty.
- **First PCM, conducted output only.** On a pair registered as `Conducted`, the pump times one
  dispatched Speak, including plain text, from dispatch to its first nonempty PCM or terminal.
  The pump reads the registered narration at each Speak, so a pump loaded after the pair
  registered times the same way, and losing the shell drops back to untimed. Queued segments have no timer.
  The provisional deadline is five seconds. A dev-profile probe on a Windows development build of
  main d7997fd6 observed a p95 of 83.4 ms over 30 samples from dispatch to first nonempty PCM.
  At expiry the pump checks the receiver even if the data pipe has no room. A ready event keeps
  its normal credit and order; an unfinished send does not delay expiry. Silence at expiry fences
  the dispatch even if unload already moved its TTS generation, and ends the reply's remaining
  narration with ordered empty finals. Earlier audio and the text reply continue.
  An empty final releases its own picture to authored timing without claiming it was heard.
  This fences late output but does not interrupt a blocked native call. Both Windows shells
  prepare `Conducted` when they draw, so conducted output is on.
- **Draining.** When the engine finishes, the reply closes. The run ends `done` only once its
  speech is final, so it can sit finished with its speech still playing; see
  [runs.md](runs.md#draining-a-spoken-run).
- **A device change** (a new `AudioOutput` generation) revokes the current run's speech. The run
  goes on as text and ends `done` once the shell's `SpeechStopped` comes back.
- **A withdrawal** (`AudioOutputUnavailable` for the generation in use) clears the connection's
  output, so later runs get no reply, and revokes the current run's speech the same way.

## The installer

`brain::voice::installer::Installer` holds one entry per part: what `config.toml` says about it
(absent, installed or removing), its phase, its current token, and how many automatic reloads it
has left. It does no I/O. Each method returns the effects the runtime carries out: start the
fetch, cancel it, load, unload, delete a part's folder, or queue the Activate or `RemoveDone`
write. Tokens come from one counter, and every completion comes back with the token it started
with: a fetch's result, a handle's report (the token is its ask), a write's result or a delete's.
A completion for any other token than the part's current one changes nothing, except while a
removal holds or drains it (see [Remove](#remove)).

Windows starts voice after the removal sweep, under kernel containment. `start_speech` starts
the supervisor and input thread independently of spoken replies, and `start_replies` starts
Phonon's thread in the brain, which needs no worker process. Each handle travels with its
own report receiver to `Brain::attach_voice`. It starts one installer and orders the receivers
as `VoicePart::ALL`: speech input, spoken replies, GPU, multilingual. Reconnecting drains
pending reports into the same installer before the opening view.

The Mac app starts voice once the [helpers gate](processes.md#the-helpers-lock) opens, which can be
after chat starts. It brings spoken replies: English in every build, and the other languages where
[their worker is admitted](#the-speech-worker). Speech input stays off. A drawing
replay starts no voice. One channel belongs to the brain for that start. Its connected loop takes
speech input and Supertonic's owner, each with its reports and either of them absent, and adds
English spoken replies through the same `start_replies` as Windows. The GPU voice stays absent. A
closed channel leaves voice absent.
The brain sends the current removal list and a profile lock loan to the blocking pool. It derives
the models folder once from that loan for deletion, inspection, downloads and loads. It keeps
serving while the checks run. A failed profile folder check or
a panic during preparation leaves voice absent until Kumochi restarts. Release builds
abort on panic.
Otherwise the brain queues `RemoveDone` for the folders gone, starts the same installer with
the current settings and sends the usual `Voice` view to an open shell. An erase fence pauses
the handoff. A recorded or possibly recorded erase cancels queued work before the final reply,
as quit does. A running sweep keeps its loan even past pair EOF. The shell waits for the old
brain's confirmed exit before starting a replacement. If the shell has to end a slow brain,
the next start finishes the interrupted sweep from the saved removal list.

At startup, without network access:

1. A missing `SttHandle` or `TtsHandle` shows `VoiceUnavailable` for the session, not `Loading`.
   The pump owns the `TtsHandle`; the GPU and multilingual voices need it too. A started owner
   whose model fails to load instead reports a load failure.
2. For each available, installed part, complete manifest sizes allow a load, except that Hold
   to talk off leaves speech input unloaded. Missing or short files give
   `Failed { VoiceCorrupt, installed: true }`.
   On both Windows and Mac, install and repair check size and SHA-256. Every load of Parakeet
   and Supertonic checks them again: at start, after an install, on the hold that follows an idle
   unload or turning Hold to talk back on, and on the reload after a lost worker. The worker
   hashes the part's files through the handles it then keeps until unload, before the model
   reader gets their paths. A file that misses its pin gives `Failed { VoiceCorrupt }`, with
   `installed` as recorded, and is left in place; Retry replaces it. On Windows those handles
   deny writers until unload. On the Mac a descriptor holds a file, not its name, so
   `platform::model_files`' shortcut stays: this user could rewrite the held file, or swap a
   checked name before the reader opens it. English spoken replies (Phonon) are checked at
   install and repair only: a file of the right size changed later still reaches its reader.
3. For a part with a handle, a failed removal shows `Failed { VoiceStorage, installed: false }`.
   Once the folder is gone, the part shows `NotInstalled` while `RemoveDone` is in flight and
   stays removing until that write commits. A failed write also shows `VoiceStorage`. Without
   a handle the part shows `VoiceUnavailable` instead. The next install, removal or startup
   retries the cleanup (see [Remove](#remove)).

```mermaid
stateDiagram-v2
  [*] --> Loading: installed, sizes match
  [*] --> Failed: corrupt, no handle, or delete failed
  [*] --> NotInstalled
  Loading --> Ready: Loaded
  Loading --> Failed: Failed, Corrupt, Discarded or Unloaded
  Loading --> Unloaded: NoRoom
  Ready --> Unloaded: NoRoom
  Unloaded --> Loading: the next reply
  Loading --> Loading: Lost, first time
  Ready --> Loading: Lost, first time
  Ready --> Failed: Lost again
  Loading --> Failed: Lost again
```

A loss of the current model, whether idle or during a decode, starts one automatic reload with a
new ask; a second loss is `Failed { VoiceLoad }`. The allowance is one per install, and one per
session for a part loaded at start. A late report for an older ask, such as a loss from a worker
the reload replaced, is dropped. `installed` in every `Failed` comes from one place: the part is
durably installed.

`NoRoom` is the GPU voice's alone: the graphics card was too full to load it, or filled up while it
was quiet. The part is `Unloaded`, not failed, and Settings says it's waiting for graphics memory. A
fresh install is still recorded. The first Speak of each reply asks for it again. An automatic reload
refused this way is given back.

### Install and cancel

`InstallVoice` and `CancelVoiceInstall` write nothing themselves. Each is answered accepted, in
queue order, with the current settings, and progress follows as `Voice`.

1. An install of a part that isn't installed, or that failed, takes a new token and fetches. One
   fetch runs at a time, so an install while another fetch runs, even a cancelled one that hasn't
   ended yet, shows `Verifying` and waits its turn. For speech input, Supertonic and GPU voice
   it also waits for the cancelled load's terminal report that the files are free.
2. The fetch shows `Verifying` while it hashes files already on disk, and
   `Downloading { done, total }` once it requests bytes. A failed fetch is `Failed` with its key
   (including `VoiceNoSpace`, `VoiceDownload`, `VoiceCorrupt`, `VoiceRuntimeMissing` or
   `VoiceStorage`), and nothing is written to settings.
3. A fetched part loads. A load that fails, or a fresh install lost twice while loading, is
   `Failed { VoiceLoad, installed: false }`, with nothing written. A load that finds a file
   changed since the fetch is `Failed { VoiceCorrupt, installed: false }`.
4. A loaded part stays `Loading` while the Activate write adds it to `installed`. The first
   spoken replies install turns `talk_back` on in the same write, unless the file already has a
   `talk_back` key, so a choice made during the install wins. The part is `Ready` only once the
   write commits. A refused write unloads it: `Failed { SettingsRefused, installed: false }`.
   A loss during the write waits for it: a refused write still fails, and a committed one
   reloads.
5. A retry of an installed part (`Failed` with `installed: true`) fetches, which re-hashes its
   files, then loads, and is `Ready` with no write.

Cancel sends every install that's waiting, fetching or loading back to where it was, with its
files kept, so the next install resumes. A cancelled load's late success is dropped and sends
nothing, because the handle already freed it. Cancel takes effect on receipt even if a settings
write is still active. It supersedes older queued installs and manual speech-input loads.
Replies keep their original order; a newer Install or manual Load can still start. A
commit in flight isn't cancelled, and neither is a removal. An install during a removal starts
once the removal finishes, unless Cancel drops the deferred install. Installs keep going while
no shell is connected. Quit tells the running fetch to stop and starts no other, so an install
still waiting never downloads; a commit already queued still lands. A model lost after Quit
fails instead of reloading.

```mermaid
stateDiagram-v2
  NotInstalled --> Verifying: InstallVoice
  Failed --> Verifying: InstallVoice
  Verifying --> Downloading: bytes requested
  Verifying --> Loading: fetched
  Downloading --> Loading: fetched
  Verifying --> Failed: fetch failed
  Downloading --> Failed: fetch failed
  Loading --> Ready: loaded and written
  Loading --> Failed: load failed or write refused
  Verifying --> NotInstalled: cancel
  Downloading --> NotInstalled: cancel
  Loading --> NotInstalled: cancel before the write
```

### Remove

`RemoveVoice`'s one answer is its removal intent's write, which moves the part from `installed`
to `removing`. The write takes the op's place in the queue, so it stays in order with other
changes. An Activate that reaches the front after the intent committed isn't written, so it
can't put the part back in `installed`; one behind a refused intent is written as usual.

1. Nothing else happens before the intent commits. The part keeps its phase, model, fetch and
   view, and runs still speak. A refused intent is the op's refused answer and changes nothing:
   what came for the part meanwhile (a fetch's end, a load's report or the Activate's result) is
   held, then applied in order.
2. Once it commits, the answer or Play sample that needs the part stops speaking, and an answer's
   text goes on. It's the one that speaks with that voice, or in a language spoken only while that
   voice is installed. The brain sends `SpeechRevoked`, as for an output device that goes away,
   because the shell may already hold seconds of audio that unloading the model can't take back.
   Then the part shows `NotInstalled` and drains: its fetch is cancelled and every
   load it started is unloaded. That includes work an earlier cancel or refused Activate already
   let go of, because a cancel changes the token, not what's running. The drain ends once the
   part's fetch has ended and each of those loads has its report that the model is gone
   (`Unloaded`, `Discarded`, `Failed`, `NoRoom` or `Lost`). A `Loaded` doesn't count, and nothing
   reloads.
3. The part's folder is deleted on a blocking task, with the held folders and the reparse-point
   rule start-up uses (see [settings](settings.md#config-keys)). A folder already gone counts as
   deleted.
4. The `RemoveDone` write takes the part out of `removing`.

A failed delete or `RemoveDone` leaves `removing` set and the part
`Failed { VoiceStorage, installed: false }`. The next `InstallVoice` or `RemoveVoice` of the
part is answered accepted and retries the same delete and write, with no second intent; an
install fetches only once `RemoveDone` commits. An install that waited for a failed delete is
dropped. `RemoveVoice` of a part with nothing installed and no folder is refused with
`Error(VoiceUnavailable)`, and one during a removal is answered accepted. Either way a queued
install of the part is dropped. Cancel doesn't stop a removal. Quit lets a queued intent land like
any other change and stops the removal there, and start-up finishes it from the file.

```mermaid
stateDiagram-v2
  Part --> Part: RemoveVoice, intent refused
  Part --> Draining: intent committed
  Draining --> Deleting: fetch ended, model gone
  Deleting --> Clearing: folder gone
  Deleting --> Cleanup: delete failed
  Clearing --> NotInstalled: RemoveDone committed
  Clearing --> Cleanup: RemoveDone failed
  Cleanup --> Deleting: InstallVoice or RemoveVoice
```

The brain sends `ControlToShell::Voice` with the CPU parts' `PartState` once per connection, after
`Account` and before `Scenes`, and again on each change. Reports that came while no shell was
connected are applied first, so the view is current. Settings → Voice shows each part's state
and routes explicit Install or Retry requests to this installer. `VoiceView.gpu` carries
the GPU part's state and two separate conditions: `setup`, Windows x64 with a card of at least 2 GiB plus 256 MiB, and `files`, whether anything of it is on disk. So a
card since taken out, or a cancelled first install, leaves files to remove but no download the computer
can't use. It is empty when neither holds.

### Model files on macOS

`kumochi-storage` exports the shared model operations on macOS. Its
`platform/macos/anchored_models.rs` resolves Application Support and passes that anchor to the
primitives in `models.rs`. The brain's macOS facade forwards all sixteen model operations to them
(OSC-1509), so model downloads, loads and removals on the Mac go through this anchor.
A build with storage's test support never falls back to Application Support for the model anchor:
until a test sets one, finding the anchor refuses `Io`. A fixture anchor that shares a folder with
the real Support folder is refused, comparing each folder by device and inode, since an APFS
firmlink gives one folder two resolved names. Windows guards held names by refusing to share them. A POSIX descriptor holds an object,
not its name, so the Mac guarantee comes from somewhere else:

- **One private anchor.** Every path must be below the Support anchor that `admit_support`
  admits. Each folder below it must be this user's, mode 0700, with no ACL at all, on the anchor's
  volume. Each call walks again from `/`: the anchor as `admit_support` admits it, then each
  entry below it is looked at without following it, and its type, owner, links and volume are
  checked before it's opened. Its ACL is checked after. A placeholder is refused only as that
  look sees it, so the anchor must be outside file providers.
- **One lock owner.** A partial is created only with `O_EXCL` at 0600. A creator that loses
  the lock never retries to delete the winner's file. Only the lock holder may remove a refused
  creation, while it still has one link and the name still gives it. `PartialFile` keeps the
  original descriptor locked through resume, publication or discard, including rollback and
  flushes. It unlocks before closing so an inherited copy can't prolong the lock on normal
  release. If unlocking fails, the failure is logged by its kind and release depends on the last
  close. Storage's `UnlockOnDrop` is this rule's one owner for the partial and the Mac's admitted
  locks; the brain's session and Claude Code locks share its own copy, since storage's locks build
  only for the Mac and Windows.
- **Sealed finals.** `seal_and_publish` seals the partial (0400 for a model, 0500 for a staged native
  library) and flushes it, so its bytes and seal are durable before it's visible, then renames it
  with `RENAME_EXCL`, so an arrival at the final name is kept. It then flushes the folder and the
  file, whose full flush also empties the drive's cache. A failed rename puts the partial back at
  0600 only when its name still gives it with one link and the final name is shown not to;
  otherwise it stays sealed. Before the rename it opens a read handle through the `.part` name and
  checks it is the partial; that handle is the final's, so nothing at the public name is opened.
  Every partial's name ends `.part` and no final's does, ignoring ASCII
  case. So `open_private_write` opens a sealed `.part` file, a publish stopped
  between seal and rename, read-only and locked, and `resume_private_write` unseals it later,
  adding a checked writer for the same file without transferring the lock.
  `open_sealed` accepts only the exact sealed mode with one link.
- **Two-pass removal.** `remove_private_tree` checks the whole tree before it unlinks anything:
  private folders, files this user owns with one name and no ACL, one volume, within 32 levels and
  65,536 entries. A file's permission bits don't matter here, since the private folder governs its
  deletion, so Finder's 0644 `.DS_Store` doesn't hold an erase back. It then deletes leaves first,
  rechecking each name against the first pass's device, inode and file kind before unlinking it.
  Even a same-kind, same-size replacement between passes survives and stops removal. The last step flushes
  the folder above. A missing part folder counts as removed only if its parent chain passes
  inspection and the parent folder flush succeeds. `remove_private_file` runs the same two passes
  on one file in a private folder and refuses a folder; `remove_private_tree` refuses a file.

`hold_model_chain` holds the folders the model calls work in: `hold_chain` on Windows and the
anchored private chain on the Mac. `keep_model_final` keeps a final that hashed valid: it does nothing on Windows, where
the held handle guards the name; the Mac forward re-checks the seal and the name and redoes the
folder and file flush. `discard_model` takes a final file and `discard_model_partial` consumes a
partial's owner; on the Mac both check the held parent, the name and the file's identity before
deleting. `remove_model_file` deletes one model file and refuses a folder, and `remove_model_tree`
deletes a folder and refuses a file, on both platforms. So the brain's `remove_model_entry` picks
by kind for every model name it removes: the erase's entries, the models and logs folders, and a
voice part's Remove. A leftover file in a kept part, such as an unfinished `.part`, goes as a file,
and a file where a part's folder belongs goes too, so Remove never stays refused over it. `model_free_space` measures the held models
folder: by path on Windows, through the descriptor (`fstatfs`) on the Mac. The Mac refuses a
hard-linked final. A sealed `.part` left by a stopped publish opens read-only and
locked in the installer's preflight, and `resume_model_write` unseals it only after every final
and partial is checked and every missing partial is created. So a refusal in the preflight or
while acquiring partials unseals nothing, though a partial it just created stays. A resume that
fails after its unseal, or a later one that fails, can leave a partial at 0600: still private,
its bytes unchanged.

### One partial owner

Both adapters hand out a partial as `kumochi_storage::PartialFile`, one type in
`crates/storage/src/platform/partial.rs`. It takes the lock once and releases it before its close. It
exposes `Read`, `Seek`, `Write`, `len`, `set_len` and `sync_all`, never the raw descriptor, so
nothing can copy it. `crates/storage/src/platform/partial/conformance.rs` checks each row below, and for
discards that the held partial is deleted. Windows runs it in CI. On the Mac, the operations case
runs on a temporary file and the rest are native. That a Mac discard refuses a replaced name is
`native_discard_deletes_only_the_object_it_holds`; Windows can't replace a held partial's name.

| Call | Contract on both platforms |
|---|---|
| `create_model_write` | Exclusive: a taken name or lock is `Io`; the loser deletes nothing |
| `open_model_write` | Locked: an owned partial is `Io`, a missing one `Missing`; no truncation |
| `resume_model_write` | Returns the same owner, writable |
| dropping the owner | Frees the lock, keeps the bytes, deletes nothing |
| `publish_model` | Returns the final's handle. Never replaces an arrival at the final name (`Io`). A refusal (`PublishRefused`) hands back what it left: the partial's owner, or the final's handle after the rename |
| `discard_model_partial`, `discard_model` | Delete only the held object |

What stays different, and why:

- The `.part` name rule is storage's on the Mac, where a sealed `.part` marks a stopped publish, and
  the caller's on Windows.
- The cursor after a resume is unspecified, since the Mac may add a separate writer. Callers seek
  first, as the downloader's hash and its unpack do.
- A held final blocks replacement on Windows. The Mac checks identity when it discards one.
- The final's handle that `publish_model` returns exists only for a discard. On Windows it's the
  partial's own descriptor, unlocked, with write and delete access and read-only sharing, so while
  it's held nothing can replace the final or load it. On the Mac it's a fresh read-only
  descriptor, opened through the `.part` name and shown to be the partial. Only the Mac returns
  `Left::Final`, for a flush that fails after the rename; every Windows refusal comes before it.
- Removal: on Windows a missing component anywhere counts as removed, a hard-linked file is
  deleted by its one name, and a read-only file is refused (`Io`). On the Mac the parent chain must
  be admitted, a file with another name or any ACL is refused, and permission bits don't matter.

The installer's archive worker owns the partials it writes. `extract` moves them into the
blocking task and gets them back with its result, so none is unlocked or deleted while it writes.
If the worker panics (dev and test builds; release aborts), its unwind drops them after the last
write. The caller then gets none back, returns `Io` and deletes nothing, and the next unpack
truncates the leftover partials. The fetch future is dropped only by the runtime's shutdown just
before the process ends, and quit cancels first. So the worker stops at its next chunk or ends
with the process, no retry in the same process can meet it, and no abandonment guard is needed.

This assumes one cooperating writer. A rename by this user between two calls isn't detected,
and neither is a replacement made between a removal's last look and its unlink.
An entry that already exists is admitted on its present metadata, not proven private since it was
made.

## Provenance

- **Speech input:** `csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8` at
  `2bda32ec70b097a55adaa07d9a7173915b43cc78`, sherpa-onnx's int8 export of NVIDIA's
  [parakeet-tdt-0.6b-v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3), which is CC-BY-4.0.
  The export repository has no model card, so the notice keeps NVIDIA's attribution.
- **Spoken replies:** `gradium/phonon-31m-en` at `92741c5b07d085ff840e26fea8ce43110b87852f`
  (`model.q8.gguf`, `config.json`, `tokenizer.json`), and Juniper from `gradium/phonon-voices` at
  `0ee17205f254b5abc43b266c8a0f215565c352f7`, file `voices/NIWIOv5vTi5eRMj8.safetensors`. Both
  repositories are Apache-2.0.

Each hash in the manifest is the SHA-256 of the file's bytes at that revision. For the LFS files
(the three ONNX files, `model.q8.gguf` and Juniper) it equals the LFS SHA-256 Hugging Face reports.
`tokens.txt`, `config.json` and `tokenizer.json` are plain Git blobs, so their hashes were checked
by hashing the downloaded bytes, and their sizes against the blob metadata.

The native runtime and its license audit are in [voice-natives.md](voice-natives.md).

## Local model and native files

A developer who already has the files copies them instead of downloading them again:

```text
cargo xtask voice-assets link <user-models-dir> <user-native-library-dir>
```

Supply your own model directory and the directory containing the native runtime DLLs described
in [voice-natives.md](voice-natives.md).
The task checks every source's size and SHA-256 before it copies anything, then copies the
models into the dev models folder (`Kumochi Dev`, under the local root a dev brain resolves
without the override pair) and the DLLs beside
`target\debug\kumochid.exe` and `target\release\kumochid.exe`, checking each copy's size
and SHA-256 as it writes it. Each file is written under a temporary name beside its destination,
then linked to its final name, which never replaces an existing file. It doesn't hardlink the
source, because a hardlink shares the source file's permissions and the brain refuses a model
file other accounts may change; a copy takes the destination folder's. It never downloads. A
destination that already matches the manifest is kept, so delete models an older version of the
task hardlinked before running it again. Any other existing file there is a
conflict: the task checks every destination before it copies anything, and if one conflicts it
copies nothing, changes nothing and names the file, to be moved aside by hand. A failed copy
leaves nothing at its final name, and files already placed stay. A leftover
`*.voice-assets-*.tmp` in the models folder, from a run that was stopped, is safe to delete by
hand. Run it again after `cargo clean`.

The task refuses while either half of the override pair (`KUMOCHI_GATE_LOCALAPPDATA`,
`KUMOCHI_GATE_APPDATA`) is set. A brain admits its models folder inside an override profile when
it starts, and this copy doesn't, so it links only into the everyday dev folder; that refusal is
the smallest safe answer. Unset both to run it.

### Vendored worker-startup tests

The vendored `ptts` package is not a product workspace member. Run its focused library
regressions through its own manifest, with its declared development dependencies intact:

```text
cargo test --locked --offline --manifest-path vendor/ptts/Cargo.toml --lib worker_startup
```

Its empty workspace boundary selects `vendor/ptts/Cargo.lock`, restored unchanged from the
published 0.6.0 package. Populate the locked dependency sources and registry metadata before
running offline; `clap` and its derive dependencies are required even for this library filter.
These tests use no models or audio. This standalone lock is upstream's snapshot, not the
product lock, so its results do not replace validation of the brain's production dependency
graph. Keep test artifacts in a separate target directory.

## The GPU voice worker

LFM3-Audio runs only in `kumochid --voice`, a third worker kind under the shared supervisor (see
[processes.md](processes.md)). Spoken replies use Phonon until the user installs this
part, which Settings offers on Windows x64. The installer loads it while replies continue on the CPU.
The speech pump chooses at a reply's first Speak: GPU only if its install is committed and the
worker is ready; otherwise CPU. Only Play waits for a load. That choice lasts for the reply,
even if the GPU becomes ready between sentences, with one exception: if the GPU voice fails before
any of the reply's audio was forwarded, the pump speaks that segment again on the CPU and stays
there for the reply.

**A reply opens on the GPU only if the card keeps up.** While nothing of a reply was heard, the GPU
voice's audio is held until 0.4 s of it is made, or the sentence ends. If that takes longer than
0.4 s, nothing it made is heard, and the CPU speaks the reply. On the RTX 3090 with the shaders
cached, first PCM came after about 45 ms and the opening after about 0.1 s; a full card
took 2.6 s or more and then made speech 5 to 7 times slower than it plays (openings worked out from
first PCM, total time and an even pace). Only the opening is judged, so a card that fills up
mid-reply can still leave gaps. In a reply already heard, a voice that sends no PCM within 3 seconds
of a request counts as failed. This limit is a guess, below the pump's own five. A Speak with
words that ends without a sound also counts as failed.

Once any audio was forwarded, a failure, including speech cut at its length limit, ends the
reply's speech rather than changing voices. Even a newly loaded worker has already spoken during
warm-up. It can miss one opening: the slow Speak is cancelled and the CPU takes that reply, but
the next reply or Play still gets its own 0.4 s try. A Speak that starts behind an unanswered Cancel
and gets no reply in its 0.4 s falls back to the CPU without counting as a miss, even if the
Cancel was answered meanwhile: the earlier request may have used up its time. A partial opening
or audio arriving right at the deadline counts as a miss.
A Cancel unanswered for 60 s costs the worker. Otherwise a second consecutive miss or a different
synthesis failure retires it. A delivered opening earns the allowance back. Stop doesn't count as a miss.
The installer automatically reloads a lost worker once per session or explicit retry. Replies
use the CPU until the reload succeeds. The replacement can also miss once. If it retires with
no reload left, the GPU voice waits for Retry or a restart.

**The voice leaves a full card alone.** The brain reads the whole card's free memory, whichever program
uses the rest: the card's size from DXGI less Windows' `GPU Adapter Memory`, `Dedicated Usage` counter,
matched by the card's LUID. It reads at two moments only, never while speaking and never on a timer:

- **Before a load.** With less than 2 GiB + 256 MiB free no worker starts, and the CPU speaks. The next
  reply is also spoken by the CPU and asks again, so the voice is back for a reply after that once there's
  room.
- **10 seconds after a Speak ended or was stopped, if no other has started.** With less than 256 MiB
  free the voice unloads, and the next reply asks for it the same way. The wait lets a reply finish; a
  longer pause inside one ends its speech.

The 10 seconds and the 256 MiB are guesses. On the RTX 3090 the voice stayed at 459 MiB free and gave way
below the floor. A longer wait is right if replies with pauses keep losing the voice, a shorter one if
another program runs short in that time, and a higher floor if one runs short while the voice stays.

The read runs on a blocking thread and counts as failed after 5 seconds (a guess). Loads and quiet voices
share one read: while one hasn't returned, another counts as failed at once. A failed read logs one
line and changes nothing else: the load goes ahead, and a quiet voice unloads only if its last Speak ended
at the worker's own budget, as a load failure with no reload.
shortcut: a computer with two cards big enough for the voice counts as unreadable, because the worker
doesn't say which one it uses; match the card once it reports its LUID.

One lock admits a Speak or retires the voice, so an unload never lands on a Speak that has started. A
reply also keeps the spoken language it started with (`[voice] spoken_language`; see
[settings.md](settings.md)), which is separate from the voice that speaks it. Phonon speaks only
English, so for any other language the CPU route is Supertonic. Only
`voice::gpu` keeps the voice alive: the pump holds it weakly between Speaks, so a stopped or
finished reply never keeps a retired voice, or its container, from being deleted. Removing or
repairing the part waits for the owning job to confirm the worker has exited. Elsewhere the worker
entry refuses before dispatching, and on Windows for another processor a load gets `Unsupported`.
The worker and the brain share the request, reply and content-free error types in
`platform::voice_wire`.

```mermaid
flowchart LR
  Handle["GpuVoiceHandle"] -->|"Load / Unload / Speak / Cancel, absolute deadline"| Sup["supervisor task"]
  Sup -->|"frames, stdin"| Worker
  Worker -->|"reply frames, stdout"| Sup
  subgraph Limit["job with a one-process limit, nested in the brain job"]
    subgraph Box["AppContainer, no capabilities"]
      Worker["kumochid --voice"]
    end
  end
```

- **The job.** The supervisor starts the worker in its own job with an active-process limit of 1,
  nested in the brain job. `mtmd.dll` imports `CreateProcessW`; with the limit, nothing it starts
  can run. Closing that job ends the worker too. The worker checks this itself before it loads any
  native code: it reads its immediate job (`QueryInformationJobObject` with no handle), and unless
  the active-process limit is 1 it refuses with `Failed(Unconfined)` and is used up.
- **The container.** The worker runs in an AppContainer profile with no capabilities, named
  `VOICE_CONTAINER` (`Kumochi.Voice`; Dev and Gate builds use `KumochiDev.Voice` and
  `KumochiGate.Voice`, so they never touch the installed one). `platform::windows::container`
  creates the profile, or derives its SID when it exists, and deletes it when the GPU part is
  removed or found missing at start. Before the delete it empties the profile's folder, each
  entry through the platform's `remove_tree`, which deletes a junction or link as itself and never
  follows it. That is a second guard: on Windows 11 `DeleteAppContainerProfile` didn't follow a
  junction the worker left there either. A folder that can't be emptied, or a profile still in
  use, keeps the profile, and the removal stays owed in the brain, so another Remove or the next
  start tries again. While a removal is owed, the start-up
  sweep for a missing part leaves the profile to it. A folder Windows can't look up is left to the
  profile delete. With no capabilities
  Windows refuses the worker every connection: outbound, loopback and name lookups. Its token has no capability SIDs, and it
  launches with `PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES` beside the job list and the two
  inherited pipe ends, which need no access check. The container SID is granted read and execute
  only (`FILE_GENERIC_READ | FILE_GENERIC_EXECUTE`) on `kumochid.exe` and, inheritably, on the part
  folder; nothing else. The grant on `kumochid.exe` is best effort: under Program Files the user
  can't change its DACL, but every app package may already read and run it there, so a refusal is
  logged by kind and the launch, which fails on its own if the container can't read the file,
  decides. The grant on the part folder is required. Neither entry is ever removed: the one on
  `kumochid.exe` stays until the file is replaced and names a SID nobody holds once the profile is
  deleted, and the next profile of that name derives the same SID.
- **Its environment** is built, not inherited: `SystemRoot`, `windir` and the user's
  `LOCALAPPDATA`. `CreateProcessW` needs `LOCALAPPDATA` for a container and points it at the
  container's own folder, `<it>\Packages\<name>\AC`, adding `TEMP` and `TMP` at that folder's
  `Temp`. So the worker sees exactly those five variables, and no driver or loader setting from
  the brain reaches it. `voice_gpu::serve` first checks that its token is an AppContainer's with
  no capabilities, and refuses otherwise before logging or anything native. Its logs go to
  `<AC>\<product>\logs` (`logging::init_contained`): an owner-only product folder would shut the
  container out of its own folder, which the OS already limits to the user, the container and
  the system.
- **The shader cache.** The NVIDIA driver keeps the Vulkan pipeline cache under the container's
  folder, `<AC>\NVIDIA\GLCache\`. It stays across workers in the same profile and goes when the
  profile is deleted. The pinned Vulkan backend chooses programs by batch width. Decoding a
  whole prompt at once could spend seconds compiling one in the middle of a reply. Instead,
  the worker decodes one token to learn how many remain, then steps by 35, 5 or 1 tokens,
  always ending with a single token. With embeddings on, every step produces output for
  every token; the voice reads the last token's embedding. The prompt stays intact:
  no padding, new sentence boundaries or sampling changes. Different batch sizes can change
  floating-point results and therefore the samples.

  The one silent sentence at load takes 43 tokens with the pinned template and tokenizer:
  1, 35, 5, 1 and the final 1. That covers every step, even the tail of a later sentence.
  Recheck the count when changing the sentence, template or model. The install load and the
  next load after a driver cache invalidation prepare the same programs before reporting ready;
  whether the cache can be reused is up to the driver.
  A reply that starts before the load ends uses the CPU.
- **`Load { dir }`** takes the part folder, which holds the natives and both weight files. The
  worker can't open the folders above it from its container, so the brain checks the path first:
  `GpuVoiceHandle::load` validates it, holds every folder on it from the drive root and both weight
  files in it (`ModelFiles::open`), grants the container the part folder, sends the
  Load, and drops those handles only after the Load's terminal reply. A task of its own holds
  them, so a caller that stops waiting, through a timeout or a `select!`, doesn't drop them early. **The brain's handles are
  what keep each folder on the path, the part folder included, from being renamed or replaced
  between its check and the worker's opens**: Windows refuses to rename a folder with a handle
  open below it, and a held file can't be written, deleted or renamed. A path that fails the check
  is `Load(WeightPath)` and the worker never hears of it. If the Load is lost instead, the handles
  go as the call returns while the supervisor is still ending that worker. In the worker, in
  order, it stops at the first refusal:
  1. The job check, then the natives through [the loader](voice-natives.md#the-loader), once per
     process. Later loads reuse them. A folder holding a NUL is refused as `Failed(WeightPath)`
     before either.
  2. Both weight files, held as the natives are (deny write and delete, inside the part folder
     only) and checked through their handles for size and
     SHA-256. The backbone's handle is rewound and handed to the C runtime as a `FILE*`, so llama
     reads the bytes that were hashed. mtmd opens the projector by name, which the hold keeps
     pinned: writers, deleters and renames are refused while the voice is loaded.
  3. Admission: the first discrete GPU must have `GPU_VOICE_BYTES` (2 GiB) plus 256 MiB free, or
     the reply is `NoRoom { free, total }`. ggml-vulkan's number leaves out what other programs use,
     so the brain reads the whole card before it starts the worker.
  4. The backbone with every layer on that one GPU (`LLAMA_SPLIT_MODE_NONE`, its only device);
     the projector on the same device, which must report LFM3-Audio with one channel and a rate
     of at most 48 kHz, whose 30 s fits a stream's byte budget; a context of 1,536 tokens with
     35-token batches and embeddings on; and a check that the projector lists the `female`
     voice, which the prompt names (LFM3-Audio ignores a speaker reference). Without
     the pin llama would split the layers across every discrete GPU and the checks would measure
     one of them.
  5. Two placement checks. ggml-vulkan reports free memory as this process's budget on the device
     minus its own allocations there, never below zero, so each check shows something narrow:
     - If free memory fell by less than `SPILL_FLOOR` (1,389 MiB), the model wasn't allocated in
       the device's memory: `Failed(Spilled)`. A drop that large shows it was; it can't show where
       Windows keeps it afterwards.
     - If the load left less than `BUDGET_FLOOR` (64 MiB, a guess) free, this process is at its
       budget, where Windows starts moving its memory to shared memory: `Failed(OverBudget)`.

     Between the two, the worker speaks one sentence that nobody hears to warm the shader cache.
     If that fails natively, the load is
     `Failed(WarmUp)` and the worker is used up. The budget check therefore also covers the memory
     speaking takes. On either check's failure the voice is freed first.

  Both values come from an RTX 3090 (24 GiB) with the pinned Vulkan natives: two loads in one
  worker lowered free memory by about 1,852 and 1,849 MiB, and the second load after an unload
  found the same free memory as the first. `SPILL_FLOOR` is three quarters of the larger drop.
  `GPU_VOICE_BYTES` covers speaking: the worker's dedicated video memory (the per-process WDDM
  counter, sampled each second) was 1,948,930,048 bytes after the load and peaked at 1,956,282,368
  while it spoke a short sentence, which 2 GiB rounds up. The ignored `measure_real_voice` test
  (`tests/voice_gpu.rs`) repeats the load and the speech from `VOICE_GPU_NATIVES` and
  `VOICE_GPU_WEIGHTS`; the memory counter is read from outside it.

  `Ready { rate, used, free, total }` gives the output rate and the memory the load took and left.
  A load while loaded frees the old voice first.
- **`Unload`** frees the voice and the context, then the projector and the backbone, then the
  `FILE*` and the holds. The natives stay loaded until the worker exits.
- **`Speak { seq, lang, text }`** streams the voice reading `text` (UTF-8, 1 to 960 bytes counting
  a byte for each `<`, which the prompt escapes) as
  `Pcm { seq, pcm }` replies, mono 16-bit little-endian at `Ready`'s rate, up to 96,000 bytes
  each, then one `Done { seq, end, low_memory }`, where `low_memory` says free memory is under
  `BUDGET_FLOOR` at the end. The worker renders the backbone's `tts` chat template in
  Rust, with the female voice and the template's name for `lang`: American English, Spanish, French
  or Portuguese, its only one. A test holds the English prompt to the pinned template's own
  rendering and the others to it. Every `<` in the text gets a space after it, so the text can't name any of the
  backbone's 140 special tokens, which all start with `<`. The prompt decodes from position 0 and
  each audio frame takes one more, and a full context is a native failure, so the bound is
  provable: a token is at least a byte, and the template's 163 bytes, 960 of text and 413
  frames (30 s at 12.5 Hz and about 3 s of codec delay, a guess) fit 1,536, checked at compile
  time. There's no llama sampler chain: the pipeline samples with the projector's checkpoint
  settings. It clears the context, decodes the prompt, then sends each window of samples as it
  comes, clamped to full scale. `end` is:
  - `Spoken` when the voice ends;
  - `Capped` at 30 seconds of audio, or at 398 PCM replies, so the end fits the stream's queue;
  - `Cancelled` by a `Cancel` for it;
  - `Superseded` by any other request but a stale Speak, which runs next. Requests arrive on their own thread, so
    the worker checks before every window.

  Before sending a Speak, the GPU handle spells standalone numbers in its copy of the text.
  The segmenter, heard offsets, chat and CPU voice still use the original text. The portable
  speller accepts `en` / `en-US`, `es` / `es-ES`, `fr` / `fr-FR`, and `pt` / `pt-BR`.
  Other tags pass through rather than guessing their number conventions. It uses CLDR rules
  for standalone cardinals (including years) and ordinals, without inferring agreement with
  surrounding nouns. It preserves
  precision by reading fractional digits, leading zeroes and numbers too large for the
  spell-out rules one digit at a time. It handles localized decimal and grouping marks,
  percentages and 24-hour clock notation. It preserves a trailing ellipsis (`…`) as punctuation
  when spelling a number. It leaves alphanumeric identifiers, ISO dates, and dotted tokens
  that don't fit the selected locale's number notation unchanged.
  The reply route spells once, in the reply's language, then splits its spoken copy
  at clause or word boundaries when possible, or on a character boundary for a long token.
  Each request fits the escaped byte limit. The original segment still has one sample count
  and one 30-second output cap; the resampler spans all of its chunks.

  A Speak whose `seq` isn't above every earlier one gets `Refused(Stale)`, and one that arrives
  while another speaks leaves that one speaking; one with no voice
  loaded, `Refused(NotLoaded)`; text out of bounds, `Refused(Text)`. A native failure while
  speaking is `Refused(Native)` and uses the worker up, so every later Speak gets
  `Refused(Spent)`. The handle's `Speech` treats a reply for another Speak, or PCM that's empty,
  odd or over the cap, as a lost worker. Its queue holds every reply a Speak sends, so a reader
  that starts late still gets them all; only the Speak's deadline ends it early. Dropping an
  unfinished `Speech` sends a `Cancel` for it. On the RTX 3090 the first Speak it ever ran sent its
  first PCM after 6.7 s; later a fresh worker's first Speak took 103 ms and its second 52 ms, and
  each streamed faster than it plays.
- **`Cancel { seq }`** answers `Cancelled { found }`: true when it ended that Speak, which gets
  `Done { end: Cancelled }` first. The worker reads requests between windows, so a Cancel can wait
  out a Speak's start; its 60 s budget covers the 6.7 s first Speak with a load's room to spare.
- **Nothing native writes to stdout**, the reply pipe: the loader points llama's (and through it
  ggml's), mtmd's and the mtmd helper's logging at a callback that drops it.
- **A failure stays failed.** A native failure uses the worker up: every later load gets
  `Failed(Spent)` without reaching the natives, and so does every load after `Unconfined`.
  `NoRoom`, a weight refusal, `Spilled` and `OverBudget` don't, because no native call failed and
  each load runs every check again. Replies carry kinds and numbers only.
- **A reply that doesn't answer its request is a lost worker**: `Unloaded` to a `Load`, or
  anything but `Unloaded` to an `Unload`. The handle returns `WorkerLost` and retires that
  worker, so the supervisor ends it and starts a replacement with nothing loaded.

## Speech input

`platform::sherpa` runs Parakeet through sherpa-onnx's C API, loaded at run time. Everything it
makes lives on the thread that loaded it.

- **Recognizer:** Parakeet's transducer files, 8 CPU threads and greedy search.
- **Audio:** mono 16-bit PCM at its capture rate, converted to `f32` once and passed to sherpa-onnx's
  `AcceptWaveformOffline`, which resamples it. Empty audio, a zero rate and lengths past `i32` are
  refused before any native call.
- **Text:** at most 16 KiB of UTF-8, copied out before the result is destroyed.
- **Errors** are `NativeError` values, which carry no native text and no paths. sherpa-onnx itself
  prints one line to stderr when it resamples (see [voice-natives.md](voice-natives.md)).

### The owner

`voice::stt::SttHandle` owns speech input. Its one thread, `voice-stt`, asks the speech worker
(below) to load, decode and unload through the brain's runtime, so the coordinator never waits on
that work. sherpa-onnx never loads in the brain.

```mermaid
flowchart LR
  C["coordinator (PR 5)"] -->|"load / unload / try_decode, never blocking"| H["SttHandle: state behind a mutex"]
  H --> T["voice-stt thread"]
  T --> S["speech::SpeechHandle"]
  S --> W["kumochid --speech: platform::sherpa"]
```

- **Control:** load, unload and shutdown set fields in one shared state; none of them queues, so
  none can be refused or held up. At most two decodes run and one waits; another queued request is
  `SttBusy`. While no model is ready (unloaded, loading, or after a failed load) a decode is
  answered `NotLoaded` at once, and so is one that arrives after unload while a decode still runs.
  Unload answers a waiting decode `Stale`; both running decodes finish before owned teardown.
  A decode whose caller has gone before admission is skipped. `Decode` and `SttResult` print no
  samples and no transcript text.
- **Stale overlap:** a live first receiver preserves FIFO. If that receiver closes, one wanted
  decode may run beside the stale call on the same loaded model. A stale call still uses a slot
  until completion and join; its text is dropped, not logged. With one live call and a nonclosed
  waiter, the existing Condvar uses10ms receiver-closure checks; no polling is needed
  otherwise. Slots are reaped by completion, so a held stale first call cannot block reuse of the
  other slot. Its production caller is hold-to-talk chat in `runtime::hold`; the shell owns the
  microphone.
- **Load:** the worker's `Load`. A failed load leaves speech input unloaded until the next
  `load`. A newer ask reloads after both running decodes, and a decode left waiting is served by
  the new model.
- **A lost worker:** the `voice-stt` thread has its own subscription to `SpeechHandle::lost`, and a
  small task wakes it on each loss, so an idle loss ends serving too. A load's reply names the
  worker generation that holds the model, and each loss names the generation that died. Only that
  generation's loss is the load's, even one that comes before serving starts. An older worker's
  loss can arrive after a newer load, because the supervisor answers before it broadcasts, so it's
  skipped and the newer model keeps serving and is unloaded as usual. Still-live running replies are answered
  `Failed(WorkerLost)` and a waiting one `NotLoaded`. The ask is reported `Lost` only after that
  worker's confirmed exit, not after the request failure or termination request. Speech input
  stays unloaded unless a newer ask came after the lost load started; a failure's cleanup never
  undoes a newer ask. Retrying is the installer's bounded policy; nothing here retries on its own.
- **Loss delivery:** the owner checks all available generation notices, completions and joins
  before delivering sibling successes. Observed loss is sticky; later valid completions cannot
  restore readiness. A genuinely later loss cannot revoke a success already delivered.
- **Shutdown:** dropping the handle answers the waiter `Stale`, drains both running calls,
  unloads and ends the thread; Drop itself never waits. Fallible decode-thread creation failure
  and a caught unwind in an unwind-capable profile use the existing WorkerLost/retirement path.
  Release keeps `panic = "abort"`: a brain panic is process fail-stop, with no promise of reply
  settlement, orderly owner reports or release.
- **Idle:** running calls, including stale ones, and queued work outrank expiry. The clock starts
  when the model becomes ready and resets after the last running call ends, not on a policy update
  or notification. Physical release
  still requires the owned unload receipt or matching confirmed exit described below.

### Load asks

Speech input applies the committed `SttUnload` setting only once installation is ready:
keep the model warm, unload after 15 idle minutes, or unload after an idle hour. Its existing
owner condition variable waits for the remaining interval; there is no polling task or second
timer owner. The interval starts after loading/warm-up and resets after the last decode returns,
including a failed decode. A running or queued decode takes priority over expiry. Unconfigured
or explicitly unloaded input has no wanted model, so changing the setting does not load it.

Expiry clears only the current wanted ask under the owner's mutex. The existing unload and
physical-release confirmation path still runs before `Unloaded` is reported. The installer
then exposes the existing `PartState::Unloaded`, retaining the installed files. With Hold to talk
on, an explicit `LoadSpeechInput` request in this state loads those files without a download.
It uses a fresh ask; reports from the retired ask cannot restore readiness or release the new
one. Load is separate from `InstallVoice` (Install or Retry), so a stale Load cannot fetch files.
The configured interval is armed again only after the new load is ready. A failed reload stays
failed, and removal/quit cannot be bypassed by this reload path.

Unlike a startup load, an explicitly requested SpeechInput reload can be cancelled. Cancellation
asks the existing owner to unload its matching ask and rejects late `Loaded` reports, but keeps
the part in `Loading` until that ask's physical terminal report arrives. Only then does it expose
`Unloaded` again; the installed files and configuration remain intact for a fresh reload request.
This idle policy does not unload SpokenReplies or certify all-model memory release.

Committing Hold to talk off releases speech input even under Kept. Once read from the link, the
off request stays queued if the hold's terminal status can't be sent. The Settings answer reports
the saved choice; it is not a release receipt. The input part stays in `Loading` until the
matching owner confirms release; an unavailable owner stays fenced. Starting with off and
complete, durably installed input skips its startup load. Off preserves the model files and
does not change Talk-back or the SpokenReplies startup load. Explicit Install and Retry can
still verify, load and commit a model, then release speech input while off. If the worker is
lost while off during activation, a successful write leaves the model installed and unloaded,
even if Hold to talk was turned on before the write completed. Manual Load while off is refused
before work starts, with the instruction to turn Hold to talk back on. The shell clears that
refusal when the saved choice becomes on.

A connected `KeyDown` can reload after turning Hold to talk on, but only when a fresh press finds
input actually Unloaded, durably installed, with its handle and not quitting. Turning the setting
on itself doesn't start a load. A removal intent may still show
Unloaded in the view; it is not eligible. Other states are no-ops, without a download or a deferred
install. A key-down received before the matching idle terminal report is dropped, not saved for
that report. Offline/drained key-downs are also dropped and never replayed on reconnect. A load
already started while connected may finish offline; failure to queue its Voice notification ends
the connection without rolling back the load or retrying it.

Key-down can warm the model for a later recognized hold; it doesn't open the
microphone or create a turn. Hold admission still waits for a ready model before
the production capture and transcription flow can start. It also needs a ready connection:
when no account is ready (signed out, still being checked or not enabled), the brain refuses the
hold as `Failed(NoConnection)` before any microphone opens, and the shell points to Settings →
Accounts. In a task, or while a local model is the default, it first reads which model the hold is
for. A hold for the model on this computer is refused before then too while its server isn't ready,
in the words a typed message gets. While the saved server isn't answering or is still being checked,
`Failed(LocalNotAnswering)` says to start it. For any other reason, such as a model that server
doesn't list or one from a server no longer saved, `Failed(LocalUnavailable)` says to start that
model or choose another. If the model is the saved server's, the brain then checks that server
unless a check is already out, so a hold after the server has started goes on
([engines](engines.md#the-local-servers-check)). Nothing of the refused hold is kept. A hold
cancelled or aimed at a thread being deleted during preparation stays `ChoiceChanged`.

A proved `ChatGPT` sign-in whose model list is still unread is ready for a hold
(`Coordinator::keeps_hold`): it records and transcribes, the shell gets its words
(`HoldWords`) as usual, and the brain keeps them in `Hold::words` until the read ends or
`finding_wait_s` passes. Whatever the read says, a refused plan included, a hold that records from
before it (`Hold::early`) goes on to its words: only a cancel, a new turn, a lost shell, its
thread's delete or model change, or a change of sign-in or default by the person ends it sooner.
Then the words are submitted once. A list without the hold's model, a failed read or the deadline
ends the hold as `ChoiceChanged` with nothing stored, and the shell puts the words it has back in
the box. After a failed read the [fallback](runs.md) rules come first: words may go to the local
server that was ready when the hold began. Meanwhile the shell keeps showing Transcribing. The
brain's own repair of the default model ends no hold, waiting or submitted: each keeps the model
it began on.

Both owners, speech input's and spoken replies', take `load(models, ask)` and `unload(ask)`, where
the ask is the caller's own counter, and send one `LoadReport { ask, event }` per outcome:

| Event | When |
|---|---|
| `Loaded` | the load (with its warm-up) finished and the ask is still the wanted one |
| `Discarded` | the load finished after its unload or a newer ask; sent once the model is freed in the owner thread |
| `Failed` | the load failed and its resources have been released |
| `Corrupt` | speech input and Supertonic: a model file missed its pin, so nothing read it, and the handles have been released |
| `Unloaded` | the ask's model is freed, or the owner never had that ask |
| `Lost` | speech input only: its worker's exit is confirmed, or its load was definitively never dispatched |

When a load finishes, every command sent meanwhile is already in the shared state, so the owner
keeps the model only if its ask is still wanted. `unload(ask)` clears only that ask and frees only
its model: an unload for any other ask is reported `Unloaded` and changes nothing. An ask stays
the owner's until its model has dropped, so no report says an ask is quiet while its model is
still being freed, and an ask unloaded while an older model drops never starts loading. Reports
go out under the state lock, so an unload's own report can't overtake the owner's. Every
ask that starts loading ends in one of `Discarded`, `Failed`, `Corrupt`, `Unloaded` or `Lost` once release is
proved. If exit confirmation, dispatch disposition or the exit subscription is lost, speech
input keeps its current ask without a terminal report. Its owner stops serving, and removal stays
blocked rather than deleting files an unconfirmed worker may still hold.

### The FFI owner

`platform::sherpa` is the only code that calls sherpa-onnx. Its ten C functions sit in a private
table resolved once at load, and the `#[repr(C)]` structs are transcribed from v2.0.1's `c-api.h`.
The table's functions are declared `extern "C-unwind"`. sherpa-onnx v2.0.1 doesn't catch every C++
exception (`SherpaOnnxDecodeOfflineStream` reaches ONNX Runtime's throwing `Session::Run`, and
stream and result creation allocate with `new`), and an exception entering Rust through a plain
`extern "C"` is undefined behavior. With `C-unwind` it's a defined foreign unwind instead, which
the speech worker's boundary turns into the worker's exit; nothing recovers from it in-process.
Compile-time assertions pin their sizes, alignments and the offsets Kumochi writes or reads, and
`measure_sherpa_layout` checks the same values against the header with `cl` on the reference
machine. Every native object becomes a guard as soon as it's created. The guards borrow from each
other, so they're destroyed in order: result, stream, recognizer, sherpa-onnx, then ONNX Runtime.
Nothing in the module is `Send`.

### The loader policy

`Sherpa::load(source, root)` stops at the first failure:

1. **Closure check.** If any module named like one the two DLLs import (the list in
   `NATIVE_CLOSURE`, from [voice-natives.md](voice-natives.md)) is already loaded from anywhere but
   its place, it refuses with `Conflict` and loads nothing. The pins must be exactly at the natives
   folder, and everything else directly in the system folder. Windows binds an import to an
   already-loaded module of that name, whatever folder it came from.
2. **Staging.** The DLLs are loaded only from `<root>\natives\sherpa-onnx-2.0.1`, never from
   `source` (the install folder, or the dev link). See [Staging](#staging) below.
3. **Loads.** ONNX Runtime, then sherpa-onnx, by full path with `LOAD_LIBRARY_SEARCH_SYSTEM32`:
   sherpa-onnx's `onnxruntime.dll` import binds to the one just loaded, and every other import
   comes from the system folder, never from the DLL's folder, `PATH` or the current directory. A
   missing system dependency, most likely the VC++ runtime, is `Dependency`. Between the two,
   ONNX Runtime's telemetry events are turned off for the process, so before anything can create
   an `OrtEnv`; if that call can't be made cleanly it's `Telemetry` (see
   [voice-natives.md](voice-natives.md#telemetry)).
   Every folder from the volume root down and each verified DLL handle stay open until both
   loads return.
4. **Inventory.** The closure check runs again, and every module that appeared must be a pin or a
   system module, or both DLLs unload and it's `Unexpected`.
5. **Release check.** `SherpaOnnxGetVersionStr` must be `2.0.1` and `SherpaOnnxGetGitSha1`
   `af2d8d81`, or it's `Abi`.

### Staging

The threat is code that isn't this user at medium integrity: another account, or a
lower-integrity process running as this user. Medium-integrity code running as this user can
already change the brain, so it isn't defended against. `kumochi-storage`'s
`platform::windows::protected` holds the policy.

- **Root.** In production `root` is Kumochi's folder in the local application data folder that
  `SHGetKnownFolderPath` reports. The `LOCALAPPDATA` variable isn't consulted, because a value
  pointing elsewhere would choose which folders are trusted. A Gate or debug build with the
  override pair set uses the pair's local half, which it admitted at startup.
- **Held chain.** Each component from the volume root to `root` is opened without delete sharing
  and with `FILE_FLAG_OPEN_REPARSE_POINT`. Then it's checked through that handle while the
  components above it stay open:
  - It isn't a reparse point.
  - Its final path is the lexical one, compared without case after the `\\?\` form. A UNC or
    volume-GUID result never matches.
  - Its owner is this user, SYSTEM, Administrators or `TrustedInstaller`.
  - No allow entry gives anyone else delete, write-DAC, write-owner, write-data, write-attributes
    or delete-child. Setting a reparse point needs only write-data or write-attributes, so holding
    a handle without delete sharing isn't enough on its own.
  - A mandatory label that applies to it is at least medium and has no-write-up. With no label,
    Windows applies exactly that. A medium label without no-write-up lets lower-integrity code
    running as this user write, so it's refused.

  A component that fails is refused (`Reparse` or `Unsafe`), and nothing loads. On the reference
  machine the temp folder grants other accounts write access, so it can't be a root.
- **Staging folders.** `natives` and `sherpa-onnx-2.0.1` are created with a protected DACL that
  has one entry: full access for this user, inherited by their files. An existing folder must
  pass the same checks as it stands; it's never re-secured in place, because a new DACL doesn't
  take back rights already granted to open handles. One that fails is refused, so a tampered
  staging folder has to be removed by hand.
- **One at a time.** Speech input's worker and Supertonic's start together, so a worker holds
  `natives\staging.lock` open with no sharing while it stages. Another waits up to 15 s [guess], then
  finds the copies made. Windows lets go of it if the worker dies.
- **Files.** A staged DLL that matches its pin is kept. Otherwise it's replaced by a copy of the
  source, read through a handle that refuses writers, with its size and SHA-256 checked as it
  streams. A copy that fails or doesn't match is removed, and the load fails as `Load`: only a
  model file's pin says a voice file changed. Each staged DLL is then held against
  writers and deleters, checked like a folder (anyone else may not append either), and verified
  again through that handle.

The tests stage copies of a system DLL in scratch folders under the local application data folder.
They check that a rename or delete of the DLL is a sharing violation while it's held, and that
renames of every held folder fail. A non-empty held folder can't be turned into a junction. A
junction anywhere on the root path, or in the DLL's place, is `Reparse`, with nothing loaded. A
root others can change is `Unsafe`. An existing empty staging folder others could change is
`Unsafe` and left as it is, with no pin copied into it; a handle opened on it beforehand can still
turn it into a junction, and the next stage is `Reparse` with the outside file untouched. A
staging folder labelled low, or medium without no-write-up, is `Unsafe`; medium with no-write-up
stages. A bad source leaves nothing staged. A
copy of the test binary labelled low runs at low integrity and can't open the root, either staging
folder or the DLL for write-attributes, write-data, delete, write-DAC or write-owner.

The brain [links its C runtime statically](release.md#windows-installer). The voice DLLs
still import the system's VC++ runtime. Don't install an app-local copy: the speech worker
refuses a runtime loaded from outside the system folder with `Conflict`.

### The speech worker

`platform::sherpa` runs only in `kumochid --speech`, a second worker kind under the screen
worker's supervisor (`supervise`; see [screen.md](screen.md) and [processes.md](processes.md)). A
native exception, abort, access violation or hang costs that process. The brain gets a
content-free `WorkerLost` and keeps running. The model goes with the worker: a respawned worker has
nothing loaded until the next load. The worker and parent share the request, reply and
content-free native error types in `platform::speech_wire`.

The Linux test host builds the shared protocol and parent-side supervisor, but has no native
speech worker, recognizer or voice runtime. Its native entry refuses before dispatching
`--speech`.

On macOS `platform::MAC_SPEECH` says which ordinary workers start. It is `SpeechMode::Leaf`, which
starts speech input and Supertonic's owner; `SpeechMode::Replies` would start only the second. Either
admits only arm64 macOS 14 or later, debug Dev, without first light or the speech fixtures, and a
bundle only when `mac-bundle --speech-libraries` put the libraries in it. The
build part of that is one rule, `ProductIdentity::mac_speech` in `constants.rs`: the brain starts the
workers by it and the Mac shell's `VOICE_MODELS` offers speech input by it, so any other build
still says it has none. Only a
normal start offers them; drawing replay doesn't even open the helpers gate.
The exact `--speech` entry [earns its seat](processes.md#the-helpers-lock) before it
serves. No request or setting can supply a path. The parent sends both path fields
empty and the leaf refuses anything else. On the first valid load, before opening the
package, the leaf compares the device and inode of the single-link lock on fd 4 with
the edition's lock under Application Support. They can be the same file even when the
folder names differ in case. The `models` path uses the OS spelling of Application Support.
If the lock or package check fails, the worker exits. The installer can retry once,
then shows a load failure. The replacement waits for a request rather than failing at startup.

The input supervisor allows only `Load` (Parakeet, `speech-input`); a separate voice
supervisor can use `LoadVoice` (Supertonic, `spoken-replies-multilingual`). The first
load binds a leaf to that kind, even if the model fails. The same kind can retry or
reload after `Unload`; trying to switch ends the leaf. The first load checks and opens
the [signed library pair](voice-natives.md#signed-mac-speech-package) once for the life
of the process. The Windows and Mac loops share warm-up, decode and synthesis. Unload
drains work and drops the model and its files before replying.
[Supertonic's owner](#spanish-french-and-brazilian-portuguese) starts its worker only to load the
voice. Neither mode enables Hold to talk.

The separate opt-in
[Dev fixture](mac-dev-bundle.md#speech-libraries-and-the-speech-leaf-check) still accepts one `Unload`
as its no-model control. Only the [signed package](voice-natives.md#signed-mac-speech-package)
can instead start with `Load`. Both path fields must be empty on every load: the worker
chooses its sealed libraries and derives the disposable profile from the inherited lock
on fd 4, not the caller's paths or `HOME`. It checks all four Parakeet pins on held files
under that profile's `models/speech-input` and rechecks the names before native use.

The [model loop](mac-dev-bundle.md#signed-model-loop) runs on one resident pair.
It shares Windows' recognizer, warm-up, two decode slots and fail-stop boundary, not its
DLL staging, voices or fault injection. Each of two cycles sends concurrent one-second
and half-second silent clips, unloads after both replies and requires `NotLoaded` on
another decode. Unload joins the decodes and destroys the recognizer and model holds
before replying. Model errors can be retried; package failure ends the worker. No microphone,
user profile or text logging is involved.

```mermaid
flowchart LR
  Client["SpeechHandle"] -->|"Load / Decode / Unload, absolute deadline"| Sup["supervisor task"]
  Sup -->|"chunked frames, stdin"| Worker["kumochid --speech"]
  Worker -->|"reply frames, stdout"| Sup
  Worker -.->|"stderr disconnected"| Null[" "]
```

- **Windows requests.** `Load { natives, models }` refuses a model-directory path that isn't UTF-8 or
  contains NUL with `Native(Input)`, before asking for the protected staging root or loading
  natives. Representable paths keep the existing staging and loader policy: stage from `natives`,
  load, create the recognizer and run one second of silence as a warm-up. A load while loaded
  drops the old model first, including when its replacement has an invalid path.
  `Decode { rate, pcm }` carries mono 16-bit little-endian PCM. `Unload` frees the
  recognizer and then the natives. Without a model a decode is `NotLoaded`. Request and reply
  `Debug` show no audio, text or paths. Failed recognizer creation or warm-up frees every native
  owner before sending `Failed` or waiting for the next request.
- **A voice instead.** `LoadVoice { natives, models }` loads Supertonic 3 through the
  platform's library policy and speaks one unheard word as its warm-up. Like Parakeet's four,
  its seven model files are checked at each load, by size and SHA-256 against the manifest,
  through handles kept until unload. Its changed file gives the same
  `Failed { VoiceCorrupt, installed: true }`.
  `Speak { text, language }` answers `Spoken { rate, pcm }`: the whole text at once, in
  the language asked for. A worker holds one model, so a decode is then `NotLoaded`, and a
  Speak is while Parakeet is loaded. Text is 1 to 1,024 bytes with no NUL; speech is at most 30 s,
  at no more than 48 kHz, and every sample is finite. Speaks run one at a time and can't be
  interrupted: a caller that gives up leaves the worker to finish the text it began.
  Windows x64 and an admitted Mac build start
  [Supertonic's owner](#spanish-french-and-brazilian-portuguese).
- **Concurrency:** at most two scoped native decode calls borrow one recognizer. Each has its
  own waveform, stream, result and text; the owner creates/prewarms the recognizer and joins all
  calls before destroying it, then its libraries, on Load, Unload, EOF or framing error. The
  recognizer is Sync, not Send; Sherpa is neither shared nor moved. This assertion is restricted
  to the pinned sherpa2.0.1/af2d8d81, ORT1.28.2/33ca9628 CPU Parakeet NeMo greedy configuration
  without hotwords/ITN/homophone rules. Upstream's shared DecodeStreams contract and its per-call
  stream/state support it; recheck the assertion for any pin/model/provider/configuration change.
  Three existing ORT sessions configured with8 threads are not an eight-thread process bound.
  Concurrent working sets and arena retention can increase peak memory; no RSS or latency result
  follows from using one recognizer. Only separately admitted exact-artifact measurements count.
- **Output:** share stdout, not an owner-held StdoutLock, under one mutex for each entire framed
  reply including header, chunks and flush. Replies may complete out of order; the unchanged
  supervisor correlates them by ID. No output/control lock is held across joins. A child write
  or completion-publication failure aborts the worker itself even when its owner blocks reading.
- **Release receipts.** Speech input subscribes to process exits before each load and tracks its
  dispatch independently of the reply deadline. `Pending` remains an obligation after timeout;
  only the supervisor's definitive discard gives `NotDispatched`. `Dispatched(generation)` is
  published before the body can reach the writer, including a partial or failed write. Once
  dispatched, release needs a post-drop load failure reply, an unload reply from that same
  generation, or its matching confirmed exit. Another generation's reply or exit, an unconfirmed
  exit, lag and channel closure never discharge it. There is no second kill path or cleanup
  timeout that turns missing evidence into release.
- **Completion ownership.** Load keeps an armed guard through reply delivery and typed
  classification. A timely `Loaded` transfers the model; a timely native `Failed` confirms the
  worker already dropped it. Invalid, late, cancelled or unconsumed completions retire their
  dispatched generation even when no RPC remains pending. Owned unload captures the old worker
  generation and arms its obligation before admission; a full queue, cancellation or refusal
  cannot forget that owner. The supervisor refuses a different-generation unload without
  writing it. Only timely matching `Unloaded` disarms it. Retirement uses the existing supervisor,
  not another kill path, and removal stays draining until matching physical confirmation.
  If the supervisor's retirement lane closes while a handle keeps the exit broadcast alive,
  speech input drains a queued matching exit or fails `ExitUnconfirmed`, retaining its ask.
  A fatal unconfirmed exit publishes `Unavailable` before the owner ends, and so does a later
  load the fatal supervisor refuses, with no new exit to wait for. It is logged as an
  error only while the handle is alive, because a quitting brain drops the handle before its
  runtime ends the supervisor. The installer keeps
  its ask and model obligations, refuses further setup or removal, and Settings asks for a
  restart. This outcome is not a release receipt; late ordinary reports cannot revive it.
  The composed ownership tests use a private per-owner, test-only caller-poll cut in the actual
  STT adapter. They poll the real request through admission, observe its completion waker before
  advancing the original deadline, then resume that same future. The test owner enters its
  runtime's clock context so synchronous owned-unload construction uses the paused test clock.
  A separate observer proves the real exit wait is pending before releasing held true/false
  process confirmation. This controls caller polling, not native instruction suspension; it
  adds no non-test control state, branch, lock or channel.
- **Bounds** [guess]. The rate must be 8–48 kHz. An utterance is at most 60 s and at most
  5,760,000 bytes (60 s at 48 kHz). Both are checked, with the rate, before any duration is
  computed, in the brain before sending and again in the worker. A transcript is at most 16 KiB of
  UTF-8, and the brain checks that again.
- **Deadlines** [guess]. Load 30 s; decode 2 s plus a quarter of the audio's length; speak 15 s;
  unload 5 s. Each is absolute from the call and covers queueing, a respawn, every chunk and the native work.
  Missing one loses the worker. Reply ids keep counting across respawns, so a dead worker's late
  output can't answer its successor's request.
- **The fail-stop boundary.** Both the worker owner and every decode child have their own boundary, and
  sherpa-onnx's functions are `C-unwind`. A C++ exception that escapes sherpa-onnx is a defined
  foreign unwind. A release build (`panic = "abort"`) aborts on it. A debug build either aborts
  or returns an opaque error to the boundary, which aborts at once without inspecting or dropping
  it. Nothing serves again on that native state. A Rust panic ends the same way, after the panic
  hook logs only its location. The worker sets `SEM_NOGPFAULTERRORBOX`, so a crash ends at once
  without a dialog.
  Fallible child-thread creation failure before any native work returns the existing
  `Failed(Decode)` instead. Loaded debug Panic/Throw fixtures run on the same decode-child path;
  unloaded fixtures retain the owner path. No wire fault variant or panic-profile change is needed.
- **stderr.** sherpa-onnx prints model paths and exception text to stderr on failure (see
  [voice-natives.md](voice-natives.md)). The worker's stderr isn't connected to anything, and its
  log, `kumochi-speech`, records only content-free codes.

Debug builds take one-request fault fixtures: hang, exit, abort, a noncontinuable access violation
raised with `RaiseException`, a garbage frame, a panic, and a C++ throw. `tests/speech.rs` checks
each of the first six against the real worker. The running request and the one queued behind it
both get `WorkerLost`, a loss is broadcast, and the next worker answers a real Load with exactly
`Native(Input)` for a NUL-containing model path. That refusal reaches the worker without opening
the protected native root, regardless of previously staged pins. The three default speech tests
run their exact child fixtures with private log and temp directories and an explicit environment.
Their child jobs, process and output waits are bounded; cleanup waits for zero active processes
and closed output. An in-memory worker regression uses a root provider that can only refuse, so
the missing-guard variant cannot obtain storage or load natives. The throw fixture remains
ignored and Windows-only. It builds a DLL with `cl /EHs` whose export throws `std::runtime_error`
and calls it through the worker's boundary. The worker must end before the request's deadline,
without replying. A fresh worker must then load the real natives and Parakeet and decode.

### Checks on the reference machine

These are ignored in CI and read the real DLLs (`SHERPA_NATIVES`, by default beside the test
binary's profile folder), the header (`SHERPA_INCLUDE`), the models (`VOICE_MODELS`) and the clips
(`STT_CLIPS`):

- `measure_sherpa_layout` compiles a probe against `c-api.h` and compares every layout value.
- `measure_native_imports` checks `NATIVE_CLOSURE` against `dumpbin /dependents` of both DLLs,
  minus API sets and `KnownDLLs`.
- `measure_planted_neighbor` stages the pins, plants an `MSVCP140.dll` beside them and checks the
  system one loads instead.
- `measure_parakeet` runs the layout check, then times load and release-to-text decodes through
  the owner and the release `kumochid --speech` at 16, 44.1 and 48 kHz, with WER against S5's
  reference transcripts.

### Held input normalization

The hold accumulator accepts only contiguous, unique native-rate packets. One
KeyUp count, one nonempty last packet at count−1 and the matching physical-stop
receipt must agree; control and PCM may arrive in either order. Zero input uses
count zero without inventing a terminal sample. Validation never waits on queue
capacity.

Malformed framing or a repeated terminal permanently closes that accumulator and
scrubs its owned buffers. Successful PCM transfer is single-use: later input is
rejected and a second take returns no value.

Normalization runs off the capture path, incrementally through the existing sinc
resampler into at most 960,000 mono 16 kHz i16 samples: 1,920,000 bytes, not a
60-second 192 kHz raw recording. The two 3,840-element f32 scratch vectors add
30,720 bytes. Before its first private sample, the hold reserves resampler history
for one maximum packet plus both kernel wings (at most 4,246 f32 elements,
16,984 bytes for 192→16 kHz); legal packets and final padding do not reallocate it.
The shared 2,049-element f64 kernel table adds 16,392 bytes, not per utterance.

After valid Last, the exact KeyUp count and matching microphone stop (or zero
chunks and its stop), a peak magnitude of at most 103 in the original i16 samples
ends the hold as Empty before STT. A magnitude of 104 on either sign is audible.
An incomplete hold remains incomplete. Empty closes pending capture and discards
any ready image without creating a turn or sending a provider request.

Quiet completion and failure/drop zeroize the owned accumulator, scratch and
resampler history. Successful transfer moves normalized PCM intact and zeroizes
the remaining scratch/history. The brain's serialized IPC receive buffer is a
separate copy and isn't wiped. This also doesn't erase allocator/OS copies,
buffers transferred to other owners or native inference state.
These payload figures are not the full peak: ingress/link queues, transport,
metadata and allocator overhead also count. Scheduling moves the normalized
vector to STT; cancelling its receiver fences the result, not audio already owned
by an in-flight decode. STT's serialization/worker copies and native inference
allocations remain part of the unmeasured end-to-end peak.

Held decode admission reuses the STT owner's current ready load and resets its
idle clock. A live result receiver or an occupied waiting slot refuses new holds.
A cancelled hold's decode can keep running while a fresh hold progresses: the
owner can run at most two physical decodes and hold one waiting request. A closed
receiver doesn't free a running slot; the owner must join that decode. The
shortest 15-minute idle interval exceeds
the bounded hold plus decode; explicit unload, removal and worker loss still
invalidate that load. PCM transferred to STT is scrubbed when its owned decode
ends or is refused, including a busy queue. Cancelling the result receiver fences
delivery, not worker/native copies or physical retirement.

### Voice-only held turns

A hold targeting a different conversation while a task works needs an explicit warning.
The warning names the working task and run; `TaskHoldRecognized` carries those identities
with the gesture and intended destination. Recognition alone doesn't stop that task. The
brain checks again when nonblank, released words are admitted. A canceled, empty or
refused hold does not replace a task. A host without the warning surface refuses the
cross-task hold rather than treating recognition as consent. The host says which it is with the
hold owner's `Facts.warns`: NativeShell warns on the peek, the GPUI shell refuses.

On a registered Plain queued pair with Talk-back unchanged,
the Shell sends a speaking Hold's KeyUp only once both its Joined receipt and the successful
retirement of that gesture's own capture inhibit have arrived, in either order. A screen hold's
`ScreenRelease` doesn't wait: it goes at the release, so the picture is of that moment. The reply can
start as soon as the Brain has the release, so the microphone's own stop is not enough while the
inhibit still owns capture. Any other end of the Hold before then sends nothing.
A narrated pair admits a speaking Hold too, but only after the previous run's exact RunEnd has
cleared its narration delivery and any promised step has been handed off, so Esc before the first
promise doesn't free the pair early. If Stop or terminal control arrives and that RunEnd doesn't
follow within the handshake timeout (5 s), the Shell tears the pair down rather than reopening capture.
A stopped run that a typed successor replaced keeps that bound until its own RunEnd. A data
pipe still draining scene frames after Stop could exceed it. Two separate dev-profile p95 probes
on a Windows development build of main d7997fd6 observed these values in these probes. From the
Brain's Stop receipt to the
Shell's decoded RunEnd took 29.8 ms over 30 samples on real named pipes, about 23 ms of it a
fixture's credit hold. From the Brain's Stop to a decoded RunEnd with its metadata queue at the
512 KiB cap took 8.2 ms; that probe doesn't use named pipes.
A released Hold's early speech promise waits within the data reader's bounded wait and is accepted
only once control binds that gesture's run. Revocation closes the Shell's capture and enqueue for the gesture. A frame already
captured may still cross the local pipe: the writer checks authority before writing,
but that check and the write are separate. If cancellation reaches the Brain before
decode admission, it discards accumulated or queued audio and rejects later frames
for that gesture. Raw PCM is not logged or stored. If decode was already admitted
but cancellation wins before the Brain handles its result, the Brain discards the
words without delivering, submitting or storing them. Cancellation cannot recall PCM
already transferred to STT or undo an earlier submission.

Quit immediately cancels collection and fences the last tracked gesture for the
background shutdown owner. No new microphone packets are admitted, and the
data writer discards buffered PCM it takes after Quit. A transfer already in
progress is not recalled. Ordinary Esc still uses its normal cancellation path.
Explicit voice cancellation and Presence Drop outside Quit both revoke local input.
They skip a Runs cancel only after successfully queuing the same gesture's cancel
on the same connection generation. A distinct or unsent cancel is still attempted.
An Esc press through the hotkey's reducer revokes the hold's input for deferred dispatch;
however the hold then ends (that press, its cancelled release, a reply or its run), the
deferred cancel is the only one sent on that generation. A revoke that tells the brain
nothing, such as a settled Show Screen change, leaves the Runs cancel to be sent.
A model change that revokes the watched hold queues that hold's cancel ahead of the change;
the hold's later Runs cancel on the same generation counts as sent without a second send, so
the brain hears it once and an adopted run's speaker still follows.
Explicit cancellation still waits for the microphone's stop receipt; Drop ends the connection.

`voice.hold_to_talk` defaults on, including older files without the key. Settings → Voice
persists its separate `SetHoldToTalk` operation; changing the idle policy leaves it alone.
The Brain refuses held input and key-down reloads while it is off or an off save is queued
or in flight. The Shell also checks its received choice before disrupting local panels;
switching off revokes current input, and switching on waits for the saved answer.
Before closing a panel or discarding typed recovery, Shell also requires speech input to be
ready, loading or idle-unloaded. Other received states show their own notice without taking
Esc, opening a source or changing local drafts and errors. Brain remains the admission authority.

The runtime owns one pre-run hold, keyed by connection epoch and a monotonically
consumed gesture number. Recognition captures defaults and queues a stamped
target/model/deletion read through the existing store reader. Pinned admission
is checked before microphone permission and through ordinary storage/build/send
gates. Missing speech input fails without installing or downloading anything.
The Shell distinguishes missing and unloaded models from its received speech-input state.
An existing load can finish only while that same hold is live. Preparation uses
the store read budget and loading the existing speech load budget.

Microphone frames use an eight-packet queue. The data reader never waits on it:
overflow terminally fails the matching gesture while credit still progresses.
The source independently limits collection to 60 seconds. The Shell schedules
one status warning five seconds before that same deadline, only for the current
gesture while the source is collecting. The warning doesn't change collection
or release. The shell starts `start_ms` at its one microphone reservation. The brain allows
that same budget plus 60 seconds from the STT grant, before allocating audio buffers.
It allows `drain_ms` for remaining frames after both final count and physical stop.
The shell's drain watcher retains its existing
origin when the source leaves preparation or collection. These deadlines never prove stop.
Exact finalization moves nonempty PCM once to the existing STT owner. Nonblank
text becomes ordinary deletable user history with Hold origin, not a typed/Ask
watermark; blank results create no turn. No held-input path requests a screen.

New typed/Ask input supersedes an unsubmitted hold. Target/model/default/connection
changes and deletion fence admission before acceptance; selection cancellation
is scoped to its gesture. Either pipe ending fences the old owner before grace
controls drain. Only the matching authenticated physical-stop receipt clears
admitted device debt, including during grace; failure, timeout or a new session
cannot borrow uncertain ownership. A failed status write closes the connection.

Device debt retains the authenticated Shell process handle separately from the current
connection. Confirmed exit of that exact process clears its old debt; a live replacement,
reused PID or failed exit query cannot borrow that proof. The current process is checked
live before the retained old process when comparing a same-process reconnect.

The Shell reserves one metadata-only stop slot before queueing recognition. Confirmed
source completion changes it to a retained receipt, which is queued on the current outbox
even if its original Session has ended. Each new connection replays it once, including
after a Brain restart. Only `VoiceHoldStopAccepted` for that receipt, read on the connection that last
carried it, frees the slot; queueing, EOF and a new incarnation do not. While it is occupied,
another hold is Busy without hiding typing or opening another source. No PCM, KeyUp,
recognition or text is replayed. A redundant accepted receipt never restarts decode.

The Brain accepts a same-live-process matching gesture across epochs and acknowledges
processed receipts even when its debt is already clear. A different process's receipt
cannot clear a retained live peer's debt. During grace the stopped core can apply real
proof without an outgoing link; the Shell still replays until a later connection accepts it.

Held input uses the ordinary runtime turn-admission gate both before a microphone
permit and before decoded text becomes a run: initial scene recovery must be
described, outgoing data must be below its cap, and ending-run/cleanup debt must
have room. A closed gate ends that hold once as Busy without storing words or
starting a provider. PCM ingress, control processing and credit remain live;
there is no second queue of recognized words waiting for capacity.

### Input that cuts speech

While a queued pair speaks a reply, its hold and turn checks refuse new input until that reply's
quiet receipt is in. A left Ctrl+Alt hold, or a submitted question, cuts the reply the way Esc
does instead. Before anything can wait on a lock, each reads the
run the pair's speaker worker presents (`Session::speaking`: the run's speech evidence, published
when the run binds and cleared when the pair closes, so a terminal tail is still named): the
composer at the Enter, and the raw callback at the chord's key-down, through the accepted pair's
read-only `Presentation` in `Gates`. Each then asks the link about that run, in one read that
never waits (`text_block`, or `hold_block`, which also needs a pair open to holds): `Speech` when
only that run's speech keeps the input out, `Open` when nothing does, so the input goes the
ordinary way, and `Other` for anything else (a pending turn, a predecessor, a capture, a hold,
another active run, the pair), left to the ordinary refusal. A busy outbox or output owner makes
the input wait and ask again about that run alone, never about whoever speaks later.

The chord keeps that run and its key-down stamp (target, pair, choice) through recognition, which
binds them to its hold; a pair that then reads anything but that run's speech, or open, refuses
the cut. They are that chord's alone: the next chord, even one inside a tap's
double-tap window, reads the pair afresh at its own key-down. A tap, and the chord's `Warm`, take
no inhibit and stop nothing. Only recognition, or an Enter whose draft the runs model would accept
(`Runs::check_draft`, which builds no message: blank, size, offline, a New target's first turn,
turn capacity; for a custody box `Runs::check_claimed`, which also takes a confirmed replacement),
can stop the run. A recognized hold is refused before it stops anything, takes
Esc or replaces a waiting input when its stamp, input or generation went stale, or when an
ordinary hold would be refused for something outside its pair (`hold_refusal`): hold-to-talk off
or its model unavailable, though an unloaded model still takes holds; a screen change; or a stop
still owed. The pair's own blockers, its consent among them, are the exact `hold_block` read's,
so no wake takes the outbox's blocking lock. An Enter held for a pair still starting never cuts
speech.

A settings change that can end an active hold's consent, the four
`SettingsOp::changes_hold_consent` names, is classified once in the protocol: the shell's queue
and the brain's admission read the same rule, so a new such operation lands on both sides at once.

The stop is decided once, from the queue's exact active run (`SpeechPress::interrupt`): a live
run is fenced and its `Stop` or `StopScenes` queued before its speaker stops; a run whose
control ended stops at its speaker only; a run whose state hasn't reached the UI waits for it.
That route goes straight into Esc's stop (`stop_speech_as`), never reclassified from a lagging
view. A queue that no longer holds the run, or holds a successor, ends the input: nothing stops
or follows another run. For a hold, `hold_block` answers `Open` when the pair takes holds, even
once the hold's run left it, unless a stop went out for a later run. That one read is the hold's
readiness, never asked again, so a contended owner only makes it wait: a still-current hold whose
run went quiet on its own before the stop goes on without one. Until its stop is decided, any
other blocker it reads (`Other`: a pending turn, a predecessor, a successor, a reserved hold, a
consent answer, the pair) ends the hold, whatever an earlier read said; once the stop went out,
the drain waits for its quiet or deadline. A refused stop ends the pair.

One stopped run drains at a time, with a 3 s deadline and at most one input waiting on it. A
fresher input replaces that input on the same stop and deadline: an accepted Enter outranks a
hold recognized before it, and a later hold outranks the Enter. Keys up or Esc end only the
waiting hold, and a waiting hold keeps Esc. An Esc whose raw revocation took a recognized cut
hold's input is that hold's press alone (`native_cut_escape`), even when the hold's own cancelled
`End` or its drain removed it before the press is applied: it ends that hold, or is the admitted
hold's Esc, and never falls through to an ordinary Esc.
An accepted ordinary send drops a waiting question,
even when that send then fails. Once the stop went out, the drain stays until quiet or its
deadline, so a later hold or question still waits on it instead of being refused. The drain goes
on from dispatcher wakes, plus one recheck timer, because the quiet receipt, `RunEnd` and the
narration handoff don't all wake the dispatcher. Each wake checks the pair, the drain, the input,
a hold's ordinary eligibility and the queue's active run again, so a stop it deferred is never
sent for a hold turned off or revoked meanwhile. A hold goes on once its pair reads `Open`. Its
key-down `KeyDown` warm hint, held back while the pair spoke (the queue refuses one before the
quiet), goes to the brain first, so an unloaded model loads; a refused hint ends the hold. Then
its inhibit, binding, quiet claim and recognition run once, in the normal order. A question is
sent through the ordinary send once the pair would take it (`try_admits_text`, which never
waits); its draft stays in the composer until then. Any edit to the composer
(`InputEvent::Change`) drops the waiting question, so a draft edited back to the same words isn't
sent by the quiet; a fresh Enter waits on the same stop and deadline. A reset, a choice, target
or pair change, a closed draft or the deadline end the input too: a hold's unstarted generation
is discarded and a draft is left as it was.

shell-core's `voice/barge.rs` owns this rule for every shell. `Barge` holds the one drain (its run,
deadline, whether its blockers were read and whether its stop went out) and the one waiting input,
a recognized hold or the host's question. `Gates` keeps the input counters and what the raw callback reads:
the run being drained, the presentation and the epoch-stamped screen offer, as one `CutView`
snapshot its owner publishes whole. NativeShell's keys read it without waiting at chord entry.
A change to one field keeps the others; an unchanged offer needs no new publication.
`barge::enter` rechecks the original run at recognition, never the offer. A cut chord's
`session()` closure must still return `Some` at `HoldStarted`: the re-read refuses the chord
only for another pair or an `Other` read about its own run, never because
the ordinary readiness is still false over the speech it cut. On each wake the host gathers one
`PairRead` (the pair still current, the input's ordinary refusal, the `hold_block` or `text_block`
read, the queue's active run, `interrupt` over the drain's `press`, and readiness). `decide` turns
it into one decision in the order above, from a `now` the host passes. `resume` applies it: it
clears the drain and, for a hold that goes on, sends the held-back `KeyDown` and takes its inhibit.
What only the host can do comes back as steps: the notice, the stop of exactly that run (a stale
or refused one comes back through `stop_failed`), going on through the ordinary recognition or
send, and dropping the input with its notice. `wake` is the next wake the host owes, the 25 ms
recheck or the 3 s deadline when that is sooner. Keys up, Esc and cancel go to `drop_hold`, and an
edit or accepted send goes to `drop_typed`. The GPUI shell keeps its own frozen copy
(`presence/voice/barge_in.rs`) until it is removed (OSC-874). NativeShell's host is its pump
(shell-nsh.md, "The hold owner"), its question a `DrainSend` carrying the press's permit and
words, which go out once the pair takes turns; the box's field already holds them (custody.md).

```mermaid
sequenceDiagram
  participant In as Raw chord / Enter
  participant P as Presence
  participant L as Link and queue
  participant B as Brain
  In->>P: recognized hold or valid draft, worker presents run
  P->>L: hold_block / text_block(run), active_run
  P->>B: Stop(run) (live run only)
  P->>L: stop run's speaker
  L-->>P: quiet receipt, RunEnd (dispatcher wake or recheck)
  P->>B: KeyDown (a hold only)
  P->>B: VoiceHoldRecognized / typed turn, once
```

### Where a hold is decided

`shell-core`'s `voice.rs` owns the pending Hold once: its generation, stamp, session, source
stage, collection, release, screen ask, retirement wait, terminal notice and the run it became,
the last ended Hold, the notice and the words kept for a lost brain. Every field changes there.
A recognition's refusals (pending Hold, stale target or choice or pair, input fence, generation,
Esc lease) and whether it still fences the spoken run, each brain status, a release, the screen
release's vetoes (Off, then the offer its first input was seen under, then the pointer), a
recognition held back with its notice (hold-to-talk off, a queued pair's consent or a stop still
owed), who hears of an unused generation (nobody, the microphone gate, or its session as a
Stop), the near-limit warning, the source's acceptance and its copies, the physical receipt, a
run state, an end, a cancel and a lost brain each go through one method there, which returns the
step for the shell to apply. A receipt for a Hold that is gone returns nothing to publish; a
recorded end beats a clean receipt; only the exact packet count joins, and `KeyUp` goes once the
release, the join and the Hold's own inhibit retirement are all in. A native Esc press that
revoked a Hold's input takes that Hold's run from it, and after the shell applies its marks and
cancel the same value names the run to stop, only while it is still the one moving.

The shell (`presence/voice.rs`, `voice/source.rs`) samples windows, settings and the link, runs
the GPUI tasks, timers and microphone worker, applies each step, and reads the state again after
anything that changes it: a screen release checks the Hold, its pair and its lease again after
showing the display and again after telling the screen watch, right before the send, each time
through `permits`, which reads the input, Esc trust and lease fresh and never caches them. The
order "proof to the gate, then `VoiceHoldStopped`, then the receipt's step" stays on the source's
own task. What the source's events decide (a failed start, the near-limit warning, a lost mode, a
refused running receipt, the receipt and the `KeyUp` after it) is the hold owner's `source` in
shell-core's `voice/source.rs`, beside `forward`, which forwards packets and zeroizes a rejected
one. The capture inhibit's gates below and their dispatcher's decisions live in shell-core.

Key-down, recognition, the brain's status and a hold's end go through shell-core's hold owner
(`voice/owner.rs`), which borrows the state, gates, link, session and runs for one call. It
decides and writes to the link in today's order, and returns at most eight `Step`s the shell
applies in order: notices, view refreshes, the line and marks. What needs the whole shell comes
back as a `Ticket`: the shell hides the panels and calls `dismissed`, fences a spoken run and
calls `fenced`, or reads the screen offer and calls `begin`. So the steps now apply after the
call's own writes, in the same update: an end's cancel and drain come before its line stops and
its marks drop, and `begin`'s queued-speech check and `State::begin` before its marks change and
its line starts. Nothing observes either order.

A hold's ends go through the owner too: `cancel`, `revoked`, `quit`, `lose`, `run` and
`screen_changed` return steps the same way. Every path that clears the pending hold returns one
`TurnEnded`: `end` (which cancel, Esc and a refused or early run reach), `quit`, and the run that
takes the hold over. Session loss ends it through the cancel that follows `lose`.

A release goes through the owner's `released` (`voice/release.rs`). A hold that still shows the
screen comes back as a `Cover`: the shell stops the line and covers presence, and `covered` reads
the input counter after the cover, then returns a `Watch` with the stamped release facts, not
an authorized message. The shell starts the screen watch only if `holds` still passes.
`watched` reads the target again. Before sending the one `ScreenRelease` it compares the pending
hold's original offer with the offer now published by `Gates`, including the brain's revision and
the shell's publication epoch. A change of label alone keeps both. Losing the offer during watch
startup is final even if the same revision returns under a new epoch. Both rechecks
read a `Live` the shell passes by reference: the input's continuity, Esc trust and the lease.
NativeShell reads its Esc trust once, as the keys come up, so trust lost later isn't seen by a
release already in flight (shell-nsh.md). A `Cover` answered after its hold ended only gives its
lease back. A release with a `Cover` is `releasing`: its `KeyUp` and its `Stopping` wait until
`covered` refuses it or `watched` answers, so the brain has the `ScreenRelease` before the words.
GPUI answers both tickets in the same update, so its order is unchanged; NativeShell answers them
as the cover and the watch land, at most the lease's lifetime later.
A release refused after its cover logs `held speech input failed` with the guard that refused it:
the owner's own (`ScreenInputMoved`, `ScreenHoldEnded`, `ScreenTargetMoved`,
`ScreenLeaseLapsed`, `ScreenOfferChanged`, `ScreenReleaseNotDue`, or `ScreenReleaseSend` for a
control write that failed), or the one the host passes to `watched` for a watch that didn't start
or lapsed (`ScreenWatchNotReady` for a start refused only this time, `ScreenWatchNotStarted` once
its sources are gone, `ScreenWatchChanged`, `ScreenKeysLost`,
`ScreenDisplayChanged`, `ScreenSessionClosed`, `ScreenQuit`, `ScreenLeaseLapsed`,
`ScreenHoldEnded`).

```mermaid
flowchart LR
  in["recognition, status<br/>release, receipt<br/>run state, end<br/>lost brain, Esc press"] --> shell["presence/voice.rs<br/>samples facts"]
  shell --> core["shell-core voice::State<br/>decides"]
  core -->|"step"| shell
  shell --> apply["microphone, gates, link,<br/>runs, dock, marks"]
```

### Welcome's microphone check

At larger text sizes, Welcome stacks the microphone controls below their labels and wraps
long action labels so they stay inside the [scrolling body](onboarding.md#welcome-at-large-text-sizes).
In both Welcome and Settings, the microphone picker shortens only the visible trigger text; the
open list and the accessible value keep the full device name. At larger sizes, the voice preview
and idle rows move their controls below their labels when there is not room beside them.

Welcome's Voice step checks the microphone with shell-core's `voice::check::MicCheck`: one
session on the link's `CollectionGate`, heard and never sent. `open` arms the gesture after the
gate's latest and claims its start, and the host starts the same `MicOwner` a hold starts. A
hold or an earlier check that hasn't retired refuses it with "The microphone is busy", and a
hold the keys recognize during a check is refused at arming, so the two never share the
microphone. `hear` stores each chunk's level in the check's `VoiceLevel`, zeroizes the chunk,
says once when a chunk reaches `HEARD` (0.25, about -40 dBFS RMS, a guess until someone listens
on real microphones), and clears the level however it ends. It is the hold's per-chunk level
(`VoiceLevel::hear`) plus the zeroize `forward` gives a refused chunk.

Nothing reaches the brain or the output owner: no key-down, admission, PCM, stop message or
capture claim. So the check takes no capture inhibit: nothing it hears is kept or sent. Every exit is `end`, which cancels its generation
and never releases it, so the worker discards; Esc and Quit cancel through the gate as they
cancel a hold, and the 60-second hold limit and the start deadline bound a check the same way.
The host gives the owner's receipt to `MicCheck::receipt` for its notice. It needn't guard the
wait: a dropped `MicOwner` or a cancelled `receipt()` still retires the generation once the
worker joins (see microphone.md), so a window close, a lost link or a dropped task strands no
gate. The join receipt retires the generation and maps a failure to the hold's notices: a cancel, lost
session or deadline ends quietly, a closed or missing microphone shows
`hold-microphone-unavailable`, an unconfirmed stop `hold-unavailable`, the rest `hold-failed`.
`MicCheck`'s Debug prints its phase only.

In NativeShell the pump (`shell/check.rs`) holds the check, its `MicOwner` until the running
receipt is decided, and the `CheckView` the Voice rows show. **Check microphone** appears only
while the Voice rows list a microphone and this system's capture can run (`MicOwner::CAPTURES`).
The Mac requires allowed access, not just an unasked device list. Windows still permits a
check when its access API can't say. Losing the offer cancels a live check. A
press stops the sample and opens the check; Play ends it. The root (`check_source.rs`) watches
the running receipt, then runs `hear` off the engine and tells the pump `Heard` once and the
receipt. A check whose start deadline passed before it listened shows
`hold-microphone-unavailable`; the 60-second end stays quiet. Every way off the step
(`left_welcome_voice`) and `Shell::end` call `check_end`.

### The capture inhibit

Each held gesture has a gate (shell-core `voice/gates.rs`) from key-down until its retirement
is proved. The native callback takes the inhibit at key-down without waiting: a double tap's
second press moves the first tap's token, any other press acquires, and a busy owner or an older
gate not yet retired leaves the gate acquiring. With hold-to-talk off a press takes nothing. A
gesture that stops being engaged before recognition ends its gate. Recognition binds the token to
the hold's microphone generation; a gesture with no token gets no hold and leaves a pending one
alone. If input continuity is lost before deferred recognition reaches presence, only that
gesture moves to Ending with its unbound generation. The dispatcher retires its inhibit and
discards the unstarted generation, including when an exhausted transfer already moved the
gesture to Ending. An admitted hold or a successor keeps its own gate.

```mermaid
stateDiagram-v2
    [*] --> Native: key-down
    Native --> Recognized: recognized with a generation
    Native --> Ending: released, reset, superseded or transfer refused
    Recognized --> Admitted: the brain admits the hold
    Recognized --> Ending: skipped delivery, the hold ends, or its receipt comes
    Admitted --> Ending: deadline, refusal, the hold ends, or its receipt comes
    Ending --> [*]: retired on its proof
```

One dispatcher task per presence (`presence/voice/inhibit.rs`) runs shell-core's
`Owner::dispatch` (`voice/gates/dispatch.rs`) for UI-side acquire, bind and retirement, then
applies what it returns. The native callback, changes from the output owner, the microphone
receipt and the dispatcher's timer wake it through one bounded channel. A busy owner has an
attempt budget of three, with a wake 10 ms later as a fallback. The gates hold their wakes and
the admission deadline as instants: each pass reads one `now`, steps every gate, then arms one
timer for the earliest instant after it (`Gates::deadline`). The mode check before the start
reads that `now` too, so the GPUI host's test clock drives it.

Before starting the microphone, the dispatcher rechecks the session, settings, input and mode
and asks the output owner for a capture claim. Legacy has no playback device, so its claim
names the session's no-output epoch. A queued claim names the registered output of that pair
and requires the Hold admission checks above. The admission deadline bounds the wait until
start is reserved; wakes do not extend it or refill the attempt budget. The dispatcher
accepts the worker's `Running` receipt under the claim with copying still closed. It records
Listening before `collect` checks the claim again and allows copying. A release or session end
that wins before collection keeps copying closed, even when Presence gets the key-up late.

Retirement needs proof: `NoMic` if nothing was bound, `Unstarted` if the owner can discard a
generation that never started, and `Retired` once the worker's receipt arrives or the
generation finishes. A busy retirement retries. The dispatcher keeps the inhibit while a
queued stop is pending or Esc is still being resolved, so releasing capture can't overtake
that stop. On a speaking queued Hold it sends KeyUp only after both the Joined receipt and
successful retirement of that gesture's inhibit. A refused proof leaves the inhibit held
and shows `hold-unconfirmed` once no Hold is pending.

### Held words after a lost brain

Recognized words exist only in the brain until their turn is stored, so a brain lost in
between would lose them. The shell keeps a copy until the brain says the turn is stored, and
puts it back as a draft if the brain is lost first.

```mermaid
sequenceDiagram
    participant S as Shell
    participant B as Brain
    participant D as Store
    B->>S: HoldWords (data, at most 16 KiB)
    B->>D: BeginTurn
    B->>S: RunState Thinking (control)
    D-->>B: TurnStored
    B->>S: HoldStored (data, same FIFO)
    Note over S: the copy is dropped here and nowhere else on success
```

- **The brain** sends `HoldWords` in the pass that takes the decoded text, before the words
  wait for a picture. Words over `MAX_TRANSCRIPT_BYTES` (16 KiB) aren't sent and the hold goes
  on as before. The coordinator turns `TurnStored` for a held run into a receipt that names
  the hold's key, and the runtime sends `HoldStored` only when that key's connection epoch is
  the live one. `StoreFailed` and Thinking never send it.
- **NativeShell** keeps them in custody, by the rules of a sent message: a Stop, an Esc, a switch or a newer
  hold doesn't drop them, and they come home once the brain won't keep them or is lost
  (custody.md, "The spoken path"). The next two points are the GPUI shell's.
- **The GPUI shell** keeps one slot (`shell-core`'s `voice.rs`, held by `presence/voice.rs`): the session, gesture, target, whether
  the hold asked for a picture, and the words. See [Presence](presence.md#held-words-after-a-lost-brain).
- A hold whose input was revoked after recognition (Esc, a choice change, or a Show Screen change
  on a queued pair) never gives its words back: the link remembers whether the copy's own gesture
  was revoked, and a loss then drops the copy without a notice. Legacy and queued holds share this.
- A [privacy clear or erase](runs.md#clearing-kumos-chat) drops the copy for what was cleared
  before the shell can recover it, including when the brain may have committed without replying.
- Nothing is resubmitted. The words wait in the composer. The copy's lifetime is bounded by
  events, not time; in the GPUI shell a failed or interrupted held run drops it.

Two limits are known. A brain lost before `HoldWords` reaches the shell still loses the words.
Between the store's commit and the receipt reaching the shell, the words can be both stored
and given back with a "Not sent" notice. No hold identity goes into the store, so the shell
can't tell those apart. A pair the shell ends itself (NativeShell's `Shell::pair_lost`) leaves
the brain running, so a turn there is likelier to be stored and also given back than after a
crash. A scene control refused on a pair the link had already closed gives the words back at once,
so a receipt still queued behind it comes too late to stop them.

The STT owner publishes serving-ready before Loaded in the same mutex-protected
transition, after checking the current ask and shutdown. The serving loop retains
its worker-loss check before decoding. A prepared
hold waiting on that load can admit the same owner immediately; Loaded never
promises readiness that only a later serving-loop iteration will establish.

Finalization controls check the existing hold deadline before changing audio or
granting a drain/decode budget. A late matching stop still clears physical device
debt, but neither it nor a late KeyUp can revive an expired input.

Shell installs the native gesture fence before GPUI deferral and retains one metadata-only
handoff through admitted source start, physical receipt/count and the matching Hold-origin
run. Per-session liveness closes at either pipe edge. Accepted target/model/account/speech
mutations revoke logical input before enqueue, with a monotonic choice revision to detect
changes away and back. PCM wrappers scrub rejected or dropped queued packets and never count
as typed submissions. Local status, source finalization and ordinary chat are not a second
transcript store or retry queue.

Deferred native typing and Escape retain their original input owner. Superseded typing
cannot open over a newer hold, and an old native Escape can cancel only its captured gesture.
A raw Escape without a hotkey loses that captured owner at key-up; focused-panel Escape
still acts on the current input immediately.

Preparing/loading, Listening, stopping, transcribing and thinking reuse the existing dock,
status and text views, with localized accessible status text. Only matching live Admitted
opens the source; Listening follows the owner's acceptance of that source's Running receipt
and precedes any copy, which opens only afterwards under the same claim. Thinking
opens the ordinary answer panel without activation or injected focus input, and re-places a
resting drawing clear of it before the next paint. Answering hands off to ordinary Runs. Only a
run's first state carries its origin. Runs owns the handoff and reports adoption, ending or
refusal to shared voice state. Voice keeps the adopted run's receipt for later progress,
delayed Esc and word recovery; it cannot adopt a run from the origin on its own. Answering,
Done, Failed or Interrupted end the hold without a speech notice, since the run's own error
or stop speaks for it.
If Runs refuses the matching first state, the hold leaves Transcribing, shows the existing
failure notice and returns Esc to the ordinary order. A numeric fence and a Stop already sent
for a run not yet named both refuse its adoption; no second Stop is sent. The individual
stop fence stays until any buffered output has been classified, even if the first state
is already terminal. If native
input already owns the matching gesture and session's deferred cancel, it alone dispatches it;
a refused send on that connection still aborts the pipe. A recognised hold refused at admission
always shows a notice, busy, disabled, unavailable or failed
by cause, including one first recognised at its release, whose gate has already closed. While
the onboarding window shows, the native fence drops a hold before recognition, so it is never
refused and shows nothing. One already recognised when the window opens ends through
`cancel_voice`: cancelled at once if it isn't recording yet, otherwise stopping until its
microphone has joined ([onboarding](onboarding.md#hold-to-talk)).

The 300 ms hold deadline is a native one-shot timer. On Windows that is `WM_TIMER`, the lowest
priority message, so a busy UI thread can delay it past the release. Shared gesture code also
schedules the same deadline on GPUI's timer, whose wake is a posted message; whichever arrives
first recognises the hold and the other finds nothing due. Auto-repeat of a held chord key also
advances the gesture, as a backstop that comes only after the keyboard's repeat delay.

In NativeShell Chat, a box press goes through custody's `press`, then `Runs::check_claimed`,
before a speech cut or a send; `typing::decide` stays for card replies and repeats.
While an adopted Thinking hold is pending, `Runs::next_slot` returns `Busy`. The box keeps
its words without cancelling the hold or scheduling a retry. After Answering takes over or
the hold is cancelled, a fresh Enter checks admission again and can interrupt speech
already playing. GPUI's `send_draft` calls `cancel_voice` to cancel the hold and drain
any owed gesture cancel before `typing::submit`. This is separate from the legacy rule
in [Runs](runs.md#the-shells-input-target): a typed submit can supersede an unadopted
hold but must wait for its cancel to drain.

Cancellation keeps a recording owner until true completion; an unconfirmed source remains
unavailable, through a repeated cancel too, rather than claiming stopped or allowing
replacement.
No-Running start failures take their notice from the true stop result, not a manufactured
user cancellation. Confirmed unavailable/unsupported microphones have a dedicated notice;
only unconfirmed source cleanup uses the microphone-active restart warning.
When a late receipt confirms cleanup, its confirmed notice replaces that warning without
reviving the terminal hold or transcribing its expired audio.

The Shell data writer serializes into one caller-owned zeroizing buffer and scrubs all
bytes written into it after success, encoding refusal or a partial/failed write, then clears
its length. Earlier frames' written bytes are already scrubbed; each frame's cleanup is
proportional to that frame, not the retained capacity. Writer exit or unwinding scrubs the
whole owned capacity. Frame headers, payload caps, packet drop and credit ordering are unchanged.
This does not erase bytes
already written to the pipe, allocator/OS copies or native speech-runtime storage.
