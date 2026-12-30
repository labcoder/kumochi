# Anthropic Messages transport

A2a supplies validated request bytes, closed error recovery and a route-typed TLS connector.
A2b adds one bounded Messages attempt and reader. A3 owns engine selection, request content,
request encoding and activation. A3a adds bounded block/tool assembly and literal usage,
without activating an engine or promising thinking replay; this transport cannot fetch a key.

`MessagesBody` requires a model slug, nonempty user/assistant messages, `stream: true` and
`max_tokens: 8192` (`request::MAX_TOKENS`). It retains structured content and tools without
interpreting arguments.
Only the supported top-level fields are accepted. Optional effort belongs in
`output_config.effort`. Tools are client tools only: absent or `custom` type; server-tool
discriminators are refused. Both request and streamed-error JSON are length-counted without
allocation, then serialized into a fixed-size zeroizing buffer without growth.
Exactly one ephemeral cache breakpoint belongs on the last system
block, or the last tool when there is no system prefix; dynamic message blocks cannot carry
one. Serialized requests are bounded to 16 MiB, and Debug prints only their byte count.

`AnthropicTls` uses OS roots, HTTP/1.1 without early data, and the fixed
`api.anthropic.com:443` host for both the connection and SNI. It implements the
sealed `AnthropicConnect` marker; the Responses connector does not. The Messages attempt requires
that marker rather than accepting an arbitrary connector or URL. Tests inspect an in-memory
ClientHello; they make no provider call.

`ProviderFailure` classifies a bounded body once, then drops it. It keeps the status, closed
category and whether the object was a whole refusal, separately from proof of delivery.
Only authentication rejects the key. Permission, size and billing failures have separate
messages. Only the exact legacy 400 credit error says the account ran out of credit.

