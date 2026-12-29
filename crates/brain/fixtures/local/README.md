# Local Chat Completions fixtures

- `synthetic-ollama-pull.ndjson` is hand-written after Ollama's pull API, with the Light model's
  layer sizes, invented progress and omitted cached layers. It isn't a recording.

- `synthetic-llama-server-text.sse` is written by hand in the shape llama-server documents.
  It's not a recording.
- `synthetic-documented-tool-call.sse` is written by hand after LM Studio's streamed tool-call
  example: the first delta carries the call's index, id, type, name and empty arguments, later
  deltas its index and argument pieces with the rest null, then `finish_reason: "tool_calls"`.
  `synthetic-whole-tool-call.sse` is the same call whole in one delta. Neither is a recording.
- `llama-server-b12774-text.sse` was recorded from llama.cpp's `llama-server` b12774 (CPU build)
  serving LFM2.5-1.2B-Instruct Q4_K_M as `local-model` on loopback, with temperature 0 and seed 1.
  It ends with a `timings` object and no `usage` object.
- `ollama-0.40.19-thinking-text.sse` was recorded from an isolated Ollama 0.40.19 instance with its
  own models folder, home and port, serving `openbmb/minicpm5-2b:q4_K_M` as `local-model` on
  loopback, with temperature 0 and seed 1. It streams `reasoning` deltas before the answer and has
  no `usage` object. To fetch the same build and model again: Ollama 0.40.19's
  `ollama-windows-amd64.zip` has SHA-256
  `0114b9f103d783b96f14390cf7f11d0fa360040b3ee9941f370fdee503cca308`, and the model tag is
  `openbmb/minicpm5-2b:q4_K_M` (digest `71a44e98400f`).

Both recordings answer the request the adapter sends (`model`, `messages`, `stream`) for the
single prompt "Reply with exactly: Hello from loopback." Each was the only request sent, with the
model loaded offline. Ids and `created` times are replaced, along with llama-server's
fingerprint build hash and its timing rates. Token counts, event order and every text and reasoning
delta are kept byte for byte.

The model lists are each server's whole answer, head and body, to the check's own request
(`GET /v1/models` with `Accept: application/json`, `Accept-Encoding: identity` and
`Connection: close`):

- `llama-server-b12774-models.http` is from the same llama-server build, run on loopback with
  llama.cpp's 1 MB `tinyllamas/stories260K.gguf` test model as `local-model`.
- `ollama-0.40.19-models.http` is from the isolated Ollama instance above.

Only the `created` times and Ollama's `Date` are replaced, with values of the same length, so
each `Content-Length` still holds.

## Tools and pictures

These were recorded from the same two builds (llama-server b12774's Vulkan package this time),
each isolated on loopback, serving one model that has both tools and vision:
`unsloth/Qwen3.5-4B-GGUF` at revision `e87f176479d0855a907a41277aca2f8ee7a09523`,
`Qwen3.5-4B-Q4_K_M.gguf` (SHA-256 `00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4`)
with `mmproj-F16.gguf` (SHA-256 `cd88edcf8d031894960bb0c9c5b9b7e1fea6ebee02b9f7ce925a00d12891f864`),
both Apache-2.0. llama-server ran it as `local-model` with `--temp 0 --seed 1`. Ollama imported the
same two files through a Modelfile (`FROM` each, `temperature 0`, `seed 1`) as `local-model`, and
the language model alone, with no projector, as `local-text`. Each request carries the adapter's
exact head and body shape. Qwen3.5 reasons before it answers, so every stream starts with a run
of reasoning deltas (55 to 162 of them). Each fixture keeps the first three and the last of that
run and drops the rest, so the shape of each reasoning event and its hand-over to the answer or
call stay recorded while the files stay small.

- `*-tool-call.sse`: a system line, "Draw a red circle at x 100, y 200." and one `draw` tool.
  llama-server starts the call with its id, type, name and the first argument piece, then sends
  argument pieces alone. Ollama sends the call whole in one delta beside an empty `content`. Both
  then send `finish_reason: "tool_calls"` in an empty delta. Call ids are kept as recorded.
- `*-tool-result-answer.sse`: the same request with the assistant's recorded call (empty
  `content`) and its tool message `{"ok":true}` appended, answered in text.
- `*-picture.sse`: one user message with a text part and an `image_url: {"url": "data:..."}` part
  carrying a synthetic 320x240 JPEG of a red circle, never a screen capture.
- `*-vision-models.http`: `GET /v1/models` with the projector loaded. llama-server lists
  `architecture.input_modalities` as `["text","image","video"]`; Ollama's list has no such field.
- `*-refuses-*.http`: the whole answer to a refused request. llama-server was restarted with
  `--no-jinja` for the tools refusal and without `--mmproj` for the picture refusal; Ollama
  refused the picture sent to `local-text`. Each is a 500 with a `Content-Length` and
  `Connection: close`. Ollama had no tools refusal to record: it served tools to `local-text`
  too, even with its template replaced.

Ids, `created` times, the `Date` header, llama-server's fingerprint build hash and its timing
rates are replaced as above, and the reasoning runs are cut as described; every other event,
including token counts and every answer and argument piece, is kept byte for byte.