Two [spending limits](https://platform.claude.com/docs/en/api/rate-limits#spend-limits) look
like other failures. On a 400 `invalid_request_error` only the documented organization or
workspace sentence start, at a word boundary, names a customer-set limit. On a 429
`rate_limit_error` only `error.details.error_code` of `enforced_spend_limit_reached` or
`contract_spend_limit_reached` names a tier or contract cap. Neither offers a retry of
a rejected message. Both permit local fallback under the same delivery checks.
Other rate limits and overload advise retry later.

A 400 `invalid_request_error` with the one sentence Anthropic
[documents](https://platform.claude.com/docs/en/api/errors) for a model that needs data retention, in
any letter case, is `AnthropicRetention`. It carries no action, since none opens the model picker;
the saved message's row in Chat does. Unknown text stays a generic request refusal. Context
exhaustion in a stop reason is `Exhausted`, with an answer-limit catalog key and no Retry
action. Premature EOF stays `Truncated`, with connection-retry advice. No error mapping
retries, changes key state or forwards provider text. A streamed `error` event is classified
from the event as the reader already read it, never from a second parse of its bytes.

The shared provider-neutral SSE framer enforces 1 MiB line and joined-event bounds and a
16 MiB stream bound. It emits joined data bytes until its consumer stops; it does not parse
JSON or recognize terminal events. The Responses reader keeps its own existing semantics.
The Anthropic reader forwards known events in order, ignores bounded pings/future types and
counts only `text_delta` toward its 1 MiB visible-text cap. It completes only on `message_stop`
after `end_turn`, `tool_use` or `stop_sequence`.
Nonterminal `message_delta` events with an absent or null stop reason are forwarded without
changing the last recorded reason; `message_stop` still requires a recorded supported reason.
Token/context exhaustion and explicit refusal forward their final delta before failing, and EOF before completion
fails. Malformed or failed streams stay failed on every later feed; a later valid stop cannot
rescue them. Completed readers emit no more events. A3a validates the block/tool and usage
payloads it assembles.

## One attempt

The runtime transport uses the same fixed TLS host for catalog checks and
Messages. Catalog checks have a 15-second deadline including connection, headers
and body; an absent transport sends nothing. Catalog and Messages have separate
process-local allowances checked before connecting. Finite allowances apply only
when configured in a debug build; an unset allowance or a release build has no
transport cap. A supervisor must account for any cap across restarts. Each live
authority has a revocation fence; a Messages offer on another tag is refused before
it reaches admission. The fence orders revocation with connect and I/O polls, so
no new transport start or byte acceptance on the retired key can occur after the cut.
Already accepted bytes cannot be recalled. The production brain serves this engine for a chosen
Anthropic model.

The caller supplies its validated body, key, admission future and shared run/live budgets.
After admission, the transport reserves the run budget then the live budget before connecting.
A live-cap refusal can conservatively spend the run reservation; nothing refunds a failed,
cancelled or uncertain attempt. Retrying requires another admission and consumes another unit.
On the key route the run budget is the run's attempt allowance: 17 Messages attempts, kept in
the runtime per run and shared by every `Live` the run's sends use, so a rebuild that replaces the
owner keeps what the run has spent. Every key send of the run charges it before connecting:
foreground rounds, continuations, inline compactions and the job the run's end starts. Every key
job is attributable, because the coordinator grants a job only for the run it names. A later run
gets a fresh allowance, and an earlier run's late send gets none. The attempt after the last is
refused as `Spent` without a connection. A refused foreground round ends the run with the
existing failure text, a refused inline compaction fails it through the generic engine-failure
path, and a refused background job leaves the run's `Done` as it was.

Seventeen is a spending policy for a pay-per-use key, not a proof that every legitimate run fits.
It is the allowance for an ordinary run at the coordinator's limits:

| Sends | Count | Limit |
| --- | ---: | --- |
| Foreground rounds, continuations included | 8 | `MAX_ROUNDS`; a round that still calls at the eighth fails as `Budget` |
| Inline compactions | 8 | one per round since its last normal admission |
| The job the run's end starts | 1 | a title, or Kumo's compaction |
| **Total** | **17** | `RUN_ATTEMPTS = 2 * MAX_ROUNDS + 1` |

Some schedules can need more:

- **A task's title, then its compaction.** A successful title write hands over to the same run's
  compaction, so a task's end can start two jobs.
- **A voided round one rebuilt after a deletion race.** A history tool reads a task outside the
  sent sources, the task is deleted before the read settles, and the coordinator voids the result
  and builds the same round again with a fresh body. The sent-source check doesn't cover that
  task, so a run can repeat this up to its 16 tool starts.
- **A second inline compaction after a rebuild.** The one-per-round check holds only since the
  round's last normal admission.

Nothing queues a retry of a skipped job. It is eligible again on a later successful run if the
thread, route and job conditions still allow it: a later run must end `Done`, with no newer run
current and the route ready. The title job asks while the task still has its first-words title,
and compaction reads whatever backlog is still uncovered. Without such a run, a task can keep its
first-words title and its history can stay unsummarized. The process allowance still applies
after this one.

The attempt accepts only `AnthropicConnect`, fixes `POST /v1/messages`, sensitive Bearer bytes
and API version `2023-06-01`, and uses no proxy, redirect or fallback. Request bytes are wiped
on drop. A connection is closed after every attempt; no pooling/drain path is needed. Upload
and connect share a 10-second deadline. The admission lease settles only after the upload
flushes or the socket closes, including early refusal and cancellation. It's told of a write
once one was attempted on the connection, so a send that never wrote settles unsent. Each writer
poll goes through the lease's admission, which a closed picture grant refuses. A pictured body
under a lease with no picture grant is refused as a request failure, before any budget is spent
or a connection opens. A refusal before any poll was admitted ends the send as `Rebuild` with
nothing written, and the round as `ReceiptOrdered`, so the unsent receipt decides what follows
and the stream's end can't read as a truncation. A refusal after an admitted poll ends it as
`Withheld` and settles it as written, and the coordinator ends the run by why the grant first
closed; a connection that fails on its own after a write was attempted stays `Transport`. One
that never opens in time, or closes before any write, ends as `Unreachable`: nothing was sent.
The reservation orders writes only: it doesn't check who receives the bytes, and it can't recall bytes an admitted poll already handed
to TLS or the kernel.

Headers and body reads have a 60-second byte-idle deadline; pings reset it. A separate
10-minute content-idle shortcut prevents an empty ping stream from living forever, pending
approved live gap measurements. Each downstream-capacity wait has its own 60-second bound;
unread pings cannot extend it. If content-idle expires during a capacity wait, the failure
remains Transport rather than BackpressureTimeout. Receiver closure stops the attempt, and dropping the attempt
cancels all its owned I/O without a producer task. Refusal bodies are bounded to 1 MiB and
10 seconds. A 401 is the key's refusal from its status alone and retires the key at its head, so
its body is never waited for: only one that arrived with the head can prove anything. Only a whole
Messages error object, with nothing but its `request_id` beside it, in a response that began after
the flush is `RejectionOrigin::Whole` ([responses.md](responses.md), "What a refusal proves"). Closed errors expose no provider text or request/key material.

Request/error fixtures are explicitly synthetic public-reference shapes, not provider
recordings. Bounds, redaction, invalid envelopes and narrow credit recognition are tested
offline. No owner credential, live API behavior or macOS behavior has been verified. The
interleaved synthetic parsing measurement is recorded in the pull request body; it is not
provider latency or end-to-end throughput.

## Bounded mapper

`engines::anthropic::Mapper` consumes the reader's events for one round. It requires a
message start, unique block indices and tool ids, matching delta kinds, and one stop per
block. A validation failure is sticky, but the reader's Exhausted, Refused or Provider
ending takes precedence. Empty initial text is skipped; other text becomes TextDelta.
A text block's stop queues TextClosed once no text block is still open, charged like any
queued event.
Exact `draw` becomes Draw and every
other bounded tool name becomes Unknown. The coordinator alone decides offers, charges
calls and dispatches. Tool arguments use concatenated fragments, or the start object when
there are none, ignoring empty argument fragments, and must be a complete JSON object,
with no member name repeated, before ToolCallReady. A start object with members (however it is spaced) is also queued as one
ToolArgsDelta before ToolCallReady, so a streamed `draw` sees the bytes its Ready names.

Thinking and redacted thinking become private Opaque items indexed in provider order;
an absent initial signature waits for signature_delta, and thinking stopped without a
signature fails closed. Unknown/fallback blocks are skipped without copying their payload.
The mapper caps blocks at 64, retained plus queued content at 1 MiB, and each Opaque
item at 256 KiB. Each queued event carries 64 bytes of overhead, including zero-length
events, with 64 bytes reserved at message start for final Usage. Events have no
per-read event-count cap, so a dense 16-KiB read can deliver all
its deltas. Taking events transfers ownership before the next read.

Usage fields retain literal nonnegative u32 counts; absent fields and null input/cache
fields preserve earlier counts, while output_tokens stays strict. Cumulative counts cannot
decrease. On success or a final exhaustion/refusal delta,
the mapper stages one Usage with `first_request: Some(whole)` before the caller emits
Finished, including when an exhausted/refused round has truncated tool arguments.
Premature EOF emits no Usage because its snapshot is only a lower bound. A stalled
consumer during delivery can still replace the semantic failure with a delivery timeout.
There is no usage persistence, retry loop, key access, runtime router or replay contract
in A3a. Those integration decisions belong to A3b.

## The request body

`engines::anthropic::encode::admitted_body` turns the store's `ModelRequest` into a `MessagesBody`, whose
envelope check (`MessagesBody::from_json`) runs on the exact bytes it sends, and the run's
`Conversation`, the exact request a tool round continues. The body holds: `model`, `max_tokens`
8192 (the envelope's cap, including thinking), `stream: true`, optional `output_config.effort`, the tools
as `name`, `description` and `input_schema`, and the instructions as the one system block. That
block carries the only `cache_control` breakpoint, so the tools and the instructions are the
cached prefix and stay identical across turns. The body has no `thinking` field, so the listed
models use adaptive thinking. A reply can carry signed thinking blocks before its calls.

The coordinator admits the selected model and pins the requested effort only if advertised.
Otherwise it omits the field for the provider default, even if the catalog later adds the
level. The encoder takes that decision unchanged. A tool continuation keeps the sent prefix,
including its effort or absence. Withdrawal of the model or explicit level in a ready catalog
fails with `ModelUnavailable` both before a continuation is built and at the send grant,
including after picture authorization. The body stays unsent.

The cap is sized from recorded replies, not derived from a bound. At 2,048, Haiku 5.5 spent up to
1,966 tokens thinking and was cut off before or while writing its `draw` call; the largest drawing
recorded took 1,128 tokens. 8,192 is about 2.6 times the two together. Messages bills the
tokens a reply generates, so a reply that ends on its own costs the same; only one that would have
run past 2,048 can cost more, up to four times as much. The envelope accepts one value, so the cap
is the same for every request, including ones with no tools. A reply that still reaches the cap
ends as `Exhausted`.

Input items become content blocks, and neighbouring blocks of one role merge into one message,
since Messages wants roles to alternate:

| Input item | Block |
|---|---|
| a user message | a user `text` block |
| a developer message (summaries, notes, the screen lines, the compaction prompt) | a user `text` block that starts `Kumochi note:`, since Messages has no developer role and the system block must stay the same |
| an assistant message | an assistant `text` block |
| a stored call | an assistant `tool_use` block whose `input` is the parsed arguments |
| a result | a user `tool_result` block |
| a native item | rebuilt from its known fields on the assistant side: a `text` block with its text, or a `tool_use` block with its id, name and object input; the build passes only this connection's |
| an image | a user `image` block holding the JPEG as base64, in its place among the user's blocks, after a `text` block naming it when there are several; only while the key's picture switch is on |

Empty messages are skipped. The `Kumochi note:` label tells the model where a line came from;
it carries no authority, and a user who types it is still the user. Nothing is built for:

- a request with no model, a model on another connection, or no instructions;
- an empty conversation, or one that ends with the assistant, which would ask for a prefill;
- arguments that aren't one JSON object;
- a call id or tool name that isn't 1 to 64 ASCII letters, digits, `_` or `-`;
- a native item other than those two blocks, with exactly those fields (a thinking, image or
  document block among them, since stored items never carry thinking);
- a call that isn't answered exactly once by the results that open the next user message, a
  result anywhere else, or an id called twice. Nothing is moved to make a pair;
- an image while the key's picture switch is off; an image that isn't
  one sealed capture of at most 2 MiB; an image in another message than the first, or right after one
  with no label between them; or an image a result would follow in its message, since results lead it;
- a serialised body over the 512 KiB bound, counted without its pictures.

The key's picture switch ships on. A screen hold can only build a pictured request when the
current verified key's fresh catalog explicitly reports image input support for the exact
offered model. An unavailable picture doesn't prevent a text-only request.

A picture never sits in a `Value` or a plain string. The bound and the envelope check see the
body without any. Then their blocks, fixed JSON and base64 that need no escaping, are written into one
zeroing buffer of the final length (`MessagesBody::spliced`), and the body is marked as pictured.
The 16 MiB request cap still holds, and a compile-time check shows a body at its bound with the
most and largest pictures fits under it. These checks cover the bodies the encoder writes: the bound and the
envelope see its skeleton, and only a body it marked as pictured meets the transport's grant
check. The raw constructors aren't a way around that: `MessagesBody::new` exists only in tests,
and `from_json` only for the encoder.

### Tool rounds

A round that called tools continues its run's `Conversation` with `encode::next`. The context
isn't built again: the next request is the last one unchanged, then the round's reply as one
assistant message, then the results as one user message. Each signed block is bound to the
system text, the tools and every message before it, so a rebuild, which refreshes the drawing
digest, would invalidate it. A picture the first request carried goes again, in the same place,
only while the switch is still on; otherwise the round builds nothing.

Only the round's own mapper supplies the reply. The run makes it with
`Mapper::answering(&conversation)` before the stream's first callback, which binds it to that
request's `Prefix`; each built request gets its own, so a rebuild of the same input is another
one. When the stream completes, `Mapper::reply` hands the whole reply over once: every block in
output order, exactly as it came. Every event is read once, by the literal reader below, and
the reader and mapper decide everything from that one read. The transport makes a fresh reader
for each stream, keeping what `Mapper::capture` names: only a bound mapper's keeps each
`content_block_start` event's bytes, and an unbound stream keeps none, with the same checks
either way. The mapper keeps every member of a block's start as written and in its order (a
call's `caller`, a text block's `citations`, a field this route doesn't know) and sets only the
fields documented deltas stream: `text`, `thinking`, `signature`, and `input` when fragments
came. A streamed field the start lacked comes last. `Reply` has no constructor or field outside
the mapper, and the coordinator adds only the matched results. This is run memory only: the
store never gets a raw block.

There's no reply when the mapper can't put a block back as it came: an unknown block, a start
that isn't an object, an empty text block or empty redacted data (Messages refuses both), a
initial input with members that fragments then follow, or content already in `message_start`. Nor
after a failed or partial stream: a member name repeated anywhere in an event or a call's input,
an id or name that isn't a string, an unknown delta, unsigned thinking, a block left open, a
missing index, or EOF before `message_stop`, even after closed blocks.

Tool input stays text from the stream to the wire. On a bound stream the tool runs with the same
bytes the reply sends back: the fragments, or the start's `input` as written when none came.
`Conversation` keeps its messages as JSON text, read back literally only for the pairing and
role checks, and `MessagesBody::from_json`, which only the encoder can call, checks the envelope
and then sends those bytes. The literal reader refuses a member name repeated in any object, and
reads every name as a plain string, so it never takes an object for serde_json's embedded raw
value. That holds in a workspace build too, where another crate turns serde_json's `raw_value` feature
on; the brain doesn't ask for it. The 512 KiB bound applies to the final bytes. A 30-digit integer or a long
decimal goes back as the model wrote it. Whitespace between members and the escapes in streamed
text may differ from the stream, since the provider's prefix check compares parsed JSON. An
unbound stream's start-only input reaches the tool as its parsed value written again, as before,
since nothing from that stream goes back as a reply.

Nothing continues, and the tool flow ends with a local refusal, when the reply answered another
request, or the next request would go on another sign-in tag or model. A `Prefix` means the
request was built, nothing more: whether the run may still send, after a withdrawn source, Stop
or a lost owner, is for the live owner to decide. A source deleted or withdrawn during the run is
never sent again just to keep a signature valid.

Signed thinking lives in the run's memory only. It isn't stored, and a later run replays the
earlier ones' text and call pairs without it. Anthropic allows this: prior turns' thinking may
be left out outside an open tool call, as long as no block is left out between two that are
kept. The next model loses that reasoning, as it loses tool details the answer never stated.
A reply without a call, a call without exactly one result, or a repeated id within one
call group builds nothing. A later completed group may reuse an id.

### Models that refuse a changed history

Fable 5.2, Opus 5.6 and Sonnet 5.6 answer a request with a 400 when anything before a thinking
block it sends back has changed ([prefix checks](https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks));
the 5.5 models and Fable 5.1 only might. A tool round never changes it: `Conversation` appends to
the bytes already sent, thinking blocks with empty text included, and a later run sends no thinking
at all. The other settings these models refuse are ones the body never has: `thinking` turned off,
a forced `tool_choice`, sampling parameters and a prefilled answer. They do take structured outputs
and `strict` tools, whose schemas have rules of their own; Kumochi uses neither.

Facts read 2026-12-22 from Anthropic's pages for [Fable 5.2](https://platform.claude.com/docs/en/models/fable-5-2/overview),
[Opus 5.6](https://platform.claude.com/docs/en/models/opus-5-6/overview) and
[Sonnet 5.6](https://platform.claude.com/docs/en/models/sonnet-5-6/overview), and from
[effort](https://platform.claude.com/docs/en/build-with-claude/effort):

| Model | Context | Output | Effort levels | Default | Pictures |
|---|---|---|---|---|---|
| `claude-fable-5-2` | 1M tokens | 128K tokens | low, medium, high, xhigh, max | high | yes |
| `claude-opus-5-6` | 1M tokens | 128K tokens | low, medium, high, xhigh, max | medium | yes |
| `claude-sonnet-5-6` | 1M tokens | 128K tokens | low, medium, high, xhigh, max | medium | yes |

The table is for readers. The picker's levels and the picture answer come from the key's own
catalog. [Newly reviewed models](accounts.md#anthropic-api-key) must also report room for
the 8,192-token output cap. The 512 KiB body bound doesn't change with the model.

Fable 5.2, Opus 5.6 and the older Fable 5.1 also run only where the key's organization or workspace
keeps data for 30 days, unless Anthropic exempts it
([data retention](https://platform.claude.com/docs/en/manage-claude/api-and-data-retention)). The catalog
doesn't say so; the first request does, as `AnthropicRetention`.

### The live owner

`live::Live` plays each key round in one call: it builds the body, binds the round's mapper to
it, feeds that mapper the stream's own callbacks and takes the transport's real ending. Each
read's text, call and usage events go to the coordinator before the next read; the mapper's items
don't. A round that completes on `tool_use` with calls made ready is a tool round; any other mix of
stop reason and calls fails locally (`Protocol`) and keeps nothing. A tool round's calls go out as
`KeyCall` events, each an `encode::ToolUse`: the type, id and name of a `tool_use` block of the
reply, and its input as the JSON text the reader read, nothing else. They must be the calls made
ready, in order. The store takes this route's items only as `ToolUse` (`append_round` refuses the
route). Ordinary calls retain their input byte for byte. Projected and stored call inputs have the same depth limit:
at most 96 nested objects and arrays, including the input object, so the enclosing Messages
request fits the JSON parser's recursion budget. The reply, with the request it answered, stays
in `Live` for the run's next round.

The next round takes it once. Its body is `encode::next` over that request, that reply, and the
results the rebuilt request ends with: those right after the round's own stored calls, exactly
one for each held call, in call order. A missing, repeated or extra result, or stored calls other
than the held ones, refuse the round locally; nothing else of the rebuilt request is sent. A
later round with nothing to continue fails with a local refusal before anything is sent: after a
rebuild answer, a refused send, another run's round, or with no reply kept at all. The coordinator
identifies jobs and inline compaction explicitly; they build afresh and do not take the held reply.
Once a key run has a send grant, withdrawal of a carried history source or screen ends the run
and closes its fence. Rebuild, Stop, link loss, credential mutation and terminal completion retire
the owner, including any reply it held between rounds. A late task cannot put one back.

A Key run whose granted write carries protected material, a picture or a protected drawing
digest, is marked for the rest of the run, even after the picture is withdrawn. A later round
resends its first request, so only the digest that request carried counts. The call ledger and native round both store a fixed result instead of
the original result. A stored Draw call has an empty record array; other calls keep an empty
input object because their free text can also be derived from the picture. The stored call's
envelope records the model, outside the provider JSON. The coordinator keeps the original
results in memory for the exact same run's continuation. Any recall result is rendered from
its references in the continuation's read transaction, as it is for an ordinary result.

Later turns replay only complete typed groups under the same connection tag. The exact
original slug must also have a current picture fact to receive the scrubbed form of a
pictured call and result; other slugs, or a missing fact, get an empty input and a fixed
unavailable result with the same pairing. A changed tag or malformed group replays as
transcript text without native items. This does not change conversation text: screen-step
narration saved as assistant text can follow the thread through later context, recall and
summaries. The Key picture switch stays off.

The same mark stamps every scene the run draws, on the screen or an overlay, with that
recipient: the route, verified account generation and model the protected material was sent
to. The drawing digest lists a stamped scene only for that recipient, and only while that
model's catalog says it takes images. Other recipients get the public line, which lists only
scenes no protected run drew. A later step from a protected run stamps a public scene; an
unprotected step never clears a stamp; a scene stamped for two recipients or a screen scene
without one is in no outbound digest. A step's recipient is read once, when it is admitted,
and both its stored marker and its live stamp use that value, so a run that ends while the
step is being written can't leave the scene public. After a restart a scene is public only when every run
that drew it is marked public ([store](store.md), `runs.protected`); any other stays visible
and reaches no model. So a protected scene leaves context after a restart, even for the model
it was drawn for. Scenes from before that marker lose their model context once, at the upgrade.
Send admission rechecks
the recipient's image fact and that every private scene its digest lists is still live, unchanged,
and eligible. A true Key continuation (not a standalone inline compaction rewrite) validates the
original round-1 carried private scenes and latched authority instead of round 2's fresh digest,
because the continuation resends round 1's held prefix verbatim.
A listed scene that the user or the shell clears, or whose card the user closes, is no longer
checked if it was still as it was listed: that recipient already has it, so the answer goes on and
the resent prefix still lists it. One that had already changed, failed, been replaced or been pushed
out keeps stopping the run, whatever clears it afterwards, as does losing the image fact, the
sign-in or screen sharing.
The granted send carries a revocable grant too, checked before every write and flush poll in
`ModelConn::upload` (zero request bytes are written if closed before the first admission; bytes
already admitted into TLS or kernel buffers cannot be recalled), and closes when the image fact,
the key's sign-in or the Key picture switch goes, when showing the screen is turned off (removing
private overlays from outbound digests while keeping them visible locally), when a carried drawing
changes or queues a failed cut, or when the run ends ([engines](engines.md), Picture grant). Taking
a listed drawing off the screen, by a clear or by closing its card, stops only a first request that
hasn't been written yet, which is then built again without it. It never stops a continuation.
